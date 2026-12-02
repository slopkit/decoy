// Uses only web-standard globals and local imports, so it runs unchanged in a Rule Host and in
// Embedded Mode.
import type { Env, Handler } from "@slopkit/decoy";
import { tag } from "./lib/util.ts";

type Kind = "form" | "other";

export default {
  async fetch(request: Request, env: Env) {
    const url = new URL(request.url);
    const form = new URLSearchParams(await request.text());
    const kind: Kind = form.has("amount") ? "form" : "other";
    const headers = new Headers({ "X-Kind": kind });
    headers.append("set-cookie", "a=1");
    headers.append("set-cookie", "b=2");
    const text = JSON.stringify({
      origin: url.origin,
      path: url.pathname,
      amount: Number(form.get("amount") ?? 0),
      tagged: tag(String(env.who)),
      accept: request.headers.get("ACCEPT"),
      emoji: "héllo ✓",
      uuid: crypto.randomUUID().length,
      b64: btoa("decoy"),
      fromUrl: new URL("../x?y=1", "https://a.test/b/c/d").href,
    });
    return new Response(text, { status: 201, headers });
  },
} satisfies Handler;
