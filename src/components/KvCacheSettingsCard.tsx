import { computed, linkedSignal, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { getKvCachePrefs, updateKvCachePrefs } from "../lib/preferences";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  KvCacheBackend,
  KvCacheMode,
  KvConnectionTestResult,
  KvFallbackPolicy,
  WeekStart,
  WorkspaceKvCacheConfigInput,
} from "../store/types";
import {
  Badge,
  Button,
  colors,
  Field,
  Indicator,
  Input,
  mono,
  NumberField,
  pushToast,
  Segmented,
  SettingsGroup,
  SettingsItem,
} from "../ui";

function backendLabel(backend: KvCacheBackend): string {
  if (backend === "redis") return L("Redis", "Redis 单实例 / 哨兵");
  if (backend === "redis_cluster") return L("Redis Cluster", "Redis Cluster 集群");
  return L("Local L1 + Turso L2", "本地 L1 内存 + Turso");
}

function validateRedisUrlInput(url: string): string | null {
  const trimmed = url.trim();
  if (!trimmed) {
    return L(
      "Redis URL is required when Redis or Redis Cluster backend is selected.",
      "选择 Redis 或 Redis Cluster 时必须填写连接 URL。",
    );
  }
  const parts = trimmed
    .split(",")
    .map((p) => p.trim())
    .filter(Boolean);
  for (const part of parts) {
    const isSecretRef =
      (part.startsWith("${") && part.endsWith("}")) || part.startsWith("env:");
    if (
      !isSecretRef &&
      !part.startsWith("redis://") &&
      !part.startsWith("rediss://")
    ) {
      return L(
        `Invalid Redis URL "${part}". Use redis://, rediss://, or \${SECRET_NAME}.`,
        `无效的 Redis 地址「${part}」，请使用 redis://、rediss:// 或 \${SECRET_NAME}。`,
      );
    }
  }
  return null;
}

function RedisConnectionFields(props: {
  idPrefix: string;
  backend: () => KvCacheBackend;
  redisUrl: () => string;
  onRedisUrlChange: (v: string) => void;
  keyPrefix: () => string;
  onKeyPrefixChange: (v: string) => void;
  timeoutMs: () => number;
  onTimeoutMsChange: (v: number) => void;
  fallback: () => KvFallbackPolicy;
  onFallbackChange: (v: KvFallbackPolicy) => void;
  testing: () => boolean;
  testResult: () => KvConnectionTestResult | null;
  onTest: () => void;
}) {
  return (
    <View style={{ gap: 12 }}>
      <Field
        label={
          props.backend() === "redis_cluster"
            ? L("Redis Cluster nodes", "Redis Cluster 节点地址")
            : L("Redis URL", "Redis 连接 URL")
        }
        description={
          props.backend() === "redis_cluster"
            ? L(
                "Comma-separated seed nodes, e.g. redis://node1:6379,redis://node2:6379 or ${REDIS_CLUSTER_URL}.",
                "多个集群种子节点用英文逗号分隔，如 redis://node1:6379,redis://node2:6379 或 ${REDIS_CLUSTER_URL}。",
              )
            : L(
                "Supports redis://, rediss:// (TLS), or secret reference ${REDIS_URL}.",
                "支持 redis://、rediss:// (TLS) 或密钥引用 ${REDIS_URL}。",
              )
        }
      >
        <Input
          testID={`${props.idPrefix}-url-input`}
          value={props.redisUrl()}
          placeholder={
            props.backend() === "redis_cluster"
              ? "redis://node1:6379,redis://node2:6379"
              : "redis://127.0.0.1:6379/0"
          }
          onChange={(v) => props.onRedisUrlChange(v)}
        />
      </Field>

      <View style={{ flexDirection: "row", gap: 12, flexWrap: "wrap", alignItems: "flex-start" }}>
        <View style={{ flex: 1, minWidth: 160 }}>
          <Field
            label={L("Key namespace prefix", "Key 命名空间前缀")}
            description={L(
              "Prefixed as {prefix}:{workspace}:tool:{tool}:{key}",
              "完整 Key 格式为 {prefix}:{workspace}:tool:{tool}:{key}",
            )}
          >
            <Input
              testID={`${props.idPrefix}-prefix-input`}
              value={props.keyPrefix()}
              placeholder="marklet"
              onChange={(v) => props.onKeyPrefixChange(v)}
            />
          </Field>
        </View>
        <View style={{ minWidth: 160 }}>
          <Field
            label={L("Timeout (ms)", "命令超时 (ms)")}
            description={L("100 – 30,000 ms", "范围 100 – 30,000 ms")}
          >
            <NumberField
              testID={`${props.idPrefix}-timeout-input`}
              value={props.timeoutMs()}
              min={100}
              max={30000}
              step={100}
              width={160}
              onChange={(v) => props.onTimeoutMsChange(Math.min(30000, Math.max(100, Math.round(v))))}
            />
          </Field>
        </View>
      </View>

      <Field
        label={L("Failure policy", "故障降级策略")}
        description={L(
          "Fail-fast returns an explicit error on Redis outage; Degrade swaps to local L1+Turso cache.",
          "快速失败（默认）在 Redis 不可用时直接报错；降级本地则在异常时回退至本地 L1+Turso 缓存。",
        )}
      >
        <View testID={`${props.idPrefix}-fallback`}>
          <Segmented
            size="small"
            value={props.fallback()}
            options={[
              {
                value: "error",
                label: L("Fail-fast (error)", "快速失败 (error)"),
                testID: `${props.idPrefix}-fallback-error`,
              },
              {
                value: "local",
                label: L("Degrade to local", "降级至本地"),
                testID: `${props.idPrefix}-fallback-local`,
              },
            ]}
            onChange={(v) => props.onFallbackChange(v === "local" ? "local" : "error")}
          />
        </View>
      </Field>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
        <Button
          size="sm"
          variant="outline"
          icon="plug"
          testID={`${props.idPrefix}-test-btn`}
          label={L("Test Connection", "测试连通性")}
          loading={props.testing()}
          onPress={() => props.onTest()}
        />
        <If when={Boolean(props.testResult())}>
          <View
            testID={`${props.idPrefix}-test-result`}
            style={{ flexDirection: "row", alignItems: "center", gap: 6, flex: 1, minWidth: 180 }}
          >
            <Indicator status={props.testResult()?.ok ? "done" : "error"} />
            <Text
              style={{
                fontSize: 12.5,
                fontFamily: mono,
                color: props.testResult()?.ok ? colors.up : colors.danger,
                flexShrink: 1,
              }}
            >
              {props.testResult()?.message ?? ""}
            </Text>
          </View>
        </If>
      </View>
    </View>
  );
}

