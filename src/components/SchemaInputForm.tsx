import { Clipboard, effect, Image, type PasteEvent, Picker, signal, Text, View } from "nsh";
import {
  arrayBufferToDataUrl,
  extractAttachmentFilename,
  fileToDataUrl,
  isDataImageUri,
} from "../lib/attachments";
import { L } from "../lib/i18n";
import type { InferredInputField } from "../store/types";
import { useWorkbenchStore } from "../store/workbenchStore";
import { SecretRefInput } from "./SecretRefInput";
import {
  alpha,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  Field,
  Icon,
  Input,
  mono,
  SelectField,
  Switch,
  Textarea,
} from "../ui";

/** Extract typed `InferredInputField[]` from an object JSON Schema; returns `[]` if nested objects/arrays need raw JSON fallback. */
export function inferFieldsFromJsonSchema(schema: unknown): InferredInputField[] {
  if (!schema || typeof schema !== "object") return [];
  const obj = schema as Record<string, unknown>;
  const props = obj.properties;
  if (!props || typeof props !== "object" || Array.isArray(props)) return [];
  const requiredSet = new Set(
    Array.isArray(obj.required) ? obj.required.filter((r): r is string => typeof r === "string") : [],
  );
  const fields: InferredInputField[] = [];
  for (const [name, propRaw] of Object.entries(props as Record<string, unknown>)) {
    if (!propRaw || typeof propRaw !== "object") return [];
    const prop = propRaw as Record<string, unknown>;
    const rawType = typeof prop.type === "string" ? prop.type : "string";
    if (rawType === "object" || rawType === "array") {
      return [];
    }
    const enumValues = Array.isArray(prop.enum)
      ? prop.enum.map((v) => String(v))
      : [];
    fields.push({
      name,
      title: typeof prop.title === "string" ? prop.title : name,
      field_type: rawType,
      format: typeof prop.format === "string" ? prop.format : null,
      required: requiredSet.has(name),
      description: typeof prop.description === "string" ? prop.description : null,
      default_value: prop.default,
      enum_values: enumValues,
      ...(prop["x-secret"] === true ? { secret: true } : {}),
    });
  }
  return fields;
}

/** Whether a field is an optional config field with a non-empty default value. */
export function isDefaultedOptionalField(field: InferredInputField): boolean {
  return (
    !field.required &&
    field.default_value !== undefined &&
    field.default_value !== null &&
    String(field.default_value).trim() !== ""
  );
}

/** Build initial string-keyed form state from inferred workflow input fields + optional overrides. */
export function initSchemaFormValues(
  fields: InferredInputField[],
  override?: Record<string, unknown>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const f of fields) {
    if (override && override[f.name] !== undefined && override[f.name] !== null) {
      out[f.name] =
        typeof override[f.name] === "string"
          ? (override[f.name] as string)
          : JSON.stringify(override[f.name]);
    } else if (f.default_value !== undefined && f.default_value !== null) {
      out[f.name] =
        typeof f.default_value === "string"
          ? f.default_value
          : JSON.stringify(f.default_value);
    } else if (f.field_type === "boolean") {
      out[f.name] = "false";
    } else if (f.enum_values.length > 0) {
      out[f.name] = f.enum_values[0];
    } else {
      out[f.name] = "";
    }
  }
  return out;
}

/**
 * Reconciles active form values when a workflow's schema changes: fills new fields, updates
 * unedited fields whose schema default changed, preserves user edits, and drops removed unedited
 * schema fields.
 */
export function reconcileSchemaFormValues(
  current: Record<string, string>,
  prevDefaults: Record<string, string>,
  nextDefaults: Record<string, string>,
  fields: InferredInputField[],
): { values: Record<string, string>; changed: boolean } {
  let changed = false;
  const values: Record<string, string> = { ...current };
  const validNames = new Set(fields.map((f) => f.name));

  for (const f of fields) {
    const nextVal = nextDefaults[f.name] ?? "";
    if (!(f.name in values)) {
      values[f.name] = nextVal;
      changed = true;
    } else if (
      f.name in prevDefaults &&
      prevDefaults[f.name] !== nextVal &&
      values[f.name] === prevDefaults[f.name]
    ) {
      values[f.name] = nextVal;
      changed = true;
    }
  }

  for (const key of Object.keys(values)) {
    if (!validNames.has(key) && key in prevDefaults && values[key] === prevDefaults[key]) {
      delete values[key];
      changed = true;
    }
  }

  return { values, changed };
}

