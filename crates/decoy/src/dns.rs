//! The DNS server: answers Intercepted Hosts with Decoy's address and forwards everything else
//! to an upstream resolver. UDP and TCP.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use hickory_proto::op::{Message, MessageType, OpCode, ResponseCode};
use hickory_proto::rr::rdata::{A, AAAA};
use hickory_proto::rr::{DNSClass, Name, RData, Record, RecordType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_util::sync::CancellationToken;

use crate::state::SharedState;

const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(3);

pub struct DnsConfig {
    pub state: SharedState,
    /// The addresses Intercepted Hosts resolve to.
    pub answer: Vec<IpAddr>,
    pub ttl: u32,
    pub upstream: SocketAddr,
}

pub struct DnsServer {
    pub udp: SocketAddr,
    pub tcp: SocketAddr,
}

/// Starts the UDP and TCP listeners on `listen`. With port 0 both pick the same port.
pub async fn start(
    listen: SocketAddr,
    config: DnsConfig,
    cancel: CancellationToken,
) -> Result<DnsServer> {
    let (udp, tcp) = bind_pair(listen).await?;
    let udp_addr = udp.local_addr()?;
    let tcp_addr = tcp.local_addr()?;
    let config = Arc::new(config);
    let udp = Arc::new(udp);

    let (c, token, sock) = (config.clone(), cancel.clone(), udp.clone());
    tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = sock.recv_from(&mut buf) => match received {
                    Ok((len, peer)) => {
                        let query = buf[..len].to_vec();
                        let (c, sock) = (c.clone(), sock.clone());
                        tokio::spawn(async move {
                            if let Some(answer) = handle_query(&c, &query, false).await {
                                let _ = sock.send_to(&answer, peer).await;
                            }
                        });
                    }
                    Err(error) => tracing::debug!(%error, "dns udp receive failed"),
                }
            }
        }
    });

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = tcp.accept() => match accepted {
                    Ok((stream, _)) => { tokio::spawn(serve_tcp(config.clone(), stream)); }
                    Err(error) => tracing::debug!(%error, "dns tcp accept failed"),
                }
            }
        }
    });
    Ok(DnsServer {
        udp: udp_addr,
        tcp: tcp_addr,
    })
}

/// Binds UDP and TCP on the same port. With port 0 the OS picks the UDP port, and the TCP port
/// of the same number may be taken, so try again with another.
async fn bind_pair(listen: SocketAddr) -> Result<(UdpSocket, TcpListener)> {
    let attempts = if listen.port() == 0 { 20 } else { 1 };
    let mut last = None;
    for _ in 0..attempts {
        let udp = UdpSocket::bind(listen).await?;
        let port = udp.local_addr()?.port();
        match TcpListener::bind(SocketAddr::new(listen.ip(), port)).await {
            Ok(tcp) => return Ok((udp, tcp)),
            Err(error) => last = Some(error),
        }
    }
    Err(last.expect("at least one attempt").into())
}

async fn serve_tcp(config: Arc<DnsConfig>, mut stream: TcpStream) {
    loop {
        let mut len = [0u8; 2];
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read_exact(&mut len)).await;
        if !matches!(read, Ok(Ok(_))) {
            return;
        }
        let mut query = vec![0u8; u16::from_be_bytes(len) as usize];
        if stream.read_exact(&mut query).await.is_err() {
            return;
        }
        let Some(answer) = handle_query(&config, &query, true).await else {
            return;
        };
        let framed = [&(answer.len() as u16).to_be_bytes()[..], &answer].concat();
        if stream.write_all(&framed).await.is_err() {
            return;
        }
    }
}

