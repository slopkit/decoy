// The Decoy Rule Host: started by `decoy serve` in the user's chosen runtime (node, bun,
// deno run -A). It loads Handler modules and answers requests. JSON-RPC 2.0, one message
// per line on stdin/stdout (see docs/rule-host-protocol.md). stdout belongs to the protocol,
// so console output goes to stderr.
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { statSync } from "node:fs";
import { resolve } from "node:path";

const PROTOCOL_VERSION = "0.1";

for (const name of ["log", "info", "debug"]) {
  console[name] = (...args) => console.error(...args);
}

function send(message) {
  process.stdout.write(JSON.stringify(message) + "\n");
}

function runtimeName() {
  if (globalThis.Bun) return `bun ${globalThis.Bun.version}`;
  if (globalThis.Deno) return `deno ${globalThis.Deno.version.deno}`;
  return `node ${process.versions.node}`;
}

// Loaded modules, keyed by path and modification time, so editing a Handler takes effect.
const modules = new Map();

async function load(module) {
  const path = resolve(module);
  const mtime = statSync(path).mtimeMs;
  const key = `${path}@${mtime}`;
  let loaded = modules.get(key);
  if (!loaded) {
    loaded = import(`${pathToFileURL(path).href}?v=${mtime}`).then((mod) => {
      const handler = mod.default;
      if (!handler || typeof handler.fetch !== "function") {
        throw new Error(`${module}: the default export must be an object with fetch(request, env)`);
      }
      return handler;
    });
    modules.set(key, loaded);
    loaded.catch(() => modules.delete(key));
  }
  return loaded;
}

async function handlerFetch({ module, env, request }) {
  const handler = await load(module);
  const body = request.bodyBase64 ? Buffer.from(request.bodyBase64, "base64") : undefined;
  const hasBody = body && !["GET", "HEAD"].includes(request.method);
  const req = new Request(request.url, {
    method: request.method,
    headers: request.headers,
    body: hasBody ? body : undefined,
  });
  const response = await handler.fetch(req, {
    ...(env ?? {}),
    decoy: { ruleId: request.ruleId, host: request.host },
  });
  if (!(response instanceof Response)) {
    throw new Error(`${module}: fetch() must return a Response`);
  }
  return {
    status: response.status,
    headers: [...response.headers].map(([k, v]) => [k, v]),
    bodyBase64: Buffer.from(await response.arrayBuffer()).toString("base64"),
  };
}

async function dispatch(method, params) {
  switch (method) {
    case "initialize": {
      const [major] = String(params.protocolVersion).split(".");
      if (major !== PROTOCOL_VERSION.split(".")[0]) {
        throw new Error(
          `decoy speaks Rule Host protocol ${params.protocolVersion}, this host speaks ${PROTOCOL_VERSION}`,
        );
      }
      return { protocolVersion: PROTOCOL_VERSION, runtime: runtimeName() };
    }
    case "handler.load":
      await load(params.module);
      return null;
    case "handler.fetch":
      return handlerFetch(params);
    case "shutdown":
      setImmediate(() => process.exit(0));
      return null;
    default: {
      const error = new Error(`unknown method ${method}`);
      error.code = -32601;
      throw error;
    }
  }
}

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
let inflight = 0;
let closed = false;
lines.on("line", (line) => {
  if (!line.trim()) return;
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    console.error(`decoy rule host: ignoring invalid JSON: ${line}`);
    return;
  }
  const { id, method, params } = message;
  inflight++;
  dispatch(method, params)
    .then(
      (result) => id != null && send({ jsonrpc: "2.0", id, result: result ?? null }),
      (e) =>
        id != null &&
        send({
          jsonrpc: "2.0",
          id,
          error: { code: e?.code ?? -32603, message: e instanceof Error ? e.message : String(e) },
        }),
    )
    .finally(() => {
      if (--inflight === 0 && closed) process.exit(0);
    });
});
// Decoy went away: finish what is running, then exit.
lines.on("close", () => {
  closed = true;
  if (inflight === 0) process.exit(0);
});
