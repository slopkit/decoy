// Called from Rust: runs the Handler for one request and returns the response as JSON.
globalThis.__decoy_run = async (handler, requestJson, envJson) => {
  if (!handler || typeof handler.fetch !== "function") {
    throw new Error("the default export must be an object with fetch(request, env)");
  }
  const r = JSON.parse(requestJson);
  const request = new Request(r.url, {
    method: r.method,
    headers: r.headers,
    body: r.bodyBase64 && r.method !== "GET" && r.method !== "HEAD" ? Uint8Array.from(atob(r.bodyBase64), (c) => c.charCodeAt(0)) : undefined,
  });
  const env = { ...(JSON.parse(envJson) ?? {}), decoy: { ruleId: r.ruleId, host: r.host } };
  const response = await handler.fetch(request, env);
  if (!(response instanceof Response)) throw new Error("fetch() must return a Response");
  return JSON.stringify({
    status: response.status,
    headers: [...response.headers],
    bodyBase64: btoa(Array.from(response._body ?? [], (byte) => String.fromCharCode(byte)).join("")),
  });
};
