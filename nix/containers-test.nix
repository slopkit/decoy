# `decoy setup docker` and `decoy setup kubernetes` against the real things: Docker Compose and
# k3s in a NixOS VM. A product in a container calls an Intercepted Host, a host that is not
# intercepted, and its own neighbours.
#
#   nix build .#containers-test -L        # needs KVM, about 4 GB of memory
{
  testers,
  lib,
  dockerTools,
  decoy,
  nodejs-slim_26,
  curl,
  coreutils,
  writeTextDir,
  writeText,
  runCommand,
  openssl,
}:
let
  # Answers GET /?url=... with what fetch says, and GET /hello with a greeting.
  product = writeTextDir "app/product.js" ''
    require("node:http").createServer(async (req, res) => {
      if (req.url === "/hello") return res.end("hello from " + process.env.NAME);
      const url = new URL(req.url, "http://x").searchParams.get("url");
      if (!url) return res.end("ready");
      try {
        const got = await fetch(url, { signal: AbortSignal.timeout(5000) });
        res.end(got.status + " " + (await got.text()));
      } catch (error) {
        res.end("error " + (error.cause?.message ?? error.message));
      }
    }).listen(8080);
  '';
  productImage = dockerTools.buildLayeredImage {
    name = "test.local/product";
    tag = "local";
    contents = [
      nodejs-slim_26
      curl
      coreutils
      product
    ];
    config = {
      Cmd = [
        "/bin/node"
        "/app/product.js"
      ];
      User = "1000";
    };
  };
  decoyImage = dockerTools.buildLayeredImage {
    name = "decoy";
    tag = "latest";
    contents = [ dockerTools.caCertificates ];
    config.Entrypoint = [ (lib.getExe decoy) ];
  };

  # A "public" CA, and the real host it signs for, which nobody intercepts.
  pki = runCommand "pki" { nativeBuildInputs = [ openssl ]; } ''
    mkdir $out && cd $out
    openssl req -x509 -newkey rsa:2048 -nodes -days 36500 -subj "/CN=Public Test CA" -keyout ca.key -out ca.pem
    openssl req -newkey rsa:2048 -nodes -subj "/CN=real.test" -keyout real.key -out real.csr
    printf 'subjectAltName=DNS:real.test' > ext
    openssl x509 -req -in real.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 36500 -extfile ext -out real.pem
  '';

  compose = writeText "compose.yaml" ''
    services:
      api:
        image: test.local/product:local
        environment: { NAME: api }
        ports: ["18080:8080"]
      neighbour:
        image: test.local/product:local
        environment: { NAME: neighbour }
  '';

  deployment = name: pod: {
    apiVersion = "apps/v1";
    kind = "Deployment";
    metadata = {
      inherit name;
      namespace = "shop";
    };
    spec = {
      selector.matchLabels.app = name;
      template = {
        metadata.labels.app = name;
        spec = {
          terminationGracePeriodSeconds = 0;
          containers = [
            (
              {
                name = "app";
                image = "test.local/product:local";
                imagePullPolicy = "Never";
                env = [
                  {
                    name = "NAME";
                    value = name;
                  }
                ];
              }
              // pod.container or { }
            )
          ];
          volumes = pod.volumes or [ ];
        };
      };
    };
  };
  service = name: {
    apiVersion = "v1";
    kind = "Service";
    metadata = {
      inherit name;
      namespace = "shop";
    };
    spec = {
      selector.app = name;
      ports = [ { port = 8080; } ];
    };
  };
  manifest = writeText "product.json" (
    builtins.toJSON {
      apiVersion = "v1";
      kind = "List";
      items = [
        (deployment "neighbour" { })
        (service "neighbour")
        # What the comment in the output of `decoy setup kubernetes` says to add.
        (deployment "api" {
          container = {
            envFrom = [ { configMapRef.name = "decoy-env"; } ];
            volumeMounts = [
              {
                name = "decoy-ca";
                mountPath = "/etc/decoy";
                readOnly = true;
              }
            ];
          };
          volumes = [
            {
              name = "decoy-ca";
              configMap.name = "decoy-ca";
            }
          ];
        })
        (service "api")
      ];
    }
  );
