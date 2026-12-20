import { A2AHub } from "./hub_do";
import { HubEnv } from "./protocol";

export { A2AHub };
export * from "./protocol";
export * from "./crypto";

export default {
  async fetch(request: Request, env: HubEnv): Promise<Response> {
    const id = env.A2A_HUB.idFromName("global");
    const stub = env.A2A_HUB.get(id);
    return stub.fetch(request);
  },
};