/// Answers one query. `None` means: drop it.
async fn handle_query(config: &DnsConfig, raw: &[u8], over_tcp: bool) -> Option<Vec<u8>> {
    let query = match Message::from_vec(raw) {
        Ok(query) => query,
        Err(_) => {
            // Reply FORMERR when at least the id can be read.
            if raw.len() < 12 {
                return None;
            }
            let id = u16::from_be_bytes([raw[0], raw[1]]);
            return Message::error_msg(id, OpCode::Query, ResponseCode::FormErr)
                .to_vec()
                .ok();
        }
    };
    if query.metadata.message_type != MessageType::Query
        || query.metadata.op_code != OpCode::Query
        || query.queries.len() != 1
    {
        return forward_or_servfail(config, raw, &query, over_tcp).await;
    }
    let question = &query.queries[0];
    let name = question.name().to_ascii();
    let host = name.trim_end_matches('.');
    if question.query_class() != DNSClass::IN || !config.state.is_intercepted(host) {
        return forward_or_servfail(config, raw, &query, over_tcp).await;
    }

    // Intercepted Host. Answer A and AAAA from the configured addresses; every other type, and
    // the address family we have none of, gets NODATA so clients cannot bypass us.
    let mut response = Message::response(query.metadata.id, OpCode::Query);
    response.metadata.authoritative = true;
    response.metadata.recursion_desired = query.metadata.recursion_desired;
    response.metadata.recursion_available = true;
    response.add_query(question.clone());
    for ip in &config.answer {
        let data = match (ip, question.query_type()) {
            (IpAddr::V4(v4), RecordType::A) => RData::A(A(*v4)),
            (IpAddr::V6(v6), RecordType::AAAA) => RData::AAAA(AAAA(*v6)),
            _ => continue,
        };
        response.add_answer(Record::from_rdata(
            question.name().clone(),
            config.ttl,
            data,
        ));
    }
    if let Some(edns) = &query.edns {
        let mut reply = hickory_proto::op::Edns::new();
        reply.set_max_payload(edns.max_payload().max(512));
        response.set_edns(reply);
    }
    response.to_vec().ok()
}

async fn forward_or_servfail(
    config: &DnsConfig,
    raw: &[u8],
    query: &Message,
    over_tcp: bool,
) -> Option<Vec<u8>> {
    match forward(config.upstream, raw, over_tcp).await {
        Ok(answer) => Some(answer),
        Err(error) => {
            tracing::debug!(%error, upstream = %config.upstream, "dns forwarding failed");
            let mut reply = Message::error_msg(
                query.metadata.id,
                query.metadata.op_code,
                ResponseCode::ServFail,
            );
            reply.queries = query.queries.clone();
            reply.to_vec().ok()
        }
    }
}

/// Sends the raw query upstream and returns the raw answer. UDP first; TCP when the upstream
/// truncates or the client came in over TCP.
pub async fn forward(upstream: SocketAddr, raw: &[u8], prefer_tcp: bool) -> Result<Vec<u8>> {
    if !prefer_tcp {
        let bind: SocketAddr = if upstream.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        }
        .parse()?;
        let socket = UdpSocket::bind(bind).await?;
        socket.connect(upstream).await?;
        socket.send(raw).await?;
        let mut buf = vec![0u8; 4096];
        let len = tokio::time::timeout(UPSTREAM_TIMEOUT, socket.recv(&mut buf)).await??;
        buf.truncate(len);
        // Truncation bit: byte 2, bit 0x02.
        if buf.len() >= 4 && buf[2] & 0x02 == 0 {
            return Ok(buf);
        }
    }
    tokio::time::timeout(UPSTREAM_TIMEOUT, async {
        let mut stream = TcpStream::connect(upstream).await?;
        stream
            .write_all(&[&(raw.len() as u16).to_be_bytes()[..], raw].concat())
            .await?;
        let mut len = [0u8; 2];
        stream.read_exact(&mut len).await?;
        let mut answer = vec![0u8; u16::from_be_bytes(len) as usize];
        stream.read_exact(&mut answer).await?;
        anyhow::Ok(answer)
    })
    .await?
}

/// Resolves `host` through the upstream resolver, never through Decoy's own answers. Used to
/// reach the real service for passthrough.
pub async fn resolve_upstream(upstream: SocketAddr, host: &str) -> Result<Vec<IpAddr>> {
    let name = Name::from_ascii(host)?;
    let mut ips = Vec::new();
    for record_type in [RecordType::A, RecordType::AAAA] {
        let mut query = Message::query();
        query.metadata.recursion_desired = true;
        query.add_query(hickory_proto::op::Query::query(name.clone(), record_type));
        let Ok(answer) = forward(upstream, &query.to_vec()?, false).await else {
            continue;
        };
        let Ok(answer) = Message::from_vec(&answer) else {
            continue;
        };
        for record in &answer.answers {
            match &record.data {
                RData::A(a) => ips.push(IpAddr::V4(a.0)),
                RData::AAAA(a) => ips.push(IpAddr::V6(a.0)),
                _ => {}
            }
        }
    }
    if ips.is_empty() {
        bail!("{host} did not resolve through upstream resolver {upstream}");
    }
    Ok(ips)
}
