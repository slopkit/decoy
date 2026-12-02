import type { Env, Handler } from "../../../../packages/decoy/index.js";

interface Seen {
  method: string;
  url: string;
  host: string | null;
  body: string;
  json: unknown;
}

const handler: Handler = {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const body = await request.text();
    if (url.pathname === "/boom") throw new Error("kaboom");
    if (url.pathname === "/text") {
      return new Response("plain " + (env.greeting as string), {
        status: 202,
        headers: { "content-type": "text/plain", "x-handler": "echo" },
      });
    }
    const seen: Seen = {
      method: request.method,
      url: request.url,
      host: request.headers.get("host") ?? request.headers.get("x-host"),
      body,
      json: body.startsWith("{") ? JSON.parse(body) : null,
    };
    return Response.json(
      { seen, query: Object.fromEntries(url.searchParams), rule: env.decoy.ruleId },
      { status: 402, headers: { "x-handler": "echo", "set-cookie": "a=1" } },
    );
  },
};

export default handler;