in
testers.runNixOSTest {
  name = "decoy-containers";
  nodes.machine =
    { config, pkgs, ... }:
    {
      virtualisation = {
        cores = 4;
        memorySize = 4096;
        diskSize = 8192;
        docker.enable = true;
      };
      networking = {
        firewall.enable = false;
        hosts.${config.networking.primaryIPAddress} = [ "real.test" ];
      };
      # Containers resolve real.test through the node. With a loopback address in the node's
      # resolv.conf, k3s would send its pods to 8.8.8.8 instead.
      services.dnsmasq = {
        enable = true;
        resolveLocalQueries = false;
        settings.address = "/real.test/${config.networking.primaryIPAddress}";
      };
      networking.nameservers = [ config.networking.primaryIPAddress ];
      security.pki.certificateFiles = [ "${pki}/ca.pem" ];
      services.nginx = {
        enable = true;
        virtualHosts."real.test" = {
          onlySSL = true;
          sslCertificate = "${pki}/real.pem";
          sslCertificateKey = "${pki}/real.key";
          locations."/".return = "200 'the real host'";
        };
      };
      environment.systemPackages = [
        decoy
        pkgs.kubectl
        pkgs.docker-compose
      ];
      environment.variables.DO_NOT_TRACK = "1";
      environment.sessionVariables.KUBECONFIG = "/etc/rancher/k3s/k3s.yaml";
      services.k3s = {
        enable = true;
        images = [
          config.services.k3s.package.airgap-images
          productImage
          decoyImage
        ];
        disable = [
          "local-storage"
          "metrics-server"
          "servicelb"
          "traefik"
        ];
      };
    };

  testScript = ''
    import json, urllib.parse

    def ask(base, url):
        query = urllib.parse.urlencode({"url": url})
        out = machine.succeed(f"curl -sS --max-time 15 '{base}/?{query}'")
        print(url, "->", out)
        return out

    def intercept(control):
        machine.succeed(f"""curl -sSf {control}/hosts -d '{{"name":"api.stripe.com","unmatched":"fail"}}'""")
        machine.succeed(f"""curl -sSf {control}/rules -d '{{"host":"api.stripe.com","path":{{"prefix":"/v1/charges"}},"respond":{{"status":402,"json":{{"error":"card_declined"}}}}}}'""")

    def check(base, control, neighbours, sh):
        with subtest("an Intercepted Host is answered by Decoy, over TLS"):
            assert ask(base, "https://api.stripe.com/v1/charges") == '402 {"error":"card_declined"}'
            assert "card_declined" in machine.succeed(sh("curl -sS https://api.stripe.com/v1/charges"))
            calls = json.loads(machine.succeed(f"curl -sSf '{control}/calls?host=api.stripe.com'"))
            assert len(calls["calls"]) == 2, calls
        with subtest("a host that is not intercepted is reached, with the public roots"):
            assert ask(base, "https://real.test/") == "200 the real host"
            assert machine.succeed(sh("curl -sS https://real.test/")) == "the real host"
        with subtest("the product still reaches its neighbours"):
            for url in neighbours:
                assert ask(base, url) == "200 hello from neighbour", url

    machine.wait_for_unit("docker.service")
    machine.wait_for_unit("nginx.service")
    machine.wait_for_unit("dnsmasq.service")

    with subtest("Docker Compose"):
        machine.succeed("docker load -i ${productImage}")
        machine.succeed("mkdir -p /stack && cd /stack && cp ${compose} compose.yaml")
        machine.succeed("systemd-run --unit=decoy --setenv=DO_NOT_TRACK=1 ${lib.getExe decoy} --state-dir /var/lib/decoy serve --proxy-listen 0.0.0.0:7412 --no-dns --no-tls")
        machine.wait_for_open_port(7411)
        intercept("http://127.0.0.1:7411")
        machine.succeed("cd /stack && decoy setup docker --service api --no-proxy neighbour --out decoy-docker >&2")
        machine.succeed("cd /stack && docker-compose -f compose.yaml -f decoy-docker/compose.decoy.yaml up -d >&2")
        machine.wait_until_succeeds("curl -sSf http://127.0.0.1:18080/", timeout=60)
        check(
            "http://127.0.0.1:18080",
            "http://127.0.0.1:7411",
            ["http://neighbour:8080/hello"],
            lambda c: f"cd /stack && docker-compose -f compose.yaml -f decoy-docker/compose.decoy.yaml exec -T api {c} </dev/null",
        )
        machine.succeed("cd /stack && docker-compose -f compose.yaml -f decoy-docker/compose.decoy.yaml down >&2")
        machine.succeed("systemctl stop decoy")

    with subtest("Kubernetes"):
        machine.wait_until_succeeds("kubectl wait --for=condition=Ready node --all --timeout=5s", timeout=300)
        machine.wait_until_succeeds("kubectl -n kube-system rollout status deploy/coredns --timeout=5s", timeout=120)
        machine.succeed("kubectl create namespace shop")
        machine.succeed("kubectl apply -f ${../deploy/kubernetes/decoy.yaml}")
        machine.succeed("kubectl -n shop rollout status deploy/decoy --timeout=60s >&2")
        machine.succeed("systemd-run --unit=forward --setenv=KUBECONFIG=/etc/rancher/k3s/k3s.yaml kubectl -n shop port-forward deploy/decoy 17411:7411")
        machine.wait_for_open_port(17411, "127.0.0.1")
        intercept("http://127.0.0.1:17411")
        machine.succeed("decoy setup kubernetes --control http://127.0.0.1:17411 --proxy http://decoy.shop.svc:7412 --namespace shop | kubectl apply -f - >&2")
        machine.succeed("kubectl apply -f ${manifest}")
        machine.succeed("kubectl -n shop rollout status deploy --timeout=60s >&2")
        api = machine.succeed("kubectl -n shop get svc api -o jsonpath='{.spec.clusterIP}'").strip()
        machine.wait_until_succeeds(f"curl -sSf http://{api}:8080/", timeout=60)
        check(
            f"http://{api}:8080",
            "http://127.0.0.1:17411",
            ["http://neighbour:8080/hello", "http://neighbour.shop:8080/hello", "http://neighbour.shop.svc.cluster.local:8080/hello"],
            lambda c: f"kubectl -n shop exec deploy/api -- {c} </dev/null",
        )
  '';
}