/** Coerce string-keyed form values into a typed JSON payload matching `fields`. */
export function buildPayloadFromSchemaValues(
  fields: InferredInputField[],
  values: Record<string, string>,
): Record<string, unknown> {
  const byName = new Map(fields.map((f) => [f.name, f]));
  const payload: Record<string, unknown> = {};
  for (const [k, raw] of Object.entries(values)) {
    const def = byName.get(k);
    if (def?.field_type === "boolean") {
      payload[k] = raw === "true";
    } else if (def?.field_type === "integer" || def?.field_type === "number") {
      const n = Number(raw);
      payload[k] = raw.trim() !== "" && Number.isFinite(n) ? n : raw;
    } else {
      payload[k] = raw;
    }
  }
  return payload;
}

export interface SchemaInputFormProps {
  fields: InferredInputField[];
  values: Record<string, string>;
  onChange: (next: Record<string, string>) => void;
  /** Optional prefix for per-field testIDs (`${testIdPrefix}-${field.name}`). */
  testIdPrefix?: string;
  /** TestID for the collapsible defaulted-optional toggle button. */
  defaultsToggleTestID?: string;
  /** Optional raw JSON fallback string & handler shown when `fields.length === 0`. */
  rawJsonFallback?: string;
  onRawJsonFallbackChange?: (next: string) => void;
  /** Empty-state note when `fields.length === 0` and no `onRawJsonFallbackChange` is passed. */
  emptyText?: string;
  /** Reset collapsed defaults section whenever this key changes (e.g. workflow name). */
  resetKey?: string | null;
  /** Compact spacing for side drawers. */
  compact?: boolean;
  /** Optional Enter-key submit handler forwarded to text inputs. */
  onSubmit?: () => void;
}

