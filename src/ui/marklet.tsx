import { cleanup, createMotion, effect, keymap, Overlay, signal, Text, token, untracked, View, type JSX, type ViewRef, type ViewStyle } from "nsh";
import {
  AlertDialog,
  Button as BaseButton,
  Collapsible as BaseCollapsible,
  Command,
  type CommandItem,
  Dialog as BaseDialog,
  Editor as BaseEditor,
  type EditorDiagnostic,
  Input as BaseInput,
  Menu as BaseMenu,
  ResizablePanel,
  ResizablePanelGroup,
  Select as BaseSelect,
  type SelectItem,
  TextView as BaseTextView,
  Toast,
  ToastManager,
  ToastStack,
} from "nsh/base";
import { isAvailable as hasWindow, titleBar } from "nsh/desktop";
import { L } from "../lib/i18n";
import { IconButton, Indicator, Kbd, statusColor } from "./controls";
import { Icon, type IconName } from "./icons";
import { handleThumb } from "./index";
import { MenuPanel, menuBox, menuEnter } from "./menu";
import { popIn, popupSurface } from "./popup";
import { cardEdge } from "./settings";
import { alpha, colors, finish, focusRing, hovered, mono, motion, tints } from "./theme";
import { corner, duration, fill, font, leading, menuGlass, size, space, touch } from "./tokens";

export type ToastTone = "info" | "success" | "warning" | "danger";

export interface AppToastPayload {
  id?: string;
  title: string;
  description?: string;
  tone?: ToastTone;
  timeoutMs?: number;
}

interface StoredToast {
  id: string;
  title: string;
  description?: string;
  tone: ToastTone;
}

const toastManager = new ToastManager();
const visibleToasts = signal(toastManager.visible(4));
const toastsPaused = signal(false);
let toastCounter = 0;
let toastPoll: ReturnType<typeof setInterval> | null = null;

function syncToasts() {
  visibleToasts.set(toastManager.visible(4));
  if (toastManager.len() > 0 && !toastPoll) {
    toastPoll = setInterval(() => {
      const adv = toastManager.advance(toastsPaused());
      if (adv.changed || toastManager.len() !== visibleToasts().length) {
        visibleToasts.set(toastManager.visible(4));
      }
      if (toastManager.len() === 0 && toastPoll) {
        clearInterval(toastPoll);
        toastPoll = null;
      }
    }, 250);
  } else if (toastManager.len() === 0 && toastPoll) {
    clearInterval(toastPoll);
    toastPoll = null;
  }
}

export function pushToast(payload: AppToastPayload): string {
  const id = payload.id ?? `toast_${++toastCounter}`;
  const stored: StoredToast = {
    id,
    title: payload.title,
    description: payload.description,
    tone: payload.tone ?? "info",
  };
  toastManager.push(id, stored, { timeout: payload.timeoutMs ?? 4500 });
  syncToasts();
  return id;
}

export function dismissToast(id: string) {
  toastManager.dismiss(id);
  syncToasts();
}

export function AppToastStack() {
  cleanup(() => {
    if (toastPoll) {
      clearInterval(toastPoll);
      toastPoll = null;
    }
  });

  const toneDotStatus = (tone: ToastTone) => {
    switch (tone) {
      case "success":
        return "done" as const;
      case "warning":
        return "waiting" as const;
      case "danger":
        return "error" as const;
      default:
        return "running" as const;
    }
  };

  return (
    <If when={visibleToasts().length > 0}>
      <Overlay
        style={{
          position: "absolute",
          right: 16,
          bottom: 16,
          width: 340,
          alignItems: "flex-end",
          pointerEvents: "box-none",
        }}
      >
        <ToastStack
          placement="bottomRight"
          onExpandedChange={(e) => toastsPaused.set(e.expanded)}
          onCancel={() => {
            const list = visibleToasts();
            const last = list[list.length - 1];
            if (last) dismissToast(last.id);
          }}
          style={{ width: 340, pointerEvents: "box-none" }}
        >
          <Each of={visibleToasts()} key={(entry) => entry.id}>
            {(entry) => {
              const data = () => entry().value as StoredToast;
              return (
                <Toast
                  transitionStatus={entry().status}
                  swipeDirection="right"
                  accessibilityLabel={data().title}
                  onDismissRequest={() => dismissToast(entry().id)}
                  style={{
                    width: "100%",
                    paddingHorizontal: 14,
                    paddingVertical: 11,
                    ...menuGlass(colors.popover, 12),
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
                    <View style={{ paddingTop: 6 }}>
                      <Indicator status={toneDotStatus(data().tone)} />
                    </View>
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <Text style={{ fontSize: 13.5, lineHeight: 19, fontWeight: "500", color: colors.popoverText }}>
                        {data().title}
                      </Text>
                      <If when={data().description}>
                        <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.muted, numberOfLines: 2 }}>
                          {data().description}
                        </Text>
                      </If>
                    </View>
                    <IconButton icon="close" label={L("Dismiss", "关闭")} size="sm" onPress={() => dismissToast(entry().id)} />
                  </View>
                </Toast>
              );
            }}
          </Each>
        </ToastStack>
      </Overlay>
    </If>
  );
}

