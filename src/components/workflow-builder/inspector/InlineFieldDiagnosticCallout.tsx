import { Text, View } from "nsh";
import { alpha, Button, colors, Icon, tints } from "../../../ui";
import type { DiagnosticQuickFix, FieldDiagnosticSummary } from "../../../lib/workflowDocument";

export interface InlineFieldDiagnosticCalloutProps {
  summary?: FieldDiagnosticSummary | null;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
  testIDPrefix?: string;
}

export function InlineFieldDiagnosticCallout(props: InlineFieldDiagnosticCalloutProps) {
  const activeSummary = () =>
    props.summary && props.summary.messages.length > 0 ? props.summary : null;

  return (
    <If when={activeSummary()}>
      {(summary) => {
        const isWarn = () => summary().severity === "warning";
        const accentColor = () => (isWarn() ? colors.warn : colors.danger);
        const bgColor = () => (isWarn() ? tints.warn : alpha(colors.danger, 0.08));
        const borderColor = () =>
          isWarn() ? alpha(colors.warn, 0.3) : alpha(colors.danger, 0.28);

        return (
          <View
            testID={props.testIDPrefix}
            style={{
              marginTop: 4,
              paddingHorizontal: 9,
              paddingVertical: 6,
              borderRadius: 7,
              backgroundColor: bgColor(),
              borderWidth: 1,
              borderColor: borderColor(),
              gap: 6,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 6 }}>
              <View style={{ paddingTop: 1 }}>
                <Icon name="alert" size={13} tint={accentColor()} />
              </View>
              <View style={{ flex: 1, gap: 2 }}>
                <Each of={summary().messages} key={(msg) => msg}>
                  {(msg) => (
                    <Text
                      style={{
                        fontSize: 11.5,
                        lineHeight: 16,
                        color: accentColor(),
                      }}
                    >
                      {msg()}
                    </Text>
                  )}
                </Each>
              </View>
            </View>
            <If when={summary().quickFixes.length > 0 && Boolean(props.onApplyQuickFix)}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                <Each
                  of={summary().quickFixes}
                  key={(f) =>
                    `${f.kind}:${f.kind === "reconnect_mcp" ? f.serverName : f.kind === "set_terminal" ? f.targetStepId : f.kind === "remove_disallowed_fields" ? f.targetStepId ?? "" : ""}`
                  }
                >
                  {(fix) => (
                    <Button
                      size="sm"
                      variant="outline"
                      label={fix().label}
                      testID={
                        props.testIDPrefix
                          ? `${props.testIDPrefix}-fix-${fix().kind}`
                          : undefined
                      }
                      onPress={() => props.onApplyQuickFix?.(fix())}
                    />
                  )}
                </Each>
              </View>
            </If>
          </View>
        );
      }}
    </If>
  );
}
