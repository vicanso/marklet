import { effect, Scroll, signal, Text, View } from "nsh";
import { deriveSecretVarName, extractSecretVarName, formatSecretSource, mL } from "../lib/modelI18n";
import { formatKeyValueLines, parseKeyValueLines } from "../lib/shellSplit";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  ModelConfig,
  ModelKind,
  ModelPricing,
  ModelProviderKind,
  PricingCurrency,
  SecretInfo,
} from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  ComboboxField,
  corner,
  Field,
  Icon,
  Indicator,
  Input,
  ModalDialog,
  mono,
  NumberField,
  Segmented,
  SelectField,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../ui";

interface ModelPreset {
  id: string;
  label: string;
  provider: "openai_compatible" | "openai_responses" | "anthropic" | "gemini" | "mock";
  name: string;
  model_id: string;
  base_url: string;
  api_key: string;
  structured_output: "auto" | "json_schema" | "json_object" | "prompt";
  pricing?: ModelPricing | null;
}

const MODEL_PRESETS: ModelPreset[] = [
  {
    id: "openai",
    label: "OpenAI",
    provider: "openai_compatible",
    name: "gpt-4o-mini",
    model_id: "gpt-4o-mini",
    base_url: "https://api.openai.com/v1",
    api_key: "${OPENAI_API_KEY}",
    structured_output: "auto",
    pricing: { input_per_1m: 0.15, output_per_1m: 0.6, cached_input_per_1m: 0.075, currency: "USD" },
  },
  {
    id: "anthropic",
    label: "Anthropic",
    provider: "anthropic",
    name: "claude-sonnet",
    model_id: "claude-sonnet-4-5",
    base_url: "https://api.anthropic.com/v1",
    api_key: "${ANTHROPIC_API_KEY}",
    structured_output: "auto",
    pricing: { input_per_1m: 3.0, output_per_1m: 15.0, cached_input_per_1m: 0.3, currency: "USD" },
  },
  {
    id: "gemini",
    label: "Gemini",
    provider: "gemini",
    name: "gemini-flash",
    model_id: "gemini-2.5-flash",
    base_url: "https://generativelanguage.googleapis.com/v1beta",
    api_key: "${GEMINI_API_KEY}",
    structured_output: "auto",
    pricing: { input_per_1m: 0.3, output_per_1m: 2.5, cached_input_per_1m: 0.075, currency: "USD" },
  },
  {
    id: "deepseek",
    label: "DeepSeek",
    provider: "openai_compatible",
    name: "deepseek-chat",
    model_id: "deepseek-chat",
    base_url: "https://api.deepseek.com/v1",
    api_key: "${DEEPSEEK_API_KEY}",
    structured_output: "json_object",
    pricing: { input_per_1m: 2.0, output_per_1m: 8.0, cached_input_per_1m: 0.2, currency: "CNY" },
  },
  {
    id: "qwen",
    label: "Qwen / DashScope",
    provider: "openai_compatible",
    name: "qwen-plus",
    model_id: "qwen-plus",
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    api_key: "${DASHSCOPE_API_KEY}",
    structured_output: "auto",
    pricing: { input_per_1m: 0.8, output_per_1m: 2.0, cached_input_per_1m: 0.2, currency: "CNY" },
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    provider: "openai_compatible",
    name: "openrouter-gpt-4o-mini",
    model_id: "openai/gpt-4o-mini",
    base_url: "https://openrouter.ai/api/v1",
    api_key: "${OPENROUTER_API_KEY}",
    structured_output: "auto",
  },
  {
    id: "ollama",
    label: "Ollama",
    provider: "openai_compatible",
    name: "ollama-llama3.2",
    model_id: "llama3.2",
    base_url: "http://127.0.0.1:11434/v1",
    api_key: "",
    structured_output: "auto",
  },
  {
    id: "custom",
    label: "Custom",
    provider: "openai_compatible",
    name: "",
    model_id: "",
    base_url: "",
    api_key: "${CUSTOM_API_KEY}",
    structured_output: "auto",
  },
  {
    id: "mock",
    label: "Mock",
    provider: "mock",
    name: "mock-custom",
    model_id: "mock-custom",
    base_url: "",
    api_key: "",
    structured_output: "json_schema",
  },
];

