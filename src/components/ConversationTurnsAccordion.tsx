import { effect, reduceMotion, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { formatLocalClock } from "../lib/time";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { ConversationTurnView } from "../store/types";
import {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Badge,
  Button,
  colors,
  corner,
  mono,
  SectionLabel,
} from "../ui";

export interface ConversationTurnsAccordionProps {
  workspaceId: string;
  workflowName: string;
  conversationKey: string;
  currentTraceId: string;
  conversationOwner?: string | null;
  /** Optional preloaded turns (primarily for harnesses/tests; bypasses network fetch). */
  turns?: ConversationTurnView[];
  compact?: boolean;
  onOpenTurnRun?: (traceId: string) => void;
}

export function formatConversationValuePreview(value: unknown, maxChars = 220): string {
  if (value === null || value === undefined) return "";
  let raw = "";
  if (typeof value === "string") {
    raw = value.trim();
  } else if (typeof value === "object") {
    const rec = value as Record<string, unknown>;
    const preferred =
      typeof rec.question === "string"
        ? rec.question
        : typeof rec.message === "string"
          ? rec.message
          : typeof rec.prompt === "string"
            ? rec.prompt
            : typeof rec.text === "string"
              ? rec.text
              : typeof rec.answer === "string"
                ? rec.answer
                : null;
    if (preferred !== null) {
      raw = preferred.trim();
    } else {
      try {
        raw = JSON.stringify(value);
      } catch {
        raw = String(value);
      }
    }
  } else {
    raw = String(value);
  }
  const compactText = raw.replace(/\s+/g, " ").trim();
  if (compactText.length <= maxChars) return compactText;
  return `${compactText.slice(0, maxChars - 1)}…`;
}

export function ConversationTurnsAccordion(props: ConversationTurnsAccordionProps) {
  const store = useWorkbenchStore();
  const fetchedTurns = signal<ConversationTurnView[] | null>(null);
  const loading = signal(false);
  const loadError = signal<string | null>(null);
  let requestSeq = 0;

  effect(() => {
    if (props.turns !== undefined) {
      fetchedTurns.set(null);
      loading.set(false);
      loadError.set(null);
      return;
    }
    const wsId = props.workspaceId;
    const owner = (props.conversationOwner && props.conversationOwner.trim()) || props.workflowName;
    const convKey = props.conversationKey.trim();
    // Subscribe to run/conversation lifecycle updates and active trace changes.
    void props.currentTraceId;
    void store.workflows.conversationRevision();
    if (!wsId || !owner || !convKey) {
      fetchedTurns.set([]);
      loading.set(false);
      return;
    }
    const seq = ++requestSeq;
    loading.set(true);
    loadError.set(null);
    void store.conversations
      .fetch(owner, convKey, wsId)
      .then((res) => {
        if (seq !== requestSeq) return;
        fetchedTurns.set(Array.isArray(res.turns) ? res.turns : []);
        loading.set(false);
      })
      .catch((err) => {
        if (seq !== requestSeq) return;
        loadError.set(String(err));
        loading.set(false);
      });
  });

  const allTurns = () => props.turns ?? fetchedTurns() ?? [];
  const priorTurns = () => allTurns().filter((t) => t.run_id !== props.currentTraceId);

  return (
    <View testID="run-conversation-accordion-section" style={{ gap: 8 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <If when={props.compact} else={<SectionLabel title={L("Conversation", "多轮对话")} />}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
              {L("Conversation", "多轮对话")}
            </Text>
          </If>
          <View testID="run-conversation-section-key">
            <Badge
              size="sm"
              variant="info"
              label={props.conversationKey}
            />
          </View>
        </View>
        <Text style={{ fontSize: 12, color: colors.muted }}>
          <If when={loading()}>
            {L("Loading prior turns…", "加载历史轮次…")}
          </If>
          <If when={!loading() && priorTurns().length > 0}>
            {L(
              `${priorTurns().length} prior turn(s)`,
              `${priorTurns().length} 轮前置对话`,
            )}
          </If>
          <If when={!loading() && priorTurns().length === 0 && !loadError()}>
            {L("No prior turns recorded", "暂无更早的对话轮次")}
          </If>
        </Text>
      </View>

      <If when={Boolean(loadError())}>
        <Text style={{ fontSize: 12, color: colors.warn }}>
          {L(
            `Could not load conversation history: ${loadError()}`,
            `无法加载对话历史：${loadError()}`,
          )}
        </Text>
      </If>

      <If when={priorTurns().length > 0}>
        <Accordion variant="card" multiple testID="run-conversation-turns-accordion">
          <Each of={priorTurns()} key={(t) => t.run_id}>
            {(turn, idx) => (
              <AccordionItem value={turn().run_id} testID={`run-prior-turn-item-${turn().run_id}`}>
                <AccordionHeader>
                  <AccordionTrigger
                    testID={`run-prior-turn-trigger-${idx()}`}
                    icon="clock"
                    title={L(
                      `Turn ${turn().turn_index ?? idx() + 1}`,
                      `第 ${turn().turn_index ?? idx() + 1} 轮`,
                    )}
                    subtitle={
                      formatConversationValuePreview(turn().input, 90) ||
                      L("(empty input)", "(无输入)")
                    }
                    badge={
                      turn().actor ? (
                        <Badge size="sm" variant="neutral" label={turn().actor} />
                      ) : undefined
                    }
                    trailing={
                      <Text style={{ fontSize: 11, color: colors.faint }}>
                        {formatLocalClock(turn().at, true)}
                      </Text>
                    }
                  />
                </AccordionHeader>
                <AccordionPanel
                  reveal={!reduceMotion()}
                  testID={`run-prior-turn-panel-${turn().run_id}`}
                >
                  <View style={{ gap: 8 }}>
                    <View
                      style={{
                        borderRadius: corner.control,
                        borderCurve: "continuous",
                        backgroundColor: colors.inset,
                        paddingHorizontal: 10,
                        paddingVertical: 8,
                        gap: 4,
                      }}
                    >
                      <Text style={{ fontSize: 11, fontWeight: "600", color: colors.faint }}>
                        {L("Input", "输入")}
                      </Text>
                      <View selectable>
                        <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.text }}>
                          {formatConversationValuePreview(turn().input, 480) || L("(empty)", "(空)")}
                        </Text>
                      </View>
                    </View>

                    <View
                      style={{
                        borderRadius: corner.control,
                        borderCurve: "continuous",
                        backgroundColor: colors.inset,
                        paddingHorizontal: 10,
                        paddingVertical: 8,
                        gap: 4,
                      }}
                    >
                      <Text style={{ fontSize: 11, fontWeight: "600", color: colors.faint }}>
                        {L("Assistant output", "助手输出")}
                      </Text>
                      <View selectable>
                        <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.text }}>
                          {formatConversationValuePreview(turn().output, 640) ||
                            L("(no output)", "(无输出)")}
                        </Text>
                      </View>
                    </View>

                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        flexWrap: "wrap",
                      }}
                    >
                      <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
                        {turn().run_id}
                      </Text>
                      <Button
                        size="sm"
                        variant="outline"
                        icon="activity"
                        label={L("Open run", "查看该次运行")}
                        testID={`run-prior-turn-open-${idx()}`}
                        onPress={() =>
                          props.onOpenTurnRun
                            ? props.onOpenTurnRun(turn().run_id)
                            : void store.shell.openRunDetail(turn().run_id)
                        }
                      />
                    </View>
                  </View>
                </AccordionPanel>
              </AccordionItem>
            )}
          </Each>
        </Accordion>
      </If>
    </View>
  );
}