function ImageInputField(props: {
  testID?: string;
  placeholder: string;
  value: string;
  onChange: (value: string) => void;
  onSubmit?: () => void;
}) {
  const store = useWorkbenchStore();
  const uploading = signal(false);
  const errorMsg = signal<string | null>(null);
  const previewSrc = signal<string | null>(null);

  let lastPreviewKey = "";
  effect(() => {
    const val = props.value.trim();
    if (!val) {
      lastPreviewKey = "";
      previewSrc.set(null);
      return;
    }
    if (isDataImageUri(val)) {
      lastPreviewKey = val;
      previewSrc.set(val);
      return;
    }
    const filename = extractAttachmentFilename(val);
    if (!filename) {
      lastPreviewKey = "";
      previewSrc.set(null);
      return;
    }
    if (lastPreviewKey === filename) return;
    lastPreviewKey = filename;
    void store.catalog
      .fetchAttachmentPreview(filename)
      .then((dataUrl) => {
        if (lastPreviewKey === filename) {
          previewSrc.set(dataUrl);
        }
      })
      .catch(() => {
        if (lastPreviewKey === filename) {
          previewSrc.set(null);
        }
      });
  });

  const handleUploadDataUrl = async (dataUrl: string) => {
    uploading.set(true);
    errorMsg.set(null);
    try {
      const spooled = await store.catalog.spoolAttachment(dataUrl);
      previewSrc.set(dataUrl);
      props.onChange(spooled.path);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      uploading.set(false);
    }
  };

  const handleChooseFile = async () => {
    errorMsg.set(null);
    try {
      const picked = await Picker.pickFiles({
        filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif"] }],
        maxSize: 10 * 1024 * 1024,
      });
      const first = picked[0];
      if (!first) return;
      if (first.status === "tooLarge" || !first.file) {
        errorMsg.set(L("Image exceeds 10 MiB limit", "图片超过 10 MiB 限制"));
        return;
      }
      const dataUrl = await fileToDataUrl(first.file);
      await handleUploadDataUrl(dataUrl);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    }
  };

  const handlePasteFromClipboard = async () => {
    errorMsg.set(null);
    try {
      const clipImg = await Clipboard.readImage();
      if (clipImg?.url) {
        const resp = await fetch(clipImg.url);
        const buf = await resp.arrayBuffer();
        const dataUrl = arrayBufferToDataUrl(buf, "image/png");
        await handleUploadDataUrl(dataUrl);
        return;
      }
      const clipText = (await Clipboard.readText()).trim();
      if (isDataImageUri(clipText)) {
        await handleUploadDataUrl(clipText);
        return;
      }
      if (clipText) {
        props.onChange(clipText);
      } else {
        errorMsg.set(L("Clipboard has no image or path", "剪贴板中没有图片或路径"));
      }
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    }
  };

  const handlePasteEvent = (e: PasteEvent) => {
    const pastedFile = e.files[0];
    if (pastedFile) {
      void fileToDataUrl(pastedFile)
        .then((dataUrl) => handleUploadDataUrl(dataUrl))
        .catch((err) => {
          errorMsg.set(err instanceof Error ? err.message : String(err));
        });
      return;
    }
    const text = e.text.trim();
    if (isDataImageUri(text)) {
      void handleUploadDataUrl(text);
    }
  };

  return (
    <View style={{ gap: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <View style={{ flex: 1, minWidth: 0 }}>
          <Input
            testID={props.testID}
            value={props.value}
            placeholder={`${props.placeholder} (path, <conn>:<path>, or data:image/...)`}
            pasteBehavior="report"
            pasteMaxSize={10 * 1024 * 1024}
            onPaste={(e) => {
              if (e.files.length > 0 || isDataImageUri(e.text)) {
                handlePasteEvent(e);
              } else if (e.text) {
                props.onChange(e.text);
              }
            }}
            onChange={(val) => {
              errorMsg.set(null);
              props.onChange(val);
            }}
            onSubmit={props.onSubmit}
          />
        </View>
        <Button
          size="sm"
          variant="outline"
          icon="folder"
          loading={uploading()}
          label={L("Choose", "选择图片")}
          testID={props.testID ? `${props.testID}-pick-btn` : undefined}
          onPress={() => void handleChooseFile()}
        />
        <Button
          size="sm"
          variant="ghost"
          icon="copy"
          loading={uploading()}
          label={L("Paste", "粘贴截图")}
          testID={props.testID ? `${props.testID}-paste-btn` : undefined}
          onPress={() => void handlePasteFromClipboard()}
        />
        <If when={Boolean(props.value.trim())}>
          <Button
            size="sm"
            variant="ghost"
            icon="close"
            label={L("Clear", "清除")}
            onPress={() => {
              errorMsg.set(null);
              previewSrc.set(null);
              props.onChange("");
            }}
          />
        </If>
      </View>

      <If when={Boolean(previewSrc())}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 10,
            padding: 8,
            borderRadius: corner.item,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: alpha(colors.text, 0.02),
          }}
        >
          <Image
            testID={props.testID ? `${props.testID}-preview` : undefined}
            src={previewSrc()!}
            style={{
              width: 56,
              height: 56,
              borderRadius: corner.item - 2,
              borderCurve: "continuous",
              objectFit: "cover",
            }}
          />
          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
            <Text style={{ fontSize: 12, fontWeight: "500", color: colors.text }}>
              {L("Image ready", "图片已就绪")}
            </Text>
            <Text style={{ fontSize: 11.5, fontFamily: mono, color: colors.faint, numberOfLines: 1 }}>
              {props.value}
            </Text>
          </View>
        </View>
      </If>

      <If when={Boolean(errorMsg())}>
        <Text style={{ fontSize: 12, color: colors.danger }}>{errorMsg()!}</Text>
      </If>
    </View>
  );
}