function normalizeProvider(
  p?: ModelProviderKind | string | null,
): "openai_compatible" | "openai_responses" | "anthropic" | "gemini" | "mock" {
  if (p === "mock") return "mock";
  if (p === "anthropic") return "anthropic";
  if (p === "gemini") return "gemini";
  if (p === "openai_responses" || p === "responses" || p === "openai_resp") {
    return "openai_responses";
  }
  return "openai_compatible";
}

const STRUCTURED_OUTPUT_OPTIONS = [
  { value: "auto", title: "auto" },
  { value: "json_schema", title: "json_schema" },
  { value: "json_object", title: "json_object" },
  { value: "prompt", title: "prompt" },
];

const MODEL_ID_SUGGESTIONS: Record<string, { value: string; subtitle?: string }[]> = {
  embedding: [
    { value: "text-embedding-3-small", subtitle: "OpenAI 1536d" },
    { value: "text-embedding-3-large", subtitle: "OpenAI 3072d" },
    { value: "gemini-embedding-001", subtitle: "Google Gemini" },
    { value: "nomic-embed-text", subtitle: "Ollama local" },
    { value: "bge-m3", subtitle: "Multilingual" },
  ],
  anthropic: [
    { value: "claude-sonnet-4-5", subtitle: "Balanced" },
    { value: "claude-opus-4-5", subtitle: "Flagship" },
    { value: "claude-haiku-4-5", subtitle: "Fast" },
    { value: "claude-3-7-sonnet-latest", subtitle: "Reasoning" },
  ],
  gemini: [
    { value: "gemini-2.5-pro", subtitle: "Flagship" },
    { value: "gemini-2.5-flash", subtitle: "Fast" },
    { value: "gemini-2.5-flash-lite", subtitle: "Lite" },
  ],
  openai: [
    { value: "gpt-4.1", subtitle: "OpenAI Flagship" },
    { value: "gpt-4.1-mini", subtitle: "OpenAI Fast" },
    { value: "gpt-4o-mini", subtitle: "Compact" },
    { value: "o4-mini", subtitle: "Reasoning" },
    { value: "deepseek-chat", subtitle: "DeepSeek V3" },
    { value: "deepseek-reasoner", subtitle: "DeepSeek R1" },
    { value: "qwen-plus", subtitle: "Qwen" },
    { value: "qwen-max", subtitle: "Qwen Flagship" },
    { value: "llama3.2", subtitle: "Ollama local" },
  ],
  mock: [
    { value: "mock-smart", subtitle: "Deterministic mock" },
    { value: "mock-custom", subtitle: "Custom mock" },
  ],
};

function pickAvailableModelName(baseName: string, existingNames: Set<string>): string {
  if (!baseName) return "";
  if (!existingNames.has(baseName)) return baseName;
  for (let i = 2; i < 100; i += 1) {
    const candidate = `${baseName}-${i}`;
    if (!existingNames.has(candidate)) return candidate;
  }
  return baseName;
}

