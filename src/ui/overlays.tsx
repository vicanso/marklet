import {
  cleanup,
  createMotion,
  effect,
  linkedSignal,
  Overlay,
  reduceMotion,
  signal,
  Text,
  token,
  untracked,
  View,
  type JSX,
  type ViewStyle,
} from "nsh";
import {
  AlertDialog,
  Command,
  type CommandEntry,
  type CommandItem,
  Dialog as BaseDialog,
  Menu as BaseMenu,
  type Placement,
  Sheet as BaseSheet,
  Toast,
  ToastManager,
  ToastStack,
} from "nsh/base";
import { L } from "../lib/i18n";
import { IconButton, Indicator, Kbd } from "./controls";
import { Icon } from "./icons";
import { MenuPanel, menuBox, menuEnter } from "./menu";
import { dialogEnter, dialogExit } from "./popup";
import { cardEdge } from "./settings";
import { alpha, colors } from "./theme";
import { corner, duration, fill, menuGlass, tracking } from "./tokens";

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

let toastManager = new ToastManager();
const visibleToasts = signal(toastManager.visible(4));
const toastsPaused = signal(false);
let toastCounter = 0;
let toastPoll: ReturnType<typeof setInterval> | null = null;
let toastsSuppressed = false;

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

export function clearAllToasts() {
  if (toastPoll) {
    clearInterval(toastPoll);
    toastPoll = null;
  }
  toastManager.dispose();
  toastManager = new ToastManager();
  toastsPaused.set(false);
  visibleToasts.set([]);
}

export function setToastSuppressed(suppressed: boolean) {
  toastsSuppressed = suppressed;
  if (suppressed) {
    clearAllToasts();
  }
}

