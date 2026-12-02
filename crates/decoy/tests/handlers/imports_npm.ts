import { z } from "zod";
export default { fetch: () => new Response(String(z)) };
