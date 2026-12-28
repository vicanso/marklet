import { View } from "nsh";
import { L } from "../lib/i18n";
import { useWorkbenchStore } from "../store/workbenchStore";
import { Input, SelectField } from "../ui";

const SINGLE_SECRET_REF_RE = /^\$\{([A-Za-z_][A-Za-z0-9_]*)\}$/;

/**
 * Text input paired with a quick secret-reference selector for `x-secret: true` fields.
 * Supports entering `${SECRET_KEY}`, comma-joined `${A},${B}`, literal values, or leaving empty.
 */
export function SecretRefInput(props: {
  value: string;
  placeholder?: string;
  size?: "sm" | "md";
  testID?: string;
  onChange: (value: string) => void;
}) {
  const store = useWorkbenchStore();
  const secretItems = () => {
    const list = [...store.catalog.secrets()];
    list.sort((a, b) => Number(b.is_set) - Number(a.is_set) || a.key.localeCompare(b.key));
    return list.map((s) => ({
      value: s.key,
      title: s.is_set
        ? s.remark
          ? `${s.key} · ${s.remark}`
          : s.key
        : s.remark
          ? `${s.key} (${L("unset", "未设置")}) · ${s.remark}`
          : `${s.key} (${L("unset", "未设置")})`,
    }));
  };

  const selectedKey = () => {
    const m = props.value.trim().match(SINGLE_SECRET_REF_RE);
    if (!m) return null;
    return secretItems().some((item) => item.value === m[1]) ? m[1] : null;
  };

  const pickerTestId = () => (props.testID ? `${props.testID}-secret-picker` : undefined);

  const handlePickSecret = (picked: string | null) => {
    if (!picked) return;
    const refToken = `\${${picked}}`;
    const trimmedRight = props.value.trimEnd();
    if (trimmedRight.endsWith(",") || trimmedRight.endsWith("，")) {
      props.onChange(`${trimmedRight}${refToken}`);
    } else {
      props.onChange(refToken);
    }
  };

  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
      <Input
        testID={props.testID}
        size={props.size}
        value={props.value}
        placeholder={props.placeholder}
        onChange={props.onChange}
        style={{ flex: 1, minWidth: 0 }}
      />
      <SelectField
        testID={pickerTestId()}
        size={props.size}
        align="end"
        popupMinWidth={280}
        popupMaxWidth={440}
        value={selectedKey()}
        items={secretItems()}
        searchable={secretItems().length >= 6}
        placeholder={L("Secret…", "凭据…")}
        disabled={secretItems().length === 0}
        onChange={handlePickSecret}
        style={{ width: 156 }}
      />
    </View>
  );
}
