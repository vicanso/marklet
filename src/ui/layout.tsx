import { keymap, signal, Text, View, type JSX, type ViewStyle } from "nsh";
import {
  Button as BaseButton,
  ResizablePanel,
  ResizablePanelGroup,
  TitleBar as BaseTitleBar,
  Toolbar as BaseToolbar,
  ToolbarGroup as BaseToolbarGroup,
  ToolbarSeparator as BaseToolbarSeparator,
} from "nsh/base";
import { L } from "../lib/i18n";
import { IconButton } from "./controls";
import { Icon, type IconName } from "./icons";
import { colors, focusRing, hovered } from "./theme";
import { corner, press, size, touch } from "./tokens";

const pageBarTrailingSlot = signal<{ render: () => JSX.Element | null } | null>(null);

/** Registers an app-shell trailing accessory (such as the Workspace Panel toggle) on every `PageBar`. */
export function setPageBarTrailing(render: (() => JSX.Element | null) | null): void {
  pageBarTrailingSlot.set(render ? { render } : null);
}

const handleThumb =
  "h-11 w-[3px] rounded-full bg-muted-foreground opacity-0 scale-y-0 transition duration-150 ease-out group-hover:opacity-40 group-hover:scale-y-[0.45] group-active:opacity-90 group-active:scale-y-100";

/** Native window title bar wrapper (`nsh/base`'s `TitleBar`) handling drag, double-click zoom, and traffic-light insets. */
export function WindowTitleBar(props: {
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}) {
  return (
    <BaseTitleBar
      testID={props.testID}
      style={{
        minHeight: size.bar,
        alignItems: "center",
        gap: 8,
        ...props.style,
      }}
    >
      {props.children}
    </BaseTitleBar>
  );
}

/** Semantic accessible toolbar wrapper (`nsh/base`'s `Toolbar`) with arrow-key navigation. */
export function Toolbar(props: {
  axis?: "horizontal" | "vertical";
  disabled?: boolean;
  accessibilityLabel?: string;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}) {
  const vertical = () => props.axis === "vertical";
  return (
    <BaseToolbar
      axis={props.axis}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      testID={props.testID}
      style={{
        flexDirection: vertical() ? "column" : "row",
        alignItems: "center",
        gap: 4,
        ...props.style,
      }}
    >
      {props.children}
    </BaseToolbar>
  );
}

/** Related action group inside a `Toolbar` (`nsh/base`'s `ToolbarGroup`). */
export function ToolbarGroup(props: {
  disabled?: boolean;
  accessibilityLabel?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}) {
  return (
    <BaseToolbarGroup
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      style={{ flexDirection: "row", alignItems: "center", gap: 4, ...props.style }}
    >
      {props.children}
    </BaseToolbarGroup>
  );
}

/** Hairline divider between item runs inside a `Toolbar` (`nsh/base`'s `ToolbarSeparator`). */
export function ToolbarSeparator(props: { axis?: "horizontal" | "vertical"; style?: ViewStyle }) {
  const vertical = () => props.axis === "vertical";
  return (
    <BaseToolbarSeparator
      style={{
        width: vertical() ? 16 : 1,
        height: vertical() ? 1 : 16,
        marginHorizontal: vertical() ? 0 : 4,
        marginVertical: vertical() ? 4 : 0,
        backgroundColor: colors.line,
        ...props.style,
      }}
    />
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
    <WindowTitleBar
      testID={props.testID}
      style={{
        height: size.bar,
        paddingLeft: 24,
        paddingRight: 16,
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
        <BaseButton
          accessibilityLabel={L(`Back to ${props.back!.label}`, `返回${props.back!.label}`)}
          onPress={() => props.back!.onPress()}
          hoverStyle={hovered()}
          activeStyle={{ transform: [{ scale: press.control }] }}
          focusVisibleStyle={focusRing()}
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
        </BaseButton>
      </If>
      <View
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
      {() => {
        const slot = pageBarTrailingSlot();
        if (!slot) return null;
        const content = slot.render();
        if (!content) return null;
        return (
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {content}
          </View>
        );
      }}
    </WindowTitleBar>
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
  visible?: boolean;
  onResize?: (event: { size: number }) => void;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <ResizablePanel
      size={props.size}
      minSize={props.minSize}
      maxSize={props.maxSize}
      fixed={props.fixed}
      visible={props.visible}
      onResize={props.onResize}
      style={props.style}
    >
      {props.children}
    </ResizablePanel>
  );
}
