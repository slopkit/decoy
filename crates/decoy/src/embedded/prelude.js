// Web-standard globals for Embedded Mode: just enough for typical Handlers. QuickJS has none of
// them. Not supported: streams, FormData, Blob, timers, fetch.
(() => {
  const g = globalThis;
  const define = (name, value) =>
    Object.defineProperty(g, name, { value, writable: true, configurable: true, enumerable: false });

  // ---- base64 and UTF-8 -------------------------------------------------------------------
  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  function b64encode(bytes) {
    let out = "";
    for (let i = 0; i < bytes.length; i += 3) {
      const a = bytes[i], b = bytes[i + 1], c = bytes[i + 2];
      out += B64[a >> 2] + B64[((a & 3) << 4) | ((b ?? 0) >> 4)];
      out += b === undefined ? "=" : B64[((b & 15) << 2) | ((c ?? 0) >> 6)];
      out += c === undefined ? "=" : B64[c & 63];
    }
    return out;
  }
  function b64decode(text) {
    const clean = String(text).replace(/[^A-Za-z0-9+/]/g, "");
    const out = new Uint8Array(Math.floor((clean.length * 3) / 4));
    let o = 0;
    for (let i = 0; i < clean.length; i += 4) {
      const n = [0, 1, 2, 3].map((k) => (i + k < clean.length ? B64.indexOf(clean[i + k]) : -1));
      out[o++] = (n[0] << 2) | (n[1] >> 4);
      if (n[2] >= 0) out[o++] = ((n[1] & 15) << 4) | (n[2] >> 2);
      if (n[3] >= 0) out[o++] = ((n[2] & 3) << 6) | n[3];
    }
    return out.subarray(0, o);
  }
  define("btoa", (s) => {
    s = String(s);
    const bytes = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) {
      if (s.charCodeAt(i) > 255) throw new Error("btoa: character out of range");
      bytes[i] = s.charCodeAt(i);
    }
    return b64encode(bytes);
  });
  define("atob", (s) => {
    let out = "";
    for (const b of b64decode(s)) out += String.fromCharCode(b);
    return out;
  });

  class TextEncoder {
    get encoding() { return "utf-8"; }
    encode(text = "") {
      const bytes = [];
      for (const ch of String(text)) {
        let c = ch.codePointAt(0);
        if (c >= 0xd800 && c <= 0xdfff) c = 0xfffd;
        if (c < 0x80) bytes.push(c);
        else if (c < 0x800) bytes.push(0xc0 | (c >> 6), 0x80 | (c & 63));
        else if (c < 0x10000) bytes.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
        else bytes.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
      }
      return new Uint8Array(bytes);
    }
  }
  class TextDecoder {
    get encoding() { return "utf-8"; }
    decode(input) {
      if (input === undefined) return "";
      const b = input instanceof ArrayBuffer ? new Uint8Array(input) : new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      let out = "";
      for (let i = 0; i < b.length; ) {
        const c = b[i++];
        let cp = 0xfffd, extra = 0;
        if (c < 0x80) cp = c;
        else if (c >= 0xc2 && c < 0xe0) { cp = c & 31; extra = 1; }
        else if (c >= 0xe0 && c < 0xf0) { cp = c & 15; extra = 2; }
        else if (c >= 0xf0 && c < 0xf5) { cp = c & 7; extra = 3; }
        for (let k = 0; k < extra; k++) {
          if (i < b.length && (b[i] & 0xc0) === 0x80) cp = (cp << 6) | (b[i++] & 63);
          else { cp = 0xfffd; break; }
        }
        out += String.fromCodePoint(cp);
      }
      return out;
    }
  }
  define("TextEncoder", TextEncoder);
  define("TextDecoder", TextDecoder);
  const enc = new TextEncoder();
  const dec = new TextDecoder();

  // ---- URLSearchParams and URL ---------------------------------------------------------------
  const formEncode = (s) => encodeURIComponent(s).replace(/%20/g, "+").replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase());
  const formDecode = (s) => {
    try { return decodeURIComponent(s.replace(/\+/g, " ")); } catch { return s; }
  };
  class URLSearchParams {
    #list = [];
    #url = null;
    constructor(init = "") {
      if (init instanceof URLSearchParams) this.#list = init.#list.map((p) => [...p]);
      else if (typeof init === "object" && init !== null) {
        const pairs = Symbol.iterator in init ? [...init] : Object.entries(init);
        for (const [k, v] of pairs) this.#list.push([String(k), String(v)]);
      } else {
        const text = String(init).replace(/^\?/, "");
        for (const part of text.split("&")) {
          if (!part) continue;
          const i = part.indexOf("=");
          this.#list.push(i < 0 ? [formDecode(part), ""] : [formDecode(part.slice(0, i)), formDecode(part.slice(i + 1))]);
        }
      }
    }
    static _attach(params, url) { params.#url = url; }
    static _reset(params, text) { params.#list = new URLSearchParams(text).#list; }
    #changed() { if (this.#url) this.#url._setSearch(this.toString()); }
    append(k, v) { this.#list.push([String(k), String(v)]); this.#changed(); }
    delete(k) { this.#list = this.#list.filter((p) => p[0] !== String(k)); this.#changed(); }
    get(k) { return this.#list.find((p) => p[0] === String(k))?.[1] ?? null; }
    getAll(k) { return this.#list.filter((p) => p[0] === String(k)).map((p) => p[1]); }
    has(k) { return this.#list.some((p) => p[0] === String(k)); }
    set(k, v) {
      k = String(k);
      const i = this.#list.findIndex((p) => p[0] === k);
      if (i < 0) this.#list.push([k, String(v)]);
      else {
        this.#list[i][1] = String(v);
        this.#list = this.#list.filter((p, j) => p[0] !== k || j <= i);
      }
      this.#changed();
    }
    sort() { this.#list.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)); this.#changed(); }
    forEach(fn, thisArg) { for (const [k, v] of this.#list) fn.call(thisArg, v, k, this); }
    *entries() { for (const p of this.#list) yield [...p]; }
    *keys() { for (const p of this.#list) yield p[0]; }
    *values() { for (const p of this.#list) yield p[1]; }
    [Symbol.iterator]() { return this.entries(); }
    get size() { return this.#list.length; }
    toString() { return this.#list.map(([k, v]) => formEncode(k) + "=" + formEncode(v)).join("&"); }
  }
  define("URLSearchParams", URLSearchParams);

  const DEFAULT_PORTS = { "http:": "80", "https:": "443", "ws:": "80", "wss:": "443", "ftp:": "21" };
  class URL {
    #p = {};
    #params;
    constructor(input, base) {
      input = String(input).trim();
      let m = /^([a-zA-Z][a-zA-Z0-9+.-]*:)(\/\/)?([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(input);
      if (!m || (m[2] === undefined && DEFAULT_PORTS[m[1].toLowerCase()])) {
        if (base === undefined) throw new TypeError(`Invalid URL: ${input}`);
        const b = new URL(base);
        let path, search = "", hash = "";
        const rest = input.replace(/#.*$/, (h) => ((hash = h), "")).replace(/\?.*$/, (q) => ((search = q), ""));
        if (input.startsWith("//")) return new URL(b.protocol + input);
        if (rest.startsWith("/")) path = rest;
        else if (rest === "") { path = b.pathname; if (!search && !input.startsWith("?")) search = b.search; }
        else path = b.pathname.replace(/[^/]*$/, "") + rest;
        return new URL(b.origin + path + search + hash);
      }
      let [, protocol, , authority, path, search, hash] = m;
      protocol = protocol.toLowerCase();
      let user = "", pass = "", host = authority;
      const at = authority.lastIndexOf("@");
      if (at >= 0) {
        [user, pass = ""] = authority.slice(0, at).split(":");
        host = authority.slice(at + 1);
      }
      let port = "";
      const pm = /^(.*?)(?::(\d*))?$/.exec(host);
      host = pm[1].toLowerCase();
      port = pm[2] ?? "";
      if (port === DEFAULT_PORTS[protocol]) port = "";
      const segments = [];
      for (const s of (path || (m[2] !== undefined ? "/" : "")).split("/").slice(path.startsWith("/") ? 1 : 0)) {
        if (s === "..") segments.pop();
        else if (s !== ".") segments.push(s);
      }
      this.#p = {
        protocol, user, pass, hostname: host, port,
        pathname: m[2] !== undefined ? "/" + segments.join("/") : path,
        search: search && search !== "?" ? search : "",
        hash: hash && hash !== "#" ? hash : "",
      };
      this.#params = new URLSearchParams(this.#p.search);
      URLSearchParams._attach(this.#params, this);
    }
    _setSearch(text) { this.#p.search = text ? "?" + text : ""; }
    get protocol() { return this.#p.protocol; }
    set protocol(v) { this.#p.protocol = String(v).replace(/:?$/, ":"); }
    get username() { return this.#p.user; }
    get password() { return this.#p.pass; }
    get hostname() { return this.#p.hostname; }
    set hostname(v) { this.#p.hostname = String(v); }
    get port() { return this.#p.port; }
    set port(v) { this.#p.port = String(v); }
    get host() { return this.#p.hostname + (this.#p.port ? ":" + this.#p.port : ""); }
    get origin() { return this.#p.protocol + "//" + this.host; }
    get pathname() { return this.#p.pathname; }
    set pathname(v) { this.#p.pathname = String(v).startsWith("/") ? String(v) : "/" + v; }
    get search() { return this.#p.search; }
    set search(v) {
      v = String(v);
      this.#p.search = v && v !== "?" ? (v.startsWith("?") ? v : "?" + v) : "";
      URLSearchParams._reset(this.#params, this.#p.search);
    }
    get hash() { return this.#p.hash; }
    set hash(v) { v = String(v); this.#p.hash = v && v !== "#" ? (v.startsWith("#") ? v : "#" + v) : ""; }
    get searchParams() { return this.#params; }
    get href() {
      const auth = this.#p.user ? this.#p.user + (this.#p.pass ? ":" + this.#p.pass : "") + "@" : "";
      return this.#p.protocol + "//" + auth + this.host + this.#p.pathname + this.#p.search + this.#p.hash;
    }
    toString() { return this.href; }
    toJSON() { return this.href; }
    static canParse(u, b) { try { new URL(u, b); return true; } catch { return false; } }
  }
  define("URL", URL);

  // ---- Headers ---------------------------------------------------------------------------
  class Headers {
    #map = new Map();
    constructor(init) {
      if (init === undefined || init === null) return;
      if (init instanceof Headers) for (const [k, v] of init) this.append(k, v);
      else if (typeof init[Symbol.iterator] === "function") for (const [k, v] of init) this.append(k, v);
      else for (const k of Object.keys(init)) this.append(k, init[k]);
    }
    append(name, value) {
      const k = String(name).toLowerCase();
      const list = this.#map.get(k) ?? [];
      list.push(String(value).trim());
      this.#map.set(k, list);
    }
    set(name, value) { this.#map.set(String(name).toLowerCase(), [String(value).trim()]); }
    get(name) {
      const list = this.#map.get(String(name).toLowerCase());
      return list ? list.join(", ") : null;
    }
    getSetCookie() { return [...(this.#map.get("set-cookie") ?? [])]; }
    has(name) { return this.#map.has(String(name).toLowerCase()); }
    delete(name) { this.#map.delete(String(name).toLowerCase()); }
    forEach(fn, thisArg) { for (const [k, v] of this) fn.call(thisArg, v, k, this); }
    *entries() {
      for (const k of [...this.#map.keys()].sort()) {
        if (k === "set-cookie") for (const v of this.#map.get(k)) yield [k, v];
        else yield [k, this.#map.get(k).join(", ")];
      }
    }
    *keys() { for (const [k] of this.entries()) yield k; }
    *values() { for (const [, v] of this.entries()) yield v; }
    [Symbol.iterator]() { return this.entries(); }
  }
  define("Headers", Headers);

  // ---- Body, Request, Response ---------------------------------------------------------------
  function extractBody(body, headers) {
    if (body === undefined || body === null) return null;
    if (typeof body === "string") {
      if (!headers.has("content-type")) headers.set("content-type", "text/plain;charset=UTF-8");
      return enc.encode(body);
    }
    if (body instanceof URLSearchParams) {
      if (!headers.has("content-type")) headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
      return enc.encode(body.toString());
    }
    if (body instanceof ArrayBuffer) return new Uint8Array(body.slice(0));
    if (ArrayBuffer.isView(body)) return new Uint8Array(body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength));
    throw new TypeError("Unsupported body type in Embedded Mode (use a string, JSON, URLSearchParams or bytes)");
  }
  const bodyMixin = {
    get bodyUsed() { return this._used; },
    async _bytes() {
      if (this._used) throw new TypeError("Body is unusable: already read");
      this._used = true;
      return this._body ?? new Uint8Array(0);
    },
    async text() { return dec.decode(await this._bytes()); },
    async json() { return JSON.parse(await this.text()); },
    async arrayBuffer() { const b = await this._bytes(); return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength); },
    async bytes() { return new Uint8Array(await this.arrayBuffer()); },
    get body() { return this._body; },
  };

  class Request {
    constructor(input, init = {}) {
      const from = input instanceof Request ? input : null;
      this.url = from ? from.url : new URL(String(input)).href;
      this.method = String(init.method ?? from?.method ?? "GET").toUpperCase();
      this.headers = new Headers(init.headers ?? from?.headers);
      const body = init.body !== undefined ? init.body : from ? from._body : null;
      if (body !== null && body !== undefined && (this.method === "GET" || this.method === "HEAD")) {
        throw new TypeError("Request with GET/HEAD method cannot have body");
      }
      this._body = body instanceof Uint8Array ? body : extractBody(body, this.headers);
      this._used = false;
    }
    clone() { return new Request(this, { body: this._body ?? undefined }); }
  }
  Object.defineProperties(Request.prototype, Object.getOwnPropertyDescriptors(bodyMixin));
  define("Request", Request);

  class Response {
    constructor(body = null, init = {}) {
      this.status = init.status ?? 200;
      if (this.status < 200 || this.status > 599) throw new RangeError("Invalid status code");
      this.statusText = init.statusText ?? "";
      this.headers = new Headers(init.headers);
      this._body = body instanceof Uint8Array ? body : extractBody(body, this.headers);
      this._used = false;
      this.type = "default";
    }
    get ok() { return this.status >= 200 && this.status < 300; }
    get redirected() { return false; }
    get url() { return ""; }
    clone() { return new Response(this._body, this); }
    static json(data, init = {}) {
      const headers = new Headers(init.headers);
      if (!headers.has("content-type")) headers.set("content-type", "application/json");
      return new Response(enc.encode(JSON.stringify(data)), { ...init, headers });
    }
    static redirect(url, status = 302) {
      return new Response(null, { status, headers: { location: new URL(String(url)).href } });
    }
    static error() { const r = new Response(null, { status: 599 }); r.type = "error"; return r; }
  }
  Object.defineProperties(Response.prototype, Object.getOwnPropertyDescriptors(bodyMixin));
  define("Response", Response);

  // ---- misc ------------------------------------------------------------------------------------
  define("structuredClone", (v) => JSON.parse(JSON.stringify(v)));
  define("crypto", {
    // Not cryptographically secure: Handlers use this to make test ids.
    getRandomValues(a) { for (let i = 0; i < a.length; i++) a[i] = Math.floor(Math.random() * 256); return a; },
    randomUUID() {
      return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
        const r = Math.floor(Math.random() * 16);
        return (c === "x" ? r : (r & 3) | 8).toString(16);
      });
    },
  });
  const logger = (level) => (...args) =>
    g.__decoy_log(level + ": " + args.map((a) => (typeof a === "string" ? a : (() => { try { return JSON.stringify(a); } catch { return String(a); } })())).join(" "));
  define("console", { log: logger("log"), info: logger("info"), debug: logger("debug"), warn: logger("warn"), error: logger("error") });

  // Called from Rust: runs the Handler for one request and returns the response as JSON.
  define("__decoy_run", async (handler, requestJson, envJson) => {
    if (!handler || typeof handler.fetch !== "function") {
      throw new Error("the default export must be an object with fetch(request, env)");
    }
    const r = JSON.parse(requestJson);
    const request = new Request(r.url, {
      method: r.method,
      headers: r.headers,
      body: r.bodyBase64 && r.method !== "GET" && r.method !== "HEAD" ? b64decode(r.bodyBase64) : undefined,
    });
    const env = { ...(JSON.parse(envJson) ?? {}), decoy: { ruleId: r.ruleId, host: r.host } };
    const response = await handler.fetch(request, env);
    if (!(response instanceof Response)) throw new Error("fetch() must return a Response");
    return JSON.stringify({
      status: response.status,
      headers: [...response.headers],
      bodyBase64: b64encode(response._body ?? new Uint8Array(0)),
    });
  });
})();
