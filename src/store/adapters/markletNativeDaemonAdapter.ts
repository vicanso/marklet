import { MarkletNative } from "marklet-native";
import {
  type DaemonPort,
  type DaemonRouteArgs,
  type DaemonRouteKey,
  type DaemonRouteMap,
  encodeDaemonRoute,
} from "../ports/daemonRoutes";
import type { DaemonBootstrapPayload, RunDetail, RunEvent } from "../protocolTypes";

/**
 * Sole production adapter allowed to import `MarkletNative` from `"marklet-native"`.
 * Encodes semantic `DaemonRouteMap` calls into `/api/v1/*` requests and normalizes
 * responses and event subscriptions behind `DaemonPort`.
 */
export function createMarkletNativeDaemonAdapter(): DaemonPort {
  return {
    storageNamespace(): string {
      try {
        const ns = MarkletNative.storageNamespace();
        return typeof ns === "string" ? ns : "";
      } catch {
        return "";
      }
    },

    async bootstrap(): Promise<DaemonBootstrapPayload> {
      const raw = await MarkletNative.bootstrap();
      return JSON.parse(raw) as DaemonBootstrapPayload;
    },

    async call<K extends DaemonRouteKey>(
      route: K,
      ...args: DaemonRouteArgs<K>
    ): Promise<DaemonRouteMap[K]["res"]> {
      const encoded = encodeDaemonRoute(route, (args[0] as DaemonRouteMap[K]["req"]) ?? (undefined as DaemonRouteMap[K]["req"]));
      const payload = encoded.body !== undefined ? JSON.stringify(encoded.body) : null;
      const raw = await MarkletNative.request(encoded.method, encoded.path, payload);
      const parsed = raw ? (JSON.parse(raw) as unknown) : {};

      if (route === "runs.get") {
        const obj = parsed as { detail?: RunDetail } | RunDetail;
        const normalized = "detail" in obj && obj.detail ? obj.detail : (obj as RunDetail);
        return { detail: normalized } as DaemonRouteMap[K]["res"];
      }

      return parsed as DaemonRouteMap[K]["res"];
    },

    subscribe(onEvent: (event: RunEvent) => void): () => void {
      let stopped = false;
      const maybeStop = MarkletNative.on("event", (jsonStr) => {
        if (stopped) return;
        try {
          const evt = JSON.parse(jsonStr) as RunEvent;
          onEvent(evt);
        } catch {
          // Ignore malformed event payload
        }
      }) as unknown;

      return () => {
        stopped = true;
        if (typeof maybeStop === "function") {
          (maybeStop as () => void)();
        } else if (maybeStop && typeof (maybeStop as Promise<unknown>).then === "function") {
          void (maybeStop as Promise<unknown>).then((resolved) => {
            if (typeof resolved === "function") {
              (resolved as () => void)();
            }
          });
        }
      };
    },

    setUiVisible(visible: boolean): void {
      try {
        MarkletNative.setUiVisible?.(visible);
      } catch {
        // Ignore on headless/mocked module stubs
      }
    },

    reclaimMemory(): void {
      try {
        MarkletNative.reclaimMemory?.();
      } catch {
        // Ignore on headless/mocked module stubs
      }
    },

    reloadWidgets(): void {
      try {
        MarkletNative.reloadWidgets?.();
      } catch {
        // Ignore on headless/mocked module stubs or non-macOS targets
      }
    },

    async shutdown(): Promise<void> {
      try {
        await MarkletNative.shutdown();
      } catch {
        // Best-effort shutdown
      }
    },
  };
}
