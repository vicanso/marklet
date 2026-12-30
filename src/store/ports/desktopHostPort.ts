import type { MenuItem } from "nsh/desktop";
import type { TrayDescriptor } from "../../lib/trayMenu";
import type { SystemNotificationPlan } from "../../lib/systemNotifications";

export interface DesktopChromeSnapshot {
  windowVisible: boolean;
  dockBadgeCount: number;
  tray?: TrayDescriptor | null;
  dockMenu?: MenuItem[] | null;
  applicationMenu?: MenuItem[] | null;
}

export type DesktopHostEvent =
  | { kind: "notification_press"; id: string }
  | { kind: "reopen" }
  | { kind: "quit_request" }
  | { kind: "quit" }
  | { kind: "url_open"; url: string };

/**
 * Seam isolating NSH Desktop OS APIs (`nsh/desktop`, `Notifications`, `FileDialog`,
 * `GlobalShortcut`, `UrlScheme`) so pure store tests can run with `FakeDesktopHostAdapter`.
 */
export interface DesktopHostPort {
  readonly isDesktop: boolean;
  subscribe(listener: (event: DesktopHostEvent) => void): () => void;
  syncChrome(snapshot: DesktopChromeSnapshot): void;
  notify(plan: SystemNotificationPlan): Promise<void>;
  closeNotification(id: string): void;
  focusWindow(windowId: string): void;
  setWindowAlwaysOnTop(windowId: string, alwaysOnTop: boolean): void;
  openExternalUrl(url: string): void;
  pickWorkspaceDirectory(title?: string): Promise<string | null>;
  setGlobalShortcut(shortcut: string | null, onTrigger: () => void): () => void;
  quitApp(): void;
  restartApp(): void;
}