export function ModelEditorDialog(props: {
  open: boolean;
  initial: ModelConfig | null;
  onOpenChange: (open: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const activePreset = signal<string | null>(null);
  const name = signal("");
  const kind = signal<ModelKind>("chat");
  const provider = signal<"openai_compatible" | "openai_responses" | "anthropic" | "gemini" | "mock">(
    "openai_compatible",
  );
  const baseUrl = signal("");
  const modelId = signal("");
  const apiKeyRef = signal("");
  const secretValue = signal("");
  const structuredOutput = signal<string | null>("auto");
  const temperature = signal<number | null>(null);
  const contextWindow = signal<number | null>(null);
  const headersText = signal("");
  const pricingCurrency = signal<PricingCurrency>("USD");
  const inputPrice = signal<number | null>(null);
  const outputPrice = signal<number | null>(null);
  const cachedInputPrice = signal<number | null>(null);
  const showPricing = signal(false);
  const showAdvanced = signal(false);

  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    errorMsg.set(null);
    secretValue.set("");

    if (init) {
      activePreset.set(null);
      name.set(init.name);
      kind.set(init.kind === "embedding" ? "embedding" : "chat");
      provider.set(normalizeProvider(init.provider));
      baseUrl.set(init.base_url ?? "");
      modelId.set(init.model_id ?? "");
      apiKeyRef.set(init.api_key ?? "");
      structuredOutput.set(init.structured_output || "auto");
      temperature.set(
        typeof init.temperature === "number" && Number.isFinite(init.temperature) ? init.temperature : null,
      );
      contextWindow.set(
        typeof init.context_window === "number" &&
          Number.isFinite(init.context_window) &&
          init.context_window > 0
          ? init.context_window
          : null,
      );
      const formattedHeaders = formatKeyValueLines(init.headers, ":");
      headersText.set(formattedHeaders);
      showAdvanced.set(formattedHeaders.length > 0);
      if (init.pricing) {
        pricingCurrency.set(init.pricing.currency ?? "USD");
        inputPrice.set(init.pricing.input_per_1m ?? null);
        outputPrice.set(init.pricing.output_per_1m ?? null);
        cachedInputPrice.set(
          init.pricing.cached_input_per_1m !== undefined && init.pricing.cached_input_per_1m !== null
            ? init.pricing.cached_input_per_1m
            : null,
        );
        showPricing.set(true);
      } else {
        pricingCurrency.set("USD");
        inputPrice.set(null);
        outputPrice.set(null);
        cachedInputPrice.set(null);
        showPricing.set(false);
      }
    } else {
      activePreset.set("openai");
      const existing = new Set(store.catalog.models().map((m) => m.name));
      name.set(pickAvailableModelName("gpt-4o-mini", existing));
      kind.set("chat");
      provider.set("openai_compatible");
      baseUrl.set("https://api.openai.com/v1");
      modelId.set("gpt-4o-mini");
      apiKeyRef.set("${OPENAI_API_KEY}");
      structuredOutput.set("auto");
      temperature.set(null);
      contextWindow.set(null);
      headersText.set("");
      pricingCurrency.set("USD");
      inputPrice.set(0.15);
      outputPrice.set(0.6);
      cachedInputPrice.set(0.075);
      showPricing.set(false);
      showAdvanced.set(false);
    }
  });

  const isBuiltinMock = () => props.initial?.name === "mock-smart";
  const isRemoteProvider = () => provider() !== "mock";
  const suggestedModels = () => {
    if (kind() === "embedding") return MODEL_ID_SUGGESTIONS.embedding;
    if (provider() === "anthropic") return MODEL_ID_SUGGESTIONS.anthropic;
    if (provider() === "gemini") return MODEL_ID_SUGGESTIONS.gemini;
    if (provider() === "mock") return MODEL_ID_SUGGESTIONS.mock;
    return MODEL_ID_SUGGESTIONS.openai;
  };
  const suggestedModelItems = () =>
    suggestedModels().map((item) => ({ value: item.value, title: item.value }));
  const suggestedModelSubtitles = () => {
    const map: Record<string, string> = {};
    for (const item of suggestedModels()) {
      if (item.subtitle) map[item.value] = item.subtitle;
    }
    return map;
  };

  const referencedSecretKey = (): string | null => extractSecretVarName(apiKeyRef());

  const secretRecord = (): SecretInfo | null => {
    const key = referencedSecretKey();
    if (!key) return null;
    return store.catalog.secrets().find((s) => s.key === key) ?? null;
  };

  const hasPlaintextKeyWarning = () => {
    const raw = apiKeyRef().trim();
    if (!raw) return false;
    return !raw.includes("${");
  };

  const applyPreset = (preset: ModelPreset) => {
    activePreset.set(preset.id);
    errorMsg.set(null);
    provider.set(preset.provider);
    baseUrl.set(preset.base_url);
    apiKeyRef.set(preset.api_key);
    structuredOutput.set(preset.structured_output);
    if (preset.pricing) {
      pricingCurrency.set(preset.pricing.currency);
      inputPrice.set(preset.pricing.input_per_1m);
      outputPrice.set(preset.pricing.output_per_1m);
      cachedInputPrice.set(
        preset.pricing.cached_input_per_1m !== undefined && preset.pricing.cached_input_per_1m !== null
          ? preset.pricing.cached_input_per_1m
          : null,
      );
    } else {
      inputPrice.set(null);
      outputPrice.set(null);
      cachedInputPrice.set(null);
    }
    if (!props.initial) {
      const existing = new Set(store.catalog.models().map((m) => m.name));
      name.set(pickAvailableModelName(preset.name, existing));
      modelId.set(preset.model_id);
      contextWindow.set(null);
    } else if (!modelId().trim() && preset.model_id) {
      modelId.set(preset.model_id);
    }
  };

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);

    const trimmedName = name().trim();
    if (!trimmedName) {
      errorMsg.set(mL("Model alias is required.", "请输入模型标识（名称）。"));
      return;
    }
    if (!/^[A-Za-z0-9_.:-]+$/.test(trimmedName)) {
      errorMsg.set(
        mL(
          "Model alias may only contain letters, digits, _, ., :, and -.",
          "模型标识仅支持英文字母、数字、_、.、: 与 -。",
        ),
      );
      return;
    }

    const trimmedModelId = modelId().trim();
    if (!trimmedModelId) {
      errorMsg.set(mL("Upstream model_id is required.", "请输入上游模型 ID（model_id）。"));
      return;
    }

    const curProvider = provider();
    const isRemote = curProvider !== "mock";
    const trimmedBaseUrl = baseUrl().trim();
    if (
      isRemote &&
      trimmedBaseUrl &&
      !trimmedBaseUrl.startsWith("http://") &&
      !trimmedBaseUrl.startsWith("https://")
    ) {
      errorMsg.set(
        mL(
          "Base URL must start with http:// or https://.",
          "接口地址（Base URL）必须以 http:// 或 https:// 开头。",
        ),
      );
      return;
    }

    const parsedTemp = temperature();
    if (parsedTemp !== null && (!Number.isFinite(parsedTemp) || parsedTemp < 0 || parsedTemp > 2)) {
      errorMsg.set(
        mL("Temperature must be a number between 0.0 and 2.0.", "温度参数必须在 0.0 到 2.0 之间。"),
      );
      return;
    }

    const rawContextWindow = kind() === "embedding" ? null : contextWindow();
    let parsedContextWindow: number | null = null;
    if (rawContextWindow !== null) {
      if (
        !Number.isFinite(rawContextWindow) ||
        !Number.isInteger(rawContextWindow) ||
        rawContextWindow < 1024 ||
        rawContextWindow > 10_000_000
      ) {
        errorMsg.set(
          mL(
            "Context window must be an integer between 1024 and 10000000.",
            "上下文窗口必须为 1024 到 10000000 之间的整数。",
          ),
        );
        return;
      }
      parsedContextWindow = rawContextWindow;
    }

    let parsedPricing: ModelPricing | null = null;
    const rawIn = inputPrice();
    const rawOut = outputPrice();
    const rawCached = cachedInputPrice();
    if (rawIn !== null || rawOut !== null || rawCached !== null) {
      const pin = rawIn ?? 0;
      const pout = rawOut ?? 0;
      const pcached = rawCached ?? null;
      if (
        !Number.isFinite(pin) ||
        pin < 0 ||
        !Number.isFinite(pout) ||
        pout < 0 ||
        (pcached !== null && (!Number.isFinite(pcached) || pcached < 0))
      ) {
        errorMsg.set(
          mL("Pricing rates must be non-negative numbers.", "模型单价必须为大于等于 0 的数字。"),
        );
        return;
      }
      parsedPricing = {
        input_per_1m: pin,
        output_per_1m: pout,
        cached_input_per_1m: pcached,
        currency: pricingCurrency(),
      };
    }

    let nextApiKeyRef = isRemote ? apiKeyRef().trim() : "";
    const rawSecretVal = isRemote ? secretValue().trim() : "";
    let secretToSave: { key: string; value: string } | null = null;

    if (rawSecretVal) {
      const extracted = extractSecretVarName(nextApiKeyRef);
      const targetKey = extracted ?? deriveSecretVarName(trimmedName);
      nextApiKeyRef = `\${${targetKey}}`;
      secretToSave = { key: targetKey, value: rawSecretVal };
    }

    const parsedHeaders = parseKeyValueLines(headersText(), ":");

    const payload: ModelConfig = {
      name: trimmedName,
      kind: kind(),
      provider: curProvider,
      base_url: isRemote && trimmedBaseUrl ? trimmedBaseUrl : null,
      api_key: isRemote && nextApiKeyRef ? nextApiKeyRef : null,
      model_id: trimmedModelId,
      structured_output: kind() === "embedding" ? "auto" : (structuredOutput() ?? "auto"),
      temperature: kind() === "embedding" ? null : parsedTemp,
      context_window: kind() === "embedding" ? null : parsedContextWindow,
      headers: Object.keys(parsedHeaders).length > 0 ? parsedHeaders : {},
      pricing: parsedPricing,
    };

    saving.set(true);
    try {
      await store.catalog.upsertModel(payload, props.initial?.name);
      if (secretToSave) {
        await store.catalog.saveSecret(secretToSave.key, secretToSave.value);
      }
      props.onOpenChange(false);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  const presetButtonLabel = (preset: ModelPreset) => {
    if (preset.id === "custom") return mL("Custom", "自定义");
    if (preset.id === "mock") return mL("Mock", "本地 Mock");
    return preset.label;
  };

  return (
    <ModalDialog
      open={props.open}
      testID="model-editor-dialog"
      width={600}
      title={
        props.initial
          ? mL(`Edit Model: ${props.initial.name}`, `编辑模型：${props.initial.name}`)
          : mL("Add Model", "添加模型")
      }
      description={mL(
        "Configure OpenAI-compatible, Anthropic Claude, Google Gemini, or local models; saves to config/models.yaml.",
        "可视化配置 OpenAI 兼容、Anthropic Claude、Google Gemini 或本地模型，保存后自动写入 config/models.yaml。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <Scroll style={{ maxHeight: 490 }}>
          <View style={{ gap: 14, paddingRight: 4 }}>
            {/* Provider Presets */}
            <If when={!isBuiltinMock()}>
              <View style={{ gap: 8 }}>
                <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
                  {mL("Quick Presets", "快捷预设")}
                </Text>
                <ToggleChipGroup>
                  <Each of={MODEL_PRESETS} key={(p) => p.id}>
                    {(preset) => (
                      <ToggleChip
                        showCheck
                        tone="accent"
                        pressed={activePreset() === preset().id}
                        label={presetButtonLabel(preset())}
                        testID={`model-preset-${preset().id}`}
                        onChange={() => applyPreset(preset())}
                      />
                    )}
                  </Each>
                </ToggleChipGroup>
              </View>
            </If>

            {/* Model Kind (Chat vs Embedding) */}
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
              <View style={{ gap: 2 }}>
                <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                  {mL("Model Kind", "模型类型")}
                </Text>
                <Text style={{ fontSize: 11.5, color: colors.faint }}>
                  {kind() === "embedding"
                    ? mL(
                        "Embedding models power Knowledge Base vector search (excluded from LLM step pickers).",
                        "向量嵌入模型仅用于知识库检索（不会出现在工作流对话模型下拉中）。",
                      )
                    : mL(
                        "Chat models run workflow LLM steps.",
                        "对话模型用于执行工作流 LLM 推理步骤。",
                      )}
                </Text>
              </View>
              <Segmented
                size="small"
                value={kind()}
                options={[
                  { value: "chat", label: mL("Chat", "对话 (chat)"), testID: "model-kind-chat" },
                  { value: "embedding", label: mL("Embedding", "向量 (embedding)"), testID: "model-kind-embedding" },
                ]}
                onChange={(v) => {
                  if (isBuiltinMock()) return;
                  const nextKind = v as ModelKind;
                  kind.set(nextKind);
                  if (!props.initial && nextKind === "embedding") {
                    if (name() === "gpt-4o-mini" || name().startsWith("gpt-4o-mini-")) {
                      const existing = new Set(store.catalog.models().map((m) => m.name));
                      name.set(pickAvailableModelName("embed-small", existing));
                    }
                    if (modelId() === "gpt-4o-mini") {
                      modelId.set("text-embedding-3-small");
                    }
                  }
                }}
              />
            </View>

            {/* Provider Kind */}
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {mL("Protocol", "接入协议")}
              </Text>
              <Segmented
                size="small"
                value={provider()}
                options={[
                  {
                    value: "openai_compatible",
                    label: mL("OpenAI Compat", "OpenAI 兼容"),
                    testID: "model-provider-openai",
                  },
                  {
                    value: "openai_responses",
                    label: mL("Responses", "Responses"),
                    testID: "model-provider-openai-responses",
                  },
                  {
                    value: "anthropic",
                    label: "Anthropic",
                    testID: "model-provider-anthropic",
                  },
                  {
                    value: "gemini",
                    label: "Gemini",
                    testID: "model-provider-gemini",
                  },
                  {
                    value: "mock",
                    label: mL("Mock", "Mock"),
                    testID: "model-provider-mock",
                  },
                ]}
                onChange={(v) => {
                  if (isBuiltinMock()) return;
                  provider.set(v);
                }}
              />
            </View>

            {/* Alias + Upstream Model ID */}
            <View style={{ flexDirection: "row", gap: 12 }}>
              <View style={{ flex: 1 }}>
                <Field
                  label={mL("Model Alias", "模型名称 (Alias)")}
                  required
                  description={
                    isBuiltinMock()
                      ? mL("Built-in mock alias is protected.", "内置 mock-smart 标识受保护。")
                      : mL("Referenced in workflow `model:`", "供工作流 frontmatter 的 model 字段引用")
                  }
                >
                  <Input
                    testID="model-name-input"
                    value={name()}
                    readonly={isBuiltinMock()}
                    placeholder="deepseek-chat"
                    onChange={(val) => name.set(val)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field
                  label={mL("Upstream Model ID", "上游模型 ID")}
                  required
                  description={mL("Sent as `model` in API requests", "请求接口时传入的 model 参数")}
                >
                  <If
                    when={!isBuiltinMock()}
                    else={
                      <Input
                        testID="model-id-input"
                        value={modelId()}
                        readonly
                        placeholder="gpt-4o-mini"
                        onChange={(val) => modelId.set(val)}
                      />
                    }
                  >
                    <ComboboxField
                      freeText
                      monospace
                      testID="model-id-combobox"
                      inputTestID="model-id-input"
                      value={modelId()}
                      items={suggestedModelItems()}
                      subtitles={suggestedModelSubtitles()}
                      placeholder="gpt-4o-mini"
                      onChange={(val) => modelId.set(val)}
                    />
                  </If>
                </Field>
              </View>
            </View>

            {/* Remote Endpoint + Inline SecretStore */}
            <If when={isRemoteProvider()}>
              <View style={{ gap: 14 }}>
                <Field
                  label={mL("Base URL", "接口地址 (Base URL)")}
                  description={
                    provider() === "anthropic"
                      ? mL(
                          "Leave blank for https://api.anthropic.com/v1 (custom Anthropic proxies supported)",
                          "留空默认 https://api.anthropic.com/v1，也支持填写中转代理地址",
                        )
                      : provider() === "gemini"
                        ? mL(
                            "Leave blank for https://generativelanguage.googleapis.com/v1beta",
                            "留空默认 https://generativelanguage.googleapis.com/v1beta",
                          )
                        : mL(
                            "Leave blank to default to https://api.openai.com/v1",
                            "留空时默认使用 https://api.openai.com/v1",
                          )
                  }
                >
                  <Input
                    testID="model-base-url-input"
                    value={baseUrl()}
                    placeholder="https://api.openai.com/v1"
                    onChange={(val) => baseUrl.set(val)}
                  />
                </Field>

                {/* Inline API Key & SecretStore Card */}
                <View
                  style={{
                    borderRadius: corner.field,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: cardEdge(),
                    backgroundColor: alpha(colors.text, 0.025),
                    padding: 12,
                    gap: 10,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <Icon name="key" size={14} tint={colors.muted} />
                      <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                        {mL("API Key & SecretStore", "API Key 与安全凭据")}
                      </Text>
                    </View>
                    <If
                      when={Boolean(referencedSecretKey())}
                      else={
                        <Badge
                          size="sm"
                          variant="neutral"
                          label={
                            apiKeyRef().trim()
                              ? mL("Direct value", "直接值")
                              : mL("No key required", "无需密钥")
                          }
                        />
                      }
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Indicator status={secretRecord()?.is_set ? "done" : "waiting"} />
                        <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                          {referencedSecretKey()!}
                        </Text>
                        <Badge
                          size="sm"
                          variant={secretRecord()?.is_set ? "info" : "warn"}
                          label={formatSecretSource(secretRecord()?.source ?? "missing")}
                        />
                      </View>
                    </If>
                  </View>

                  <Field
                    label={mL("Secret Reference (written to models.yaml)", "环境变量引用（写入 models.yaml）")}
                    description={
                      hasPlaintextKeyWarning()
                        ? mL(
                            "Tip: prefer `${VAR_NAME}` here and paste your real key below so secrets stay out of YAML.",
                            "建议此处填写 `${变量名}` 并在下方输入真实密钥，避免明文写入 YAML 文件。",
                          )
                        : mL(
                            "Use `${ENV_VAR}` format (e.g. `${DEEPSEEK_API_KEY}`), or leave empty for local Ollama.",
                            "推荐使用 `${变量名}`（如 `${DEEPSEEK_API_KEY}`）；本地 Ollama 可留空。",
                          )
                    }
                  >
                    <Input
                      testID="model-api-key-ref-input"
                      value={apiKeyRef()}
                      placeholder="${OPENAI_API_KEY}"
                      onChange={(val) => apiKeyRef.set(val)}
                    />
                  </Field>

                  <Field
                    label={mL("API Key Secret Value (optional)", "直接存入 API 密钥（可选）")}
                    description={mL(
                      "Saved directly into SecretStore on Save; never written to models.yaml. Leave empty to keep existing.",
                      "点击保存后直接写入系统安全凭据库，绝不写入 models.yaml；留空则保持现有凭据不变。",
                    )}
                  >
                    <Input
                      testID="model-secret-value-input"
                      value={secretValue()}
                      masked
                      placeholder={
                        secretRecord()?.is_set
                          ? mL("Configured — enter new key to replace", "已配置 — 输入新密钥可覆盖更新")
                          : "sk-..."
                      }
                      onChange={(val) => secretValue.set(val)}
                    />
                  </Field>
                </View>
              </View>
            </If>

            {/* Structured Output, Temperature & Context Window (chat models only) */}
            <If when={kind() !== "embedding"}>
              <View style={{ gap: 12 }}>
                <Field
                  label={mL("Structured Output", "结构化输出模式")}
                  description={mL("Used when steps define output_schema", "步骤声明 output_schema 时的输出策略")}
                >
                  <SelectField
                    testID="model-structured-output-select"
                    value={structuredOutput()}
                    items={STRUCTURED_OUTPUT_OPTIONS}
                    onChange={(val) => structuredOutput.set(val)}
                  />
                </Field>
                <View style={{ flexDirection: "row", gap: 12 }}>
                  <View style={{ flex: 1 }}>
                    <Field
                      label={mL("Default Temperature (optional)", "默认温度（可选）")}
                      description={mL("0.0 – 2.0, blank for provider default", "0.0 – 2.0，留空使用提供方默认值")}
                    >
                      <NumberField
                        allowEmpty
                        testID="model-temperature-input"
                        value={temperature()}
                        min={0}
                        max={2}
                        step={0.1}
                        placeholder={mL("Provider default", "提供方默认")}
                        onChange={(val) => temperature.set(val)}
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1 }}>
                    <Field
                      label={mL("Context Window (optional)", "上下文窗口（Token，可选）")}
                      description={mL("Tokens, defaults to 128k auto-compact", "留空默认按 128k 自动压缩")}
                    >
                      <NumberField
                        allowEmpty
                        testID="model-context-window-input"
                        value={contextWindow()}
                        min={1024}
                        max={10000000}
                        step={1024}
                        placeholder="128000"
                        onChange={(val) => contextWindow.set(val)}
                      />
                    </Field>
                  </View>
                </View>
              </View>
            </If>

            {/* Collapsible Pricing & Custom HTTP Headers */}
            <If when={isRemoteProvider()}>
              <View style={{ gap: 8 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Button
                    size="sm"
                    variant="ghost"
                    icon={showPricing() ? "chevron-down" : "chevron"}
                    expanded={showPricing()}
                    label={mL("Token Pricing (optional)", "单价配置（用于估算费用，可选）")}
                    testID="model-toggle-pricing-btn"
                    onPress={() => showPricing.set(!showPricing())}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    icon={showAdvanced() ? "chevron-down" : "chevron"}
                    expanded={showAdvanced()}
                    label={mL("Custom HTTP Headers", "自定义请求头 (Headers)")}
                    testID="model-toggle-advanced-btn"
                    onPress={() => showAdvanced.set(!showAdvanced())}
                  />
                </View>

                <Collapsible
                  open={showPricing()}
                  content={
                    <View
                      style={{
                        borderRadius: corner.field,
                        borderCurve: "continuous",
                        borderWidth: 1,
                        borderColor: cardEdge(),
                        backgroundColor: alpha(colors.text, 0.025),
                        padding: 12,
                        gap: 10,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                        <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                          {mL("Price per 1M tokens", "每百万 Token 单价")}
                        </Text>
                        <Segmented
                          size="small"
                          value={pricingCurrency()}
                          options={[
                            { value: "USD", label: "USD ($)" },
                            { value: "CNY", label: "CNY (¥)" },
                          ]}
                          onChange={(v) => pricingCurrency.set(v)}
                        />
                      </View>
                      <View style={{ flexDirection: "row", gap: 10 }}>
                        <View style={{ flex: 1 }}>
                          <Field label={mL("Input / 1M", "输入 / 1M")}>
                            <NumberField
                              allowEmpty
                              testID="model-price-in-input"
                              value={inputPrice()}
                              min={0}
                              step={0.01}
                              placeholder="0.15"
                              onChange={(val) => inputPrice.set(val)}
                            />
                          </Field>
                        </View>
                        <View style={{ flex: 1 }}>
                          <Field label={mL("Output / 1M", "输出 / 1M")}>
                            <NumberField
                              allowEmpty
                              testID="model-price-out-input"
                              value={outputPrice()}
                              min={0}
                              step={0.01}
                              placeholder="0.60"
                              onChange={(val) => outputPrice.set(val)}
                            />
                          </Field>
                        </View>
                        <View style={{ flex: 1 }}>
                          <Field label={mL("Cached In / 1M", "缓存命中 / 1M")}>
                            <NumberField
                              allowEmpty
                              testID="model-price-cached-input"
                              value={cachedInputPrice()}
                              min={0}
                              step={0.01}
                              placeholder="0.075"
                              onChange={(val) => cachedInputPrice.set(val)}
                            />
                          </Field>
                        </View>
                      </View>
                    </View>
                  }
                />

                <Collapsible
                  open={showAdvanced()}
                  content={
                    <Field
                      label={mL("Headers (Header: Value per line)", "自定义请求头（每行一条 Header: Value）")}
                      description={mL(
                        "Supports `${ENV_VAR}` placeholders, e.g. HTTP-Referer or X-Title.",
                        "支持 `${ENV_VAR}` 变量引用，如 HTTP-Referer 或 X-Title。",
                      )}
                    >
                      <Textarea
                        testID="model-headers-input"
                        value={headersText()}
                        monospace
                        minHeight={76}
                        placeholder={"HTTP-Referer: https://marklet.local\nX-Title: Marklet"}
                        onChange={(val) => headersText.set(val)}
                      />
                    </Field>
                  }
                />
              </View>
            </If>
          </View>
        </Scroll>

        <If when={Boolean(errorMsg())}>
          <Text style={{ fontSize: 12.5, color: colors.danger }}>{errorMsg()!}</Text>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
          <Button
            variant="ghost"
            label={mL("Cancel", "取消")}
            onPress={() => props.onOpenChange(false)}
          />
          <Button
            variant="primary"
            icon="save"
            label={mL("Save Model", "保存模型")}
            loading={saving()}
            testID="model-save-btn"
            onPress={() => void handleSave()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