/** Animated disclosure region backed by `nsh/base`'s `Collapsible`. */
export function Collapsible(props: {
  open: boolean;
  reveal?: boolean;
  content: JSX.Element;
  style?: ViewStyle;
  children?: JSX.Element;
}) {
  return (
    <BaseCollapsible
      open={props.open}
      reveal={props.reveal ?? true}
      revealSpring={motion.control}
      content={props.content}
      style={props.style}
    >
      {props.children}
    </BaseCollapsible>
  );
}

/** Semantic disclosure trigger wrapping `nsh/base`'s `Button` with `expanded` state. */
export function DisclosureButton(props: {
  expanded: boolean;
  onPress: () => void;
  accessibilityLabel?: string;
  testID?: string;
  hoverStyle?: ViewStyle;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <BaseButton
      testID={props.testID}
      expanded={props.expanded}
      accessibilityLabel={props.accessibilityLabel}
      onPress={() => props.onPress()}
      hoverStyle={props.hoverStyle}
      focusStyle={focusRing()}
      style={props.style}
    >
      {props.children}
    </BaseButton>
  );
}

/**
 * Two-tier Progressive Disclosure container (`DESIGN.md §6`):
 * Starts expanded when `configuredCount > 0` (on initial mount / `resetKey` change) and preserves
 * manual toggle state while the same `resetKey` remains active.
 */
export function AdvancedSection(props: {
  title?: string;
  configuredCount: number;
  defaultExpanded?: boolean;
  resetKey?: string | number;
  testID?: string;
  children: JSX.Element;
}) {
  const expanded = signal<boolean>(props.defaultExpanded ?? props.configuredCount > 0);
  let lastResetKey = props.resetKey;

  effect(() => {
    const nextKey = props.resetKey;
    if (nextKey !== lastResetKey) {
      lastResetKey = nextKey;
      const count = untracked(() => props.configuredCount);
      expanded.set(props.defaultExpanded ?? count > 0);
    }
  });

  const headerText = () => {
    const count = props.configuredCount;
    if (props.title) {
      return count > 0
        ? `${props.title} · ${L(`${count} configured`, `已配置 ${count} 项`)}`
        : props.title;
    }
    return count > 0
      ? L(`Advanced · ${count} configured`, `高级 · 已配置 ${count} 项`)
      : L("Advanced", "高级");
  };

  return (
    <View
      style={{
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.015),
        overflow: "hidden",
      }}
    >
      <DisclosureButton
        expanded={expanded()}
        testID={props.testID}
        accessibilityLabel={headerText()}
        onPress={() => expanded.update((v) => !v)}
        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 9,
        }}
      >
        <>
          <View
            style={{
              transform: [{ rotate: expanded() ? "90deg" : "0deg" }],
              transitionProperty: "transform",
              transitionDuration: duration.settle,
            }}
          >
            <Icon name="chevron" size={13} tint={colors.faint} />
          </View>
          <Text
            style={{
              flex: 1,
              fontSize: 12.5,
              fontWeight: "600",
              color: props.configuredCount > 0 ? colors.text : colors.muted,
            }}
          >
            {headerText()}
          </Text>
        </>
      </DisclosureButton>
      <Collapsible
        open={expanded()}
        content={
          <View
            style={{
              paddingHorizontal: 12,
              paddingBottom: 12,
              paddingTop: 10,
              borderTopWidth: 1,
              borderTopColor: cardEdge(),
              gap: 12,
            }}
          >
            {props.children}
          </View>
        }
      />
    </View>
  );
}

