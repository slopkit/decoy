/**
 * Handlers are Cloudflare Workers-style modules:
 *
 *     export default {
 *       async fetch(request: Request, env: Env): Promise<Response> {
 *         return Response.json({ ok: true });
 *       },
 *     } satisfies Handler;
 *
 * `env` is the `env` object of the Rule's `handler` (plain JSON), plus `env.decoy`:
 * `{ ruleId, host }`. The same source runs in a Rule Host (node, bun, deno; npm imports work)
 * and in Embedded Mode (no imports).
 */
export interface Env {
  decoy: { ruleId: string; host: string };
  [key: string]: unknown;
}

export interface Handler {
  fetch(request: Request, env: Env): Response | Promise<Response>;
}

export declare function defineHandler<T extends Handler>(handler: T): T;

/** Version of the Rule Host protocol this package speaks. */
export declare const PROTOCOL_VERSION: string;