/** Global Engine KV Cache defaults card stored in `<marklet_home>/config/preferences.yaml`. */
export function GlobalKvCacheCard() {
  const store = useWorkbenchStore();
  const prefsKey = computed(() => JSON.stringify(getKvCachePrefs()));
  const backendDraft = linkedSignal<KvCacheBackend>(() => {
    void prefsKey();
    return untracked(() => getKvCachePrefs().backend);
  });
  const urlDraft = linkedSignal(() => {
    void prefsKey();
    return untracked(() => getKvCachePrefs().redisUrl);
  });
  const prefixDraft = linkedSignal(() => {
    void prefsKey();
    return untracked(() => getKvCachePrefs().keyPrefix);
  });
  const timeoutDraft = linkedSignal(() => {
    void prefsKey();
    return untracked(() => getKvCachePrefs().timeoutMs);
  });
  const fallbackDraft = linkedSignal<KvFallbackPolicy>(() => {
    void prefsKey();
    return untracked(() => getKvCachePrefs().fallback);
  });
  const testing = signal(false);
  const saving = signal(false);
  const testResult = signal<KvConnectionTestResult | null>(null);

  const handleTest = async () => {
    if (testing()) return;
    const b = backendDraft();
    const errMsg = b === "local" ? null : validateRedisUrlInput(urlDraft());
    if (errMsg) {
      testResult.set({ ok: false, mode: b, latency_ms: 0, message: errMsg });
      return;
    }
    testing.set(true);
    try {
      const res = await store.catalog.testKvCacheConnection({
        backend: b,
        redis_url: urlDraft().trim(),
        timeout_ms: timeoutDraft(),
      });
      testResult.set(res);
    } catch (err) {
      testResult.set({
        ok: false,
        mode: b,
        latency_ms: 0,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      testing.set(false);
    }
  };

  const handleSave = async () => {
    if (saving()) return;
    const b = backendDraft();
    if (b !== "local") {
      const errMsg = validateRedisUrlInput(urlDraft());
      if (errMsg) {
        pushToast({ title: L("Invalid KV Cache config", "KV 缓存配置无效"), description: errMsg, tone: "danger" });
        return;
      }
    }
    saving.set(true);
    try {
      await updateKvCachePrefs({
        backend: b,
        redisUrl: urlDraft().trim(),
        keyPrefix: prefixDraft().trim() || "marklet",
        timeoutMs: Math.min(30000, Math.max(100, Math.round(timeoutDraft()))),
        fallback: fallbackDraft(),
      });
      await store.catalog.refreshWorkspaceConfig().catch(() => {});
      pushToast({
        title: L("Saved global KV cache defaults", "已保存全局 KV 缓存默认配置"),
        tone: "success",
      });
    } catch (err) {
      pushToast({
        title: L("Failed to save KV cache defaults", "保存全局 KV 缓存失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      saving.set(false);
    }
  };

  return (
    <SettingsGroup
      testID="settings-engine-kv-card"
      title={L("Script KV cache defaults", "内嵌脚本 KV 缓存默认配置 (ctx.kv)")}
      hint={L(
        "Shared default for sandbox tools across workspaces; individual workspaces can override.",
        "所有工作区沙箱脚本默认继承的 ctx.kv 缓存后端；单个工作区可在「工作区设置」中独立覆盖。",
      )}
    >
      <>
        <SettingsItem first>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <View style={{ flex: 1, minWidth: 180, gap: 2 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>
                {L("Default cache backend", "默认缓存后端")}
              </Text>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {backendDraft() === "local"
                  ? L(
                      "Two-tier in-memory L1 LRU (4,096 keys) + Turso SQLite L2 (auto-evicts above 2,000 keys/scope).",
                      "本地两级缓存：L1 内存 LRU（4,096 条）+ Turso L2 持久化（每命名空间超过 2,000 条自动淘汰）。",
                    )
                  : L(
                      "Backed by Redis SET PX / GET / DEL with true millisecond expiration (1s–30d TTL).",
                      "使用 Redis 原生毫秒过期（SET PX / GET / DEL，支持 1s–30d TTL 与 NX 原子锁）。",
                    )}
              </Text>
            </View>
            <View testID="engine-kv-mode">
              <Segmented
                size="small"
                value={backendDraft()}
                options={[
                  { value: "local", label: L("Local", "本地 L1+L2"), testID: "engine-kv-mode-local" },
                  { value: "redis", label: L("Redis", "Redis"), testID: "engine-kv-mode-redis" },
                  { value: "redis_cluster", label: L("Cluster", "Redis Cluster"), testID: "engine-kv-mode-cluster" },
                ]}
                onChange={(v) => {
                  testResult.set(null);
                  backendDraft.set(
                    v === "redis" || v === "redis_cluster" ? v : "local",
                  );
                }}
              />
            </View>
          </View>
        </SettingsItem>

        <If when={backendDraft() !== "local"}>
          <SettingsItem>
            <RedisConnectionFields
              idPrefix="engine-kv"
              backend={backendDraft}
              redisUrl={urlDraft}
              onRedisUrlChange={(v) => {
                testResult.set(null);
                urlDraft.set(v);
              }}
              keyPrefix={prefixDraft}
              onKeyPrefixChange={(v) => prefixDraft.set(v)}
              timeoutMs={timeoutDraft}
              onTimeoutMsChange={(v) => timeoutDraft.set(v)}
              fallback={fallbackDraft}
              onFallbackChange={(v) => fallbackDraft.set(v)}
              testing={testing}
              testResult={testResult}
              onTest={() => void handleTest()}
            />
          </SettingsItem>
        </If>

        <SettingsItem>
          <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
            <Badge variant="neutral" label={backendLabel(backendDraft())} />
            <Button
              size="sm"
              variant="primary"
              testID="engine-kv-save-btn"
              label={L("Save KV Defaults", "保存默认缓存配置")}
              loading={saving()}
              onPress={() => void handleSave()}
            />
          </View>
        </SettingsItem>
      </>
    </SettingsGroup>
  );
}

/** Workspace-scoped KV Cache override card stored in `config/workspace.yaml`. */
export function WorkspaceKvCacheCard() {
  const store = useWorkbenchStore();
  const cfgKey = computed(() => {
    const cfg = store.catalog.workspaceConfig();
    if (!cfg) return "";
    return JSON.stringify([cfg.configured_kv_cache ?? null, cfg.kv_cache ?? null]);
  });
  const modeDraft = linkedSignal<KvCacheMode>(() => {
    void cfgKey();
    return untracked(() => {
      const rawMode = store.catalog.workspaceConfig()?.configured_kv_cache?.mode;
      if (
        rawMode === "local" ||
        rawMode === "redis" ||
        rawMode === "redis_cluster" ||
        rawMode === "inherit"
      ) {
        return rawMode;
      }
      return "inherit";
    });
  });
  const urlDraft = linkedSignal(() => {
    void cfgKey();
    return untracked(() => store.catalog.workspaceConfig()?.configured_kv_cache?.redis_url ?? "");
  });
  const prefixDraft = linkedSignal(() => {
    void cfgKey();
    return untracked(() => store.catalog.workspaceConfig()?.configured_kv_cache?.key_prefix ?? "");
  });
  const timeoutDraft = linkedSignal(() => {
    void cfgKey();
    return untracked(() => {
      const cfg = store.catalog.workspaceConfig();
      return cfg?.configured_kv_cache?.timeout_ms ?? cfg?.kv_cache?.timeout_ms ?? 1500;
    });
  });
  const fallbackDraft = linkedSignal<KvFallbackPolicy>(() => {
    void cfgKey();
    return untracked(() => {
      const cfg = store.catalog.workspaceConfig();
      const raw = cfg?.configured_kv_cache;
      const eff = cfg?.kv_cache;
      return raw?.fallback === "local" || raw?.fallback === "error"
        ? raw.fallback
        : eff?.fallback ?? "error";
    });
  });
  const testing = signal(false);
  const saving = signal(false);
  const testResult = signal<KvConnectionTestResult | null>(null);

  const handleTest = async () => {
    if (testing()) return;
    const mode = modeDraft();
    const effBackend: KvCacheBackend =
      mode === "inherit"
        ? store.catalog.workspaceConfig()?.kv_cache?.backend ?? getKvCachePrefs().backend
        : mode;
    const targetUrl =
      mode === "inherit"
        ? store.catalog.workspaceConfig()?.kv_cache?.redis_url ?? getKvCachePrefs().redisUrl
        : urlDraft().trim() || getKvCachePrefs().redisUrl;

    if (effBackend !== "local") {
      const errMsg = validateRedisUrlInput(targetUrl);
      if (errMsg) {
        testResult.set({ ok: false, mode: effBackend, latency_ms: 0, message: errMsg });
        return;
      }
    }
    testing.set(true);
    try {
      const res = await store.catalog.testKvCacheConnection({
        workspace_id: store.workspaces.activeWorkspaceId(),
        backend: effBackend,
        redis_url: targetUrl,
        timeout_ms: timeoutDraft(),
      });
      testResult.set(res);
    } catch (err) {
      testResult.set({
        ok: false,
        mode: effBackend,
        latency_ms: 0,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      testing.set(false);
    }
  };

  const handleSave = async () => {
    if (saving()) return;
    const mode = modeDraft();
    const globalDefaults = getKvCachePrefs();
    const effectiveUrl = urlDraft().trim() || globalDefaults.redisUrl;

    if ((mode === "redis" || mode === "redis_cluster") && !effectiveUrl) {
      pushToast({
        title: L("Invalid KV Cache config", "KV 缓存配置无效"),
        description: L(
          "Redis URL is required unless inherited from global KV settings.",
          "选择 Redis 或集群模式时需填写 URL（或先在全局引擎配置好默认 Redis URL）。",
        ),
        tone: "danger",
      });
      return;
    }
    if ((mode === "redis" || mode === "redis_cluster") && urlDraft().trim()) {
      const errMsg = validateRedisUrlInput(urlDraft());
      if (errMsg) {
        pushToast({ title: L("Invalid KV Cache config", "KV 缓存配置无效"), description: errMsg, tone: "danger" });
        return;
      }
    }

    const kvPayload: WorkspaceKvCacheConfigInput =
      mode === "inherit"
        ? { mode: "inherit" }
        : mode === "local"
          ? { mode: "local" }
          : {
              mode,
              redis_url: urlDraft().trim() || null,
              key_prefix: prefixDraft().trim() || null,
              timeout_ms: Math.min(30000, Math.max(100, Math.round(timeoutDraft()))),
              fallback: fallbackDraft(),
            };

    const cfg = store.catalog.workspaceConfig();
    saving.set(true);
    try {
      await store.catalog.saveWorkspaceConfig(
        {
          timezone: cfg?.configured_timezone ?? null,
          week_start: (cfg?.configured_week_start as WeekStart | undefined) ?? null,
          default_token_budget: cfg?.configured_default_token_budget ?? null,
          kv_cache: kvPayload,
        },
        store.workspaces.activeWorkspaceId(),
        L("Saved workspace KV cache", "已保存工作区 KV 缓存"),
      );
    } catch (err) {
      pushToast({
        title: L("Failed to save workspace KV cache", "保存工作区 KV 缓存失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      saving.set(false);
    }
  };

  const effectiveBackend = () =>
    store.catalog.workspaceConfig()?.kv_cache?.backend ?? getKvCachePrefs().backend;

  return (
    <SettingsGroup
      testID="workspace-kv-settings"
      title={L("Script KV cache (ctx.kv)", "内嵌脚本 KV 缓存 (ctx.kv)")}
      hint={L(
        "Override the global KV backend for this workspace or keep inheriting Engine defaults.",
        "可覆盖全局引擎的 ctx.kv 缓存配置，或保持继承全局设置；写入当前工作区 config/workspace.yaml。",
      )}
    >
      <>
        <SettingsItem first>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <View style={{ flex: 1, minWidth: 180, gap: 2 }}>
              <Text style={{ fontSize: 14, color: colors.text }}>
                {L("Workspace cache mode", "工作区缓存模式")}
              </Text>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {modeDraft() === "inherit"
                  ? L(
                      `Inheriting global setting: ${backendLabel(effectiveBackend())}.`,
                      `当前继承全局配置：${backendLabel(effectiveBackend())}。`,
                    )
                  : modeDraft() === "local"
                    ? L(
                        "Forces isolated local L1 memory + Turso L2 cache for this workspace.",
                        "强制本工作区使用本地 L1 内存 + Turso L2 缓存，忽略全局 Redis。",
                      )
                    : L(
                        "Uses dedicated Redis / Redis Cluster settings for this workspace (blank fields inherit global values).",
                        "为本工作区指定独立的 Redis / 集群配置（留空字段自动继承全局默认值）。",
                      )}
              </Text>
            </View>
            <View testID="ws-kv-mode">
              <Segmented
                size="small"
                value={modeDraft()}
                options={[
                  { value: "inherit", label: L("Inherit", "继承全局"), testID: "ws-kv-mode-inherit" },
                  { value: "local", label: L("Local", "本地"), testID: "ws-kv-mode-local" },
                  { value: "redis", label: L("Redis", "Redis"), testID: "ws-kv-mode-redis" },
                  { value: "redis_cluster", label: L("Cluster", "Cluster"), testID: "ws-kv-mode-cluster" },
                ]}
                onChange={(v) => {
                  testResult.set(null);
                  if (v === "local" || v === "redis" || v === "redis_cluster") {
                    modeDraft.set(v);
                  } else {
                    modeDraft.set("inherit");
                  }
                }}
              />
            </View>
          </View>
        </SettingsItem>

        <If when={modeDraft() === "redis" || modeDraft() === "redis_cluster"}>
          <SettingsItem>
            <RedisConnectionFields
              idPrefix="ws-kv"
              backend={() => (modeDraft() === "redis_cluster" ? "redis_cluster" : "redis")}
              redisUrl={urlDraft}
              onRedisUrlChange={(v) => {
                testResult.set(null);
                urlDraft.set(v);
              }}
              keyPrefix={prefixDraft}
              onKeyPrefixChange={(v) => prefixDraft.set(v)}
              timeoutMs={timeoutDraft}
              onTimeoutMsChange={(v) => timeoutDraft.set(v)}
              fallback={fallbackDraft}
              onFallbackChange={(v) => fallbackDraft.set(v)}
              testing={testing}
              testResult={testResult}
              onTest={() => void handleTest()}
            />
          </SettingsItem>
        </If>

        <SettingsItem>
          <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
            <Badge
              variant={modeDraft() === "inherit" ? "neutral" : "info"}
              label={
                modeDraft() === "inherit"
                  ? L(`Effective: ${backendLabel(effectiveBackend())}`, `生效：${backendLabel(effectiveBackend())}`)
                  : backendLabel(modeDraft() === "local" ? "local" : modeDraft() === "redis_cluster" ? "redis_cluster" : "redis")
              }
            />
            <Button
              size="sm"
              variant="primary"
              testID="ws-kv-save-btn"
              label={L("Save KV Cache", "保存 KV 配置")}
              loading={saving()}
              onPress={() => void handleSave()}
            />
          </View>
        </SettingsItem>
      </>
    </SettingsGroup>
  );
}