/** Label + control + optional helper / error slot (wires `accessibilityDescribedBy` when child uses render fn). */
export function Field(props: {
  label: string;
  required?: boolean;
  description?: string;
  error?: string;
  children: JSX.Element | ((describedBy: () => ViewRef | null) => JSX.Element);
}) {
  const descRef = signal<ViewRef | null>(null);
  return (
    <View style={{ gap: 6 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 3 }}>
        <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: colors.text }}>{props.label}</Text>
        <If when={props.required}>
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: colors.danger }}>*</Text>
        </If>
      </View>
      {typeof props.children === "function" ? props.children(descRef) : props.children}
      <If when={props.error} else={
        <If when={props.description}>
          <Text ref={(r) => descRef.set(r)} style={{ fontSize: 12.5, lineHeight: 17, color: colors.faint }}>{props.description}</Text>
        </If>
      }>
        <Text ref={(r) => descRef.set(r)} style={{ fontSize: 12.5, lineHeight: 17, color: colors.danger }}>{props.error}</Text>
      </If>
    </View>
  );
}

/** Multi-line text input in the field look. */
export function Textarea(props: {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  monospace?: boolean;
  minHeight?: number;
  readonly?: boolean;
  testID?: string;
  accessibilityLabel?: string;
  accessibilityDescribedBy?: ViewRef | null;
  style?: ViewStyle;
}) {
  return (
    <BaseInput
      multiline
      testID={props.testID}
      value={props.value}
      placeholder={props.placeholder}
      readonly={props.readonly}
      accessibilityLabel={props.accessibilityLabel ?? props.placeholder}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      class="placeholder:text-faint"
      onChange={({ value }) => props.onChange(value)}
      hoverStyle={{ borderColor: alpha(colors.text, 0.28) }}
      focusStyle={focusRing()}
      style={{
        minHeight: props.minHeight ?? 96,
        paddingHorizontal: space.lg,
        paddingVertical: space.md,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.fieldBorder,
        backgroundColor: colors.field,
        color: colors.text,
        fontFamily: props.monospace ? mono : undefined,
        fontSize: props.monospace ? 13 : font.md,
        transitionProperty: "border-color",
        transitionDuration: duration.quick,
        ...props.style,
      }}
    />
  );
}