export function pushToast(payload: AppToastPayload): string {
  const id = payload.id ?? `toast_${++toastCounter}`;
  if (toastsSuppressed) {
    return id;
  }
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

  const frontActiveToastId = () => {
    const active = visibleToasts().filter((e) => e.status !== "ending");
    return active[active.length - 1]?.id;
  };

  return (
    <If when={visibleToasts().length > 0}>
      <Overlay
        testID="app-toast-stack"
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
                  role={data().tone === "danger" || data().tone === "warning" ? "alert" : "status"}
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
                      <Text style={{ fontSize: 13.5, lineHeight: 19, letterSpacing: tracking.meta, fontWeight: "500", color: colors.popoverText }}>
                        {data().title}
                      </Text>
                      <If when={data().description}>
                        <Text style={{ fontSize: 12.5, lineHeight: 18, letterSpacing: tracking.caption, color: colors.muted, numberOfLines: 2 }}>
                          {data().description}
                        </Text>
                      </If>
                    </View>
                    <IconButton
                      testID={entry().id === frontActiveToastId() ? "app-toast-dismiss" : undefined}
                      icon="close"
                      label={L("Dismiss", "关闭")}
                      size="sm"
                      onPress={() => dismissToast(entry().id)}
                    />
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

/**
 * Delayed-unmount dialog presence controller: mounts synchronously when `isOpen()` turns
 * `true` (playing `dialogEnter`) and keeps `<BaseDialog open={false}>` mounted for `160ms`
 * (`duration.fade`) when `isOpen()` turns `false` so `dialogExit` and scrim fade complete
 * symmetrically. Interrupting mid-exit re-targets smoothly from live animated values.
 */
function createDialogPresence(
  isOpen: () => boolean,
  opts?: { enterDistance?: number; exitDistance?: number; onExited?: () => void },
) {
  const enterDist = opts?.enterDistance ?? 8;
  const exitDist = opts?.exitDistance ?? 6;
  const initiallyOpen = untracked(isOpen);
  let wasOpen = initiallyOpen;
  let prevOpen = initiallyOpen;
  let exiting = false;
  let exitTimer: ReturnType<typeof setTimeout> | undefined;

  const mounted = linkedSignal<boolean>(() => {
    const open = isOpen();
    if (open) {
      wasOpen = true;
      return true;
    }
    return wasOpen;
  });

  const m = createMotion(
    initiallyOpen
      ? { enter: dialogEnter(enterDist) }
      : {
          initial: reduceMotion()
            ? { opacity: 0 }
            : { opacity: 0, scale: 0.96, translateY: enterDist },
        },
  );

  cleanup(() => {
    if (exitTimer !== undefined) {
      clearTimeout(exitTimer);
      exitTimer = undefined;
    }
  });

  effect(() => {
    const open = isOpen();
    if (open === prevOpen) return;
    prevOpen = open;

    if (open) {
      wasOpen = true;
      if (exitTimer !== undefined) {
        clearTimeout(exitTimer);
        exitTimer = undefined;
      }
      if (!exiting) {
        if (reduceMotion()) {
          m.opacity.set(0);
          m.scale.set(1);
          m.translateY.set(0);
        } else {
          m.opacity.set(0);
          m.scale.set(0.96);
          m.translateY.set(enterDist);
        }
      }
      exiting = false;
      void m.play(dialogEnter(enterDist));
      return;
    }

    if (wasOpen) {
      exiting = true;
      void m.play(dialogExit(exitDist));
      if (exitTimer !== undefined) clearTimeout(exitTimer);
      exitTimer = setTimeout(() => {
        exitTimer = undefined;
        exiting = false;
        if (!untracked(isOpen)) {
          wasOpen = false;
          mounted.set(false);
          opts?.onExited?.();
        }
      }, duration.fade);
    }
  });

  return { mounted, style: m.style };
}

/** Centered modal dialog using light floating glass (`menuGlass`) and symmetric `spring.control` enter / `150ms` exit. */
export function ModalDialog(props: {
  open: boolean;
  title: string;
  description?: string;
  onOpenChange: (open: boolean) => void;
  autoFocus?: boolean;
  testID?: string;
  width?: number;
  children: JSX.Element;
}) {
  const presence = createDialogPresence(() => props.open);

  return (
    <If when={presence.mounted()}>
      <BaseDialog
        open={props.open}
        autoFocus={props.autoFocus}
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
            padding: 20,
            gap: 16,
            ...menuGlass(colors.popover, corner.dialog, { elevated: true }),
            ...presence.style,
          }}
        >
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 16, lineHeight: 22, letterSpacing: tracking.title, fontWeight: "600", color: colors.text }}>
              {props.title}
            </Text>
            <If when={props.description}>
              <Text style={{ fontSize: 13, lineHeight: 19, letterSpacing: tracking.meta, color: colors.muted }}>
                {props.description}
              </Text>
            </If>
          </View>
          {props.children}
        </View>
      </BaseDialog>
    </If>
  );
}

