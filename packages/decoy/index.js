// @slopkit/decoy: Handlers are Workers-style modules. Nothing to import at runtime;
// `defineHandler` only gives editors the types.

/** @type {<T extends import("./index.js").Handler>(handler: T) => T} */
export function defineHandler(handler) {
  return handler;
}
export const PROTOCOL_VERSION = "0.1";