/** Single-value selector styled as a field with a popover menu list. */
export function SelectField(props: {
  value: string | null;
  items: SelectItem[];
  onChange: (value: string | null) => void;
  placeholder?: string;
  searchable?: boolean;
  searchPlaceholder?: string;
  query?: string;
  onQueryChange?: (query: string) => void;
  disabled?: boolean;
  size?: "sm" | "md";
  accessibilityLabel?: string;
  accessibilityDescribedBy?: ViewRef | null;
  testID?: string;
  style?: ViewStyle;
}) {
  const sm = () => props.size === "sm";
  const selectedTitle = () => {
    const found = props.items.find((item) => item.value === props.value);
    return found?.title ?? null;
  };

  return (
    <BaseSelect
      testID={props.testID}
      value={props.value}
      items={props.items}
      placeholder={props.placeholder}
      searchable={props.searchable}
      searchPlaceholder={props.searchPlaceholder ?? L("Search…", "搜索…")}
      searchAccessibilityLabel={props.searchPlaceholder ?? L("Search options", "搜索选项")}
      query={props.query}
      onQueryChange={props.onQueryChange ? ({ query }) => props.onQueryChange?.(query) : undefined}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel ?? props.placeholder ?? "Select option"}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      onChange={({ value }) => props.onChange(value)}
      popupStyle={{
        ...popupSurface(),
        minWidth: 180,
        transitionProperty: "opacity, transform",
        transitionDuration: 150,
        transitionTimingFunction: "ease-out",
      }}
      popupStartingStyle={{ opacity: 0, transform: [{ scale: 0.96 }, { translateY: -4 }] }}
      searchStyle={{
        color: colors.text,
        fontSize: 13.5,
        paddingHorizontal: space.md,
        height: 34,
        borderBottomWidth: 0.5,
        borderBottomColor: colors.line,
        backgroundColor: "transparent",
      }}
      empty={
        <View style={{ padding: 14, alignItems: "center" }}>
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {L("No matching options", "无匹配选项")}
          </Text>
        </View>
      }
      itemStyle={{ paddingVertical: 1 }}
      renderItem={(entry) => (
        <View
          testID={props.testID ? `${props.testID}-opt-${entry.value}` : undefined}
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
          style={{
            minHeight: touch ? 40 : 30,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: space.md,
            paddingHorizontal: space.md,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            backgroundColor: entry.value === props.value ? alpha(colors.text, fill.rest) : "transparent",
          }}
        >
          <Text style={{ flex: 1, fontSize: 13.5, color: colors.text, numberOfLines: 1 }}>{entry.title}</Text>
          <If when={entry.value === props.value}>
            <Icon name="check" size={14} tint={colors.info} />
          </If>
        </View>
      )}
      trigger={
        <View
          hoverStyle={props.disabled ? undefined : { borderColor: alpha(colors.text, 0.28) }}
          focusStyle={focusRing()}
          style={{
            minHeight: sm() ? size.controlSm : size.field,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: space.md,
            paddingHorizontal: sm() ? space.md : space.lg,
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: colors.fieldBorder,
            backgroundColor: colors.field,
            opacity: props.disabled ? 0.45 : 1,
            transitionProperty: "border-color, opacity",
            transitionDuration: duration.quick,
            ...props.style,
          }}
        >
          <Text
            style={{
              flex: 1,
              minWidth: 0,
              numberOfLines: 1,
              fontSize: sm() ? font.xs : font.sm,
              color: selectedTitle() ? colors.text : colors.faint,
            }}
          >
            {selectedTitle() ?? props.placeholder ?? "Select…"}
          </Text>
          <Icon name="chevron-down" size={14} tint={colors.faint} />
        </View>
      }
    />
  );
}

/** Borderless code editor sitting flush on the page canvas. */
export function CodeEditor(props: {
  value: string;
  onChange?: (value: string) => void;
  language?: string;
  readonly?: boolean;
  diagnostics?: EditorDiagnostic[];
  fontSize?: number;
  minHeight?: number;
  flex?: boolean;
  testID?: string;
}) {
  const editorFontSize = () => props.fontSize ?? 13;
  return (
    <BaseEditor
      testID={props.testID}
      value={props.value}
      language={props.language ?? "markdown"}
      readOnly={props.readonly}
      diagnostics={props.diagnostics}
      fontFamily={mono}
      fontSize={editorFontSize()}
      lineHeight={Math.round(editorFontSize() * 1.54)}
      softWrap
      onChange={props.onChange ? ({ value }) => props.onChange?.(value) : undefined}
      style={{
        flex: props.flex ? 1 : undefined,
        minHeight: props.minHeight,
        backgroundColor: colors.background,
      }}
      styles={{
        gutter: { backgroundColor: colors.background, paddingHorizontal: 8 },
        lineNumber: { color: colors.faint },
        activeLineNumber: { color: colors.muted },
        line: { color: colors.text },
        activeLine: { backgroundColor: alpha(colors.text, 0.04) },
        selection: { backgroundColor: tints.info },
        content: { paddingVertical: 8 },
      }}
    />
  );
}

