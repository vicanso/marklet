import type { SystemNotificationPlan } from "../../lib/systemNotifications";
import type { DesktopChromeSnapshot, DesktopHostEvent, DesktopHostPort } from "../ports/desktopHostPort";

/** In-memory `DesktopHostPort` double asserting Dock badge, Tray, Notifications, and window ops. */
export class FakeDesktopHostAdapter implements DesktopHostPort {
  readonly isDesktop: boolean;
  chromeSnapshots: DesktopChromeSnapshot[] = [];
  notifications: SystemNotificationPlan[] = [];
  closedNotifications: string[] = [];
  focusedWindows: string[] = [];
  alwaysOnTopUpdates: Array<{ windowId: string; alwaysOnTop: boolean }> = [];
  openedUrls: string[] = [];
  pickedDirectoryResult: string | null = null;
  registeredShortcuts: string[] = [];
  quitCount = 0;
  restartCount = 0;

  private listeners = new Set<(event: DesktopHostEvent) => void>();
  private shortcutHandlers = new Map<string, () => void>();

  constructor(opts?: { isDesktop?: boolean }) {
    this.isDesktop = opts?.isDesktop ?? true;
  }

  get lastChrome(): DesktopChromeSnapshot | null {
    return this.chromeSnapshots.length > 0
      ? this.chromeSnapshots[this.chromeSnapshots.length - 1]
      : null;
  }

  subscribe(listener: (event: DesktopHostEvent) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  emit(event: DesktopHostEvent): void {
    for (const listener of Array.from(this.listeners)) {
      listener(event);
    }
  }

  triggerGlobalShortcut(shortcut: string): void {
    this.shortcutHandlers.get(shortcut)?.();
  }

  syncChrome(snapshot: DesktopChromeSnapshot): void {
    this.chromeSnapshots.push(snapshot);
  }

  async notify(plan: SystemNotificationPlan): Promise<void> {
    this.notifications.push(plan);
  }

  closeNotification(id: string): void {
    this.closedNotifications.push(id);
  }

  focusWindow(windowId: string): void {
    this.focusedWindows.push(windowId);
  }

  setWindowAlwaysOnTop(windowId: string, alwaysOnTop: boolean): void {
    this.alwaysOnTopUpdates.push({ windowId, alwaysOnTop });
  }

  openExternalUrl(url: string): void {
    this.openedUrls.push(url);
  }

  async pickWorkspaceDirectory(): Promise<string | null> {
    return this.pickedDirectoryResult;
  }

  setGlobalShortcut(shortcut: string | null, onTrigger: () => void): () => void {
    const clean = shortcut?.trim() || "";
    if (!clean) return () => {};
    this.registeredShortcuts.push(clean);
    this.shortcutHandlers.set(clean, onTrigger);
    return () => {
      if (this.shortcutHandlers.get(clean) === onTrigger) {
        this.shortcutHandlers.delete(clean);
      }
    };
  }

  quitApp(): void {
    this.quitCount += 1;
  }

  restartApp(): void {
    this.restartCount += 1;
  }
}