/** Shared schema-driven input form with typed controls and collapsible defaulted optional fields. */
export function SchemaInputForm(props: SchemaInputFormProps) {
  const defaultsOpen = signal(false);

  let lastResetKey = props.resetKey ?? null;
  effect(() => {
    const curKey = props.resetKey ?? null;
    if (curKey !== lastResetKey) {
      lastResetKey = curKey;
      defaultsOpen.set(false);
    }
  });

  const collapsedDefaultFields = () => {
    const opts = props.fields.filter(isDefaultedOptionalField);
    return opts.length > 2 ? opts : [];
  };

  const primaryFields = () => {
    if (collapsedDefaultFields().length === 0) return props.fields;
    return props.fields.filter((f) => !isDefaultedOptionalField(f));
  };

  const setFieldValue = (name: string, value: string) => {
    props.onChange({
      ...props.values,
      [name]: value,
    });
  };

  const fieldTestId = (name: string) =>
    props.testIdPrefix ? `${props.testIdPrefix}-${name}` : undefined;

  const renderField = (field: () => InferredInputField) => (
    <If
      when={field().field_type === "boolean"}
      else={
        <Field
          label={field().title || field().name}
          required={field().required}
          description={field().description ?? undefined}
        >
          <If
            when={field().enum_values.length > 0}
            else={
              <If
                when={field().field_type === "string" && field().format === "image"}
                else={
                  <If
                    when={Boolean(field().secret)}
                    else={
                      <Input
                        testID={fieldTestId(field().name)}
                        value={props.values[field().name] ?? ""}
                        placeholder={field().name}
                        onChange={(val) => setFieldValue(field().name, val)}
                        onSubmit={props.onSubmit}
                      />
                    }
                  >
                    <SecretRefInput
                      testID={fieldTestId(field().name)}
                      value={props.values[field().name] ?? ""}
                      placeholder={field().name}
                      onChange={(val) => setFieldValue(field().name, val)}
                    />
                  </If>
                }
              >
                <ImageInputField
                  testID={fieldTestId(field().name)}
                  placeholder={field().name}
                  value={props.values[field().name] ?? ""}
                  onChange={(val) => setFieldValue(field().name, val)}
                  onSubmit={props.onSubmit}
                />
              </If>
            }
          >
            <SelectField
              testID={fieldTestId(field().name)}
              value={props.values[field().name] || null}
              items={field().enum_values.map((v) => ({ value: v, title: v }))}
              placeholder={L("Select option…", "请选择…")}
              onChange={(val) => setFieldValue(field().name, val ?? "")}
            />
          </If>
        </Field>
      }
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          paddingVertical: 4,
          gap: 12,
        }}
      >
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
            {field().title || field().name}
          </Text>
          <If when={Boolean(field().description)}>
            <Text style={{ fontSize: 12, color: colors.faint }}>
              {field().description!}
            </Text>
          </If>
        </View>
        <Switch
          testID={fieldTestId(field().name)}
          checked={props.values[field().name] === "true"}
          onChange={(checked) => setFieldValue(field().name, checked ? "true" : "false")}
        />
      </View>
    </If>
  );

  return (
    <View style={{ gap: props.compact ? 10 : 12 }}>
      <If when={props.fields.length === 0}>
        <If
          when={Boolean(props.onRawJsonFallbackChange)}
          else={
            <Text style={{ fontSize: 13, color: colors.muted }}>
              {props.emptyText ??
                L(
                  "No input variables declared or scanned; switch to Raw JSON if passing custom fields.",
                  "未声明或扫描到输入变量；如需传入自定义字段请切换到原始 JSON。",
                )}
            </Text>
          }
        >
          <Field label={L("Input JSON", "输入 JSON")}>
            <Textarea
              monospace
              minHeight={84}
              value={props.rawJsonFallback ?? "{}"}
              placeholder='{"key": "value"}'
              onChange={(val) => props.onRawJsonFallbackChange?.(val)}
            />
          </Field>
        </If>
      </If>

      <Each of={primaryFields()} key={(f) => f.name}>
        {(field) => renderField(field)}
      </Each>

      <If when={collapsedDefaultFields().length > 0}>
        <Collapsible
          open={defaultsOpen()}
          style={{ gap: 10, paddingTop: 2 }}
          content={
            <View
              style={{
                gap: 10,
                padding: 10,
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: alpha(colors.text, 0.02),
              }}
            >
              <Each of={collapsedDefaultFields()} key={(f) => f.name}>
                {(field) => renderField(field)}
              </Each>
            </View>
          }
        >
          <DisclosureButton
            testID={props.defaultsToggleTestID}
            expanded={defaultsOpen()}
            accessibilityLabel={L("Default config parameters", "默认配置参数")}
            onPress={() => defaultsOpen.set(!defaultsOpen())}
            hoverStyle={{ opacity: 0.8 }}
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
              alignSelf: "flex-start",
              paddingVertical: 2,
            }}
          >
            <Icon name={defaultsOpen() ? "chevron-down" : "chevron"} size={13} tint={colors.faint} />
            <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
              {L(
                `Default config parameters (${collapsedDefaultFields().length})`,
                `默认配置参数 (${collapsedDefaultFields().length})`,
              )}
            </Text>
          </DisclosureButton>
        </Collapsible>
      </If>
    </View>
  );
}