/** Readable prose view for workflow Markdown & streaming replies. */
export function MarkdownView(props: { markdown: string; streaming?: boolean }) {
  return (
    <BaseTextView
      markdown={props.markdown}
      selectable
      links="open"
      codeBlockActions={[{ id: "copy" }]}
      options={props.streaming ? { streaming: true } : undefined}
      styles={{
        root: { color: colors.text, fontSize: 14.5, lineHeight: 24 },
        paragraph: { color: colors.text, fontSize: 14.5, lineHeight: 24 },
        heading: { color: colors.text, fontWeight: "600" },
        code: {
          fontFamily: mono,
          fontSize: 13,
          color: colors.code,
          backgroundColor: alpha(colors.text, 0.07),
          paddingHorizontal: 4,
          borderRadius: 4,
        },
        codeBlock: {
          backgroundColor: colors.inset,
          borderRadius: corner.field,
          borderColor: colors.line,
          borderWidth: 1,
          padding: 12,
        },
        codeBlockCode: {
          fontFamily: mono,
          fontSize: 12.5,
          lineHeight: 19,
          color: colors.code,
        },
        link: { color: token("link") },
      }}
    />
  );
}

/** Inset monospaced code/JSON block. */
export function CodeBlock(props: { text: string; style?: ViewStyle }) {
  return (
    <View
      selectable
      style={{
        padding: 12,
        borderRadius: corner.field,
        borderCurve: "continuous",
        backgroundColor: colors.inset,
        ...props.style,
      }}
    >
      <Text style={{ fontFamily: mono, fontSize: 12.5, lineHeight: 19, color: colors.code }}>
        {props.text}
      </Text>
    </View>
  );
}

/** Centered modal dialog using Noop's dialog tokens and popIn entrance. */
export function ModalDialog(props: {
  open: boolean;
  title: string;
  description?: string;
  onOpenChange: (open: boolean) => void;
  testID?: string;
  width?: number;
  children: JSX.Element;
}) {
  const m = createMotion({ enter: popIn("bottom", 8) });
  effect(() => {
    if (props.open) void m.play(popIn("bottom", 8));
  });

  return (
    <BaseDialog
      open={props.open}
      testID={props.testID}
      animation="fade"
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      onOpenChange={({ open }) => props.onOpenChange(open)}
      backdropStyle={{ backgroundColor: token("scrim") }}
      style={{ flex: 1, alignItems: "center", justifyContent: "center", padding: 16, pointerEvents: "box-none" }}
    >
      <View
        style={{
          width: "100%",
          maxWidth: props.width ?? 480,
          maxHeight: "100%",
          borderRadius: corner.dialog,
          borderCurve: "continuous",
          padding: 20,
          gap: 16,
          backgroundColor: colors.popover,
          ...finish.menu,
          ...m.style,
        }}
      >
        <View style={{ gap: 4 }}>
          <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: colors.text }}>
            {props.title}
          </Text>
          <If when={props.description}>
            <Text style={{ fontSize: 13.5, lineHeight: 19, color: colors.muted }}>
              {props.description}
            </Text>
          </If>
        </View>
        {props.children}
      </View>
    </BaseDialog>
  );
}

/** Native destructive confirmation alert dialog. */
export async function confirmDestructiveAction(opts: {
  title: string;
  description: string;
  confirmLabel: string;
}): Promise<boolean> {
  const res = await AlertDialog.show({
    title: opts.title,
    description: opts.description,
    actions: [
      { id: "cancel", label: L("Cancel", "取消"), role: "cancel" },
      { id: "confirm", label: opts.confirmLabel, role: "destructive" },
    ],
  });
  return res.action === "confirm";
}

