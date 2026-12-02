import { defineHandler } from "@slopkit/decoy";

export default defineHandler({
  fetch: () => new Response("sdk ok"),
});