/** Edge-docked slide-over sheet wrapping `nsh/base`'s `Sheet` with floating glass, symmetric edge path, and focus restoration. */
export function Sheet(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  side?: Placement;
  title?: string;
  description?: string;
  width?: number;
  footer?: JSX.Element;
  autoFocus?: boolean;
  closeOnEscape?: boolean;
  closeOnBackdropPress?: boolean;
  closeOnSwipe?: boolean;
  testID?: string;
  accessibilityLabel?: string;
  children: JSX.Element;
}) {
  const side = () => props.side ?? "right";
  const horizontalEdge = () => side() === "left" || side() === "right";
  const edgeBorders = (): ViewStyle => ({
    borderLeftWidth: side() === "right" ? 1 : 0,
    borderRightWidth: side() === "left" ? 1 : 0,
    borderTopWidth: side() === "bottom" ? 1 : 0,
    borderBottomWidth: side() === "top" ? 1 : 0,
    borderColor: cardEdge(),
  });

  return (
    <BaseSheet
      open={props.open}
      side={side()}
      autoFocus={props.autoFocus}
      closeOnEscape={props.closeOnEscape ?? true}
      closeOnBackdropPress={props.closeOnBackdropPress ?? true}
      closeOnSwipe={props.closeOnSwipe ?? side() === "bottom"}
      accessibilityLabel={props.accessibilityLabel ?? props.title}
      onOpenChange={({ open }) => props.onOpenChange(open)}
      backdropStyle={{ backgroundColor: token("scrim") }}
      popupStyle={{
        width: horizontalEdge() ? (props.width ?? 520) : "100%",
        maxWidth: horizontalEdge() ? "92%" : "100%",
        ...menuGlass(colors.popover, 0, { elevated: true }),
        ...edgeBorders(),
      }}
      footer={props.footer}
      footerStyle={
        props.footer
          ? {
              paddingHorizontal: 16,
              paddingVertical: 12,
              borderTopWidth: 1,
              borderTopColor: cardEdge(),
            }
          : undefined
      }
    >
      <View testID={props.testID} style={{ flex: 1, minHeight: 0 }}>
        <If when={Boolean(props.title || props.description)}>
          <View
            style={{
              paddingHorizontal: 16,
              paddingVertical: 14,
              gap: 3,
              borderBottomWidth: 1,
              borderBottomColor: cardEdge(),
            }}
          >
            <If when={props.title}>
              <Text style={{ fontSize: 15, lineHeight: 21, letterSpacing: tracking.section, fontWeight: "600", color: colors.text }}>
                {props.title!}
              </Text>
            </If>
            <If when={props.description}>
              <Text style={{ fontSize: 13, lineHeight: 19, letterSpacing: tracking.meta, color: colors.muted }}>
                {props.description!}
              </Text>
            </If>
          </View>
        </If>
        <View style={{ flex: 1, minHeight: 0, padding: 16, gap: 12 }}>
          {props.children}
        </View>
      </View>
    </BaseSheet>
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

/** Searchable grouped command list wrapping `nsh/base`'s `Command` with Marklet chrome tokens. */
export function CommandList(props: {
  items: CommandItem[];
  query?: string;
  defaultQuery?: string;
  onQueryChange?: (query: string) => void;
  onSelect?: (id: string) => void;
  onCancel?: () => void;
  autoFocus?: boolean;
  placeholder?: string;
  emptyText?: string;
  maxHeight?: number;
  compact?: boolean;
  testID?: string;
  accessibilityLabel?: string;
  searchAccessibilityLabel?: string;
  renderItem?: (entry: CommandEntry) => JSX.Element;
  style?: ViewStyle;
}) {
  const compact = () => Boolean(props.compact);

  return (
    <Command
      testID={props.testID}
      items={props.items}
      query={props.query}
      defaultQuery={props.defaultQuery}
      autoFocus={props.autoFocus}
      placeholder={props.placeholder ?? L("Search commands…", "搜索命令…")}
      accessibilityLabel={props.accessibilityLabel ?? L("Commands", "命令列表")}
      searchAccessibilityLabel={props.searchAccessibilityLabel ?? L("Filter commands", "筛选命令")}
      onQueryChange={props.onQueryChange ? (e) => props.onQueryChange?.(e.query) : undefined}
      onSelect={props.onSelect ? (e) => props.onSelect?.(e.id) : undefined}
      onCancel={props.onCancel}
      searchPrefix={<Icon name="search" size={compact() ? 14 : 15} tint={colors.faint} />}
      searchBarStyle={{
        flexDirection: "row",
        alignItems: "center",
        gap: compact() ? 8 : 10,
        paddingHorizontal: compact() ? 11 : 14,
        height: compact() ? 38 : 46,
        borderBottomWidth: 0.5,
        borderBottomColor: colors.line,
      }}
      searchStyle={{
        flex: 1,
        color: colors.text,
        placeholderColor: colors.faint,
        fontSize: compact() ? 13 : 14.5,
        backgroundColor: "transparent",
      }}
      listStyle={{ maxHeight: props.maxHeight ?? 340, padding: 6 }}
      itemClass="group rounded-[7px] focus:bg-accent hover:bg-accent/60 disabled:opacity-45"
      groupStyle={{
        paddingHorizontal: 8,
        paddingTop: compact() ? 6 : 10,
        paddingBottom: 4,
        fontSize: 11,
        letterSpacing: tracking.eyebrow,
        fontWeight: "600",
        color: colors.faint,
      }}
      separatorStyle={{ height: 0.5, marginVertical: 4, marginHorizontal: 6, backgroundColor: colors.line }}
      renderItem={
        props.renderItem ??
        ((entry) => (
          <View
            style={{
              height: 34,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              paddingHorizontal: 10,
            }}
          >
            <Text style={{ flex: 1, fontSize: 13.5, color: colors.text, numberOfLines: 1 }}>{entry.label}</Text>
            <If when={entry.shortcutLabel}>
              <Kbd keys={entry.shortcutLabel!} />
            </If>
          </View>
        ))
      }
      empty={
        <View style={{ padding: compact() ? 18 : 24, alignItems: "center" }}>
          <Text style={{ fontSize: compact() ? 13 : 13.5, color: colors.faint }}>
            {props.emptyText ?? L("No matching commands", "没有匹配的命令")}
          </Text>
        </View>
      }
      style={props.style}
    />
  );
}

/** Centered command palette modal for quick workspace jumps & actions. */
export function CommandPalette(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSelect?: (id: string) => void;
  items: CommandItem[];
  placeholder?: string;
  emptyText?: string;
  testID?: string;
  backdropTestID?: string;
  accessibilityLabel?: string;
  searchAccessibilityLabel?: string;
}) {
  let lastQuery = "";
  const query = linkedSignal(() => {
    if (props.open) {
      lastQuery = "";
      return "";
    }
    return lastQuery;
  });
  const resetQuery = () => {
    lastQuery = "";
    query.set("");
  };
  const presence = createDialogPresence(() => props.open, { onExited: resetQuery });

  return (
    <If when={presence.mounted()}>
      <BaseDialog
        open={props.open}
        testID={props.testID ?? "command-palette-dialog"}
        backdropTestID={props.backdropTestID ?? "command-palette-backdrop"}
        animation="fade"
        accessibilityLabel={props.accessibilityLabel ?? L("Command Palette", "命令面板")}
        onOpenChange={({ open }) => {
          if (!open) resetQuery();
          props.onOpenChange(open);
        }}
        backdropStyle={{ backgroundColor: token("scrim") }}
        style={{ flex: 1, alignItems: "center", paddingTop: 88, paddingHorizontal: 16, pointerEvents: "box-none" }}
      >
        <View
          style={{
            width: "100%",
            maxWidth: 560,
            overflow: "hidden",
            ...menuGlass(colors.popover, corner.dialog, { elevated: true }),
            ...presence.style,
          }}
        >
          <CommandList
            items={props.items}
            query={query()}
            autoFocus
            placeholder={props.placeholder ?? L("Search commands, workflows, runs…", "搜索命令、工作流、运行记录…")}
            emptyText={props.emptyText ?? L("No matching commands", "没有匹配的命令")}
            accessibilityLabel={props.accessibilityLabel ?? L("Command Palette", "命令面板")}
            searchAccessibilityLabel={props.searchAccessibilityLabel ?? L("Filter commands", "筛选命令")}
            onQueryChange={(q) => {
              lastQuery = q;
              query.set(q);
            }}
            onSelect={(id) => {
              resetQuery();
              props.onOpenChange(false);
              props.onSelect?.(id);
            }}
            onCancel={() => {
              resetQuery();
              props.onOpenChange(false);
            }}
          />
        </View>
      </BaseDialog>
    </If>
  );
}

/** Anchored dropdown menu matching light floating glass `MenuPanel` surface with symmetric enter/exit. */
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
      popupStyle={menuBox(undefined, side())}
      popupStartingStyle={menuEnter(side())}
      popupEndingStyle={menuEnter(side())}
    >
      <MenuPanel>{props.children}</MenuPanel>
    </BaseMenu>
  );
}

export type { CommandEntry, CommandItem };