/** Centered command palette modal for quick workspace jumps & actions. */
export function CommandPalette(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSelect?: (id: string) => void;
  items: CommandItem[];
  placeholder?: string;
  emptyText?: string;
  accessibilityLabel?: string;
  searchAccessibilityLabel?: string;
}) {
  const query = signal("");

  return (
    <BaseDialog
      open={props.open}
      animation="fade"
      accessibilityLabel={props.accessibilityLabel ?? L("Command Palette", "命令面板")}
      onOpenChange={({ open }) => {
        if (!open) query.set("");
        props.onOpenChange(open);
      }}
      backdropStyle={{ backgroundColor: token("scrim") }}
      style={{ flex: 1, alignItems: "center", paddingTop: 88, paddingHorizontal: 16, pointerEvents: "box-none" }}
    >
      <View
        style={{
          width: "100%",
          maxWidth: 560,
          borderRadius: corner.dialog,
          borderCurve: "continuous",
          overflow: "hidden",
          ...menuGlass(colors.popover, corner.dialog),
        }}
      >
        <Command
          items={props.items}
          query={query()}
          autoFocus
          placeholder={props.placeholder ?? L("Search commands, workflows, sessions…", "搜索命令、工作流、运行记录…")}
          accessibilityLabel={props.accessibilityLabel ?? L("Command Palette", "命令面板")}
          searchAccessibilityLabel={props.searchAccessibilityLabel ?? L("Filter commands", "筛选命令")}
          onQueryChange={(e) => query.set(e.query)}
          onSelect={(e) => {
            query.set("");
            props.onOpenChange(false);
            props.onSelect?.(e.id);
          }}
          onCancel={() => {
            query.set("");
            props.onOpenChange(false);
          }}
          searchPrefix={<Icon name="search" size={15} tint={colors.faint} />}
          searchBarStyle={{
            flexDirection: "row",
            alignItems: "center",
            gap: 10,
            paddingHorizontal: 14,
            height: 46,
            borderBottomWidth: 0.5,
            borderBottomColor: colors.line,
          }}
          searchStyle={{
            flex: 1,
            color: colors.text,
            fontSize: 14.5,
            backgroundColor: "transparent",
          }}
          listStyle={{ maxHeight: 340, padding: 6 }}
          groupStyle={{
            paddingHorizontal: 10,
            paddingTop: 10,
            paddingBottom: 4,
            fontSize: 11.5,
            fontWeight: "600",
            color: colors.faint,
          }}
          separatorStyle={{ height: 0.5, marginVertical: 4, marginHorizontal: 8, backgroundColor: colors.line }}
          renderItem={(entry) => (
            <View
              hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
              style={{
                height: 34,
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
                paddingHorizontal: 10,
                borderRadius: corner.item,
                borderCurve: "continuous",
              }}
            >
              <Text style={{ flex: 1, fontSize: 13.5, color: colors.text, numberOfLines: 1 }}>{entry.label}</Text>
              <If when={entry.shortcutLabel}>
                <Kbd keys={entry.shortcutLabel!} />
              </If>
            </View>
          )}
          empty={
            <View style={{ padding: 24, alignItems: "center" }}>
              <Text style={{ fontSize: 13.5, color: colors.faint }}>
                {props.emptyText ?? L("No matching commands", "没有匹配的命令")}
              </Text>
            </View>
          }
        />
      </View>
    </BaseDialog>
  );
}

/** Anchored dropdown menu matching Noop's MenuPanel surface. */
export function DropdownMenu(props: {
  trigger: JSX.Element;
  placement?: "top" | "bottom" | "left" | "right";
  align?: "start" | "center" | "end";
  children: JSX.Element;
}) {
  const side = () => props.placement ?? "bottom";
  return (
    <BaseMenu
      trigger={props.trigger}
      placement={side()}
      align={props.align ?? "start"}
      offset={6}
      margin={8}
      popupStyle={menuBox()}
      popupStartingStyle={menuEnter(side())}
    >
      <MenuPanel>{props.children}</MenuPanel>
    </BaseMenu>
  );
}

/** Draggable window title / page bar aligned with macOS traffic lights when sidebar is hidden. */
export function PageBar(props: {
  title: string;
  detail?: string | JSX.Element;
  back?: { label: string; onPress: () => void };
  sidebarOpen?: boolean;
  onOpenSidebar?: () => void;
  testID?: string;
  children?: JSX.Element;
}) {
  const open = () => props.sidebarOpen !== false;
  return (
    <View
      testID={props.testID}
      style={{
        height: size.bar,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingLeft: (!open() && hasWindow ? titleBar().left : 0) + 24,
        paddingRight: (hasWindow ? titleBar().right : 0) + 16,
        borderBottomWidth: 0.5,
        borderBottomColor: colors.line,
        backgroundColor: colors.background,
      }}
    >
      <If when={!open() && props.onOpenSidebar}>
        <IconButton
          icon="sidebar"
          label={L("Show sidebar", "显示侧栏")}
          shortcut={keymap.label("mod+b")}
          onPress={() => props.onOpenSidebar?.()}
        />
      </If>
      <If when={props.back}>
        <View
          role="button"
          accessibilityLabel={L(`Back to ${props.back!.label}`, `返回${props.back!.label}`)}
          onPress={() => props.back!.onPress()}
          hoverStyle={hovered()}
          style={{
            height: touch ? 44 : 32,
            flexDirection: "row",
            alignItems: "center",
            gap: 2,
            paddingLeft: 4,
            paddingRight: 10,
            borderRadius: corner.control,
            borderCurve: "continuous",
          }}
        >
          <Icon name="back" size={18} tint={colors.accent} />
          <Text style={{ fontSize: 14.5, fontWeight: "500", color: colors.accent }}>
            {props.back!.label}
          </Text>
        </View>
      </If>
      <View
        desktop={{ windowDrag: true }}
        style={{ flex: 1, minWidth: 0, alignSelf: "stretch", flexDirection: "row", alignItems: "center", gap: 8 }}
      >
        <Text style={{ flexShrink: 1, minWidth: 0, fontSize: 16, fontWeight: "600", color: colors.text, numberOfLines: 1 }}>
          {props.title}
        </Text>
        <If when={typeof props.detail === "string"} else={props.detail}>
          <Text style={{ flexShrink: 2, minWidth: 0, fontSize: 13.5, color: colors.muted, numberOfLines: 1 }}>
            {props.detail as string}
          </Text>
        </If>
      </View>
      <If when={props.children}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 }}>
          {props.children}
        </View>
      </If>
    </View>
  );
}

/** Centered reading column. */
export function Column(props: { children: JSX.Element; max?: number; gap?: number }) {
  return (
    <View
      style={{
        width: "100%",
        maxWidth: props.max ?? size.column,
        alignSelf: "center",
        paddingHorizontal: 32,
        paddingTop: 24,
        paddingBottom: 48,
        gap: props.gap ?? 28,
      }}
    >
      {props.children}
    </View>
  );
}

/** Quiet upper label above a section block. */
export function SectionLabel(props: { title: string; right?: JSX.Element }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", marginBottom: 8 }}>
      <Text style={{ fontSize: 13, fontWeight: "600", color: colors.muted }}>{props.title}</Text>
      {props.right}
    </View>
  );
}

/** Centered empty state. */
export function Empty(props: {
  icon?: IconName;
  title: string;
  description?: string;
  action?: JSX.Element;
  style?: ViewStyle;
}) {
  return (
    <View
      style={{
        alignItems: "center",
        justifyContent: "center",
        paddingVertical: 56,
        paddingHorizontal: 24,
        gap: 10,
        ...props.style,
      }}
    >
      <If when={props.icon}>
        <Icon name={props.icon!} size={24} tint={colors.faint} />
      </If>
      <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text, textAlign: "center" }}>
        {props.title}
      </Text>
      <If when={props.description}>
        <Text
          style={{
            fontSize: 13.5,
            lineHeight: 20,
            color: colors.muted,
            textAlign: "center",
            maxWidth: 360,
          }}
        >
          {props.description}
        </Text>
      </If>
      <If when={props.action}>
        <View style={{ paddingTop: 6 }}>{props.action}</View>
      </If>
    </View>
  );
}

/** Resizable split pane group with a 1pt hairline divider and subtle hover grip. */
export function SplitPaneGroup(props: {
  axis?: "horizontal" | "vertical";
  style?: ViewStyle;
  children: JSX.Element;
}) {
  const axis = () => props.axis ?? "horizontal";
  return (
    <ResizablePanelGroup
      axis={axis()}
      handleStyle={
        axis() === "horizontal"
          ? { width: 1, backgroundColor: colors.line }
          : { height: 1, backgroundColor: colors.line }
      }
      handleThumbClass={handleThumb}
      style={{ flex: 1, ...props.style }}
    >
      {props.children}
    </ResizablePanelGroup>
  );
}

export function SplitPane(props: {
  size?: number;
  minSize?: number;
  maxSize?: number;
  fixed?: boolean;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <ResizablePanel
      size={props.size}
      minSize={props.minSize}
      maxSize={props.maxSize}
      fixed={props.fixed}
      style={props.style}
    >
      {props.children}
    </ResizablePanel>
  );
}

export type { CommandItem, EditorDiagnostic };
