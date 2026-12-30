import { type ImageAsset, Notifications, openUrl, UrlScheme } from "nsh";
import {
  Application,
  FileDialog,
  GlobalShortcut,
  isAvailable as desktopAvailable,
  Menu,
  Tray,
  Window,
} from "nsh/desktop";
import { L } from "../../lib/i18n";
import type { SystemNotificationPlan } from "../../lib/systemNotifications";
import { pushToast } from "../../ui";
import type { DesktopChromeSnapshot, DesktopHostEvent, DesktopHostPort } from "../ports/desktopHostPort";

export interface NshDesktopHostOptions {
  trayIcon?: ImageAsset | string;
}

/** Production `DesktopHostPort` backed by `nsh/desktop`, `Notifications`, `UrlScheme`, and `FileDialog`. */
export function createNshDesktopHostAdapter(opts?: NshDesktopHostOptions): DesktopHostPort {
  let notificationPermissionAsked = false;
  let shortcutErrorToken = 0;

  return {
    get isDesktop(): boolean {
      return desktopAvailable;
    },

    subscribe(listener: (event: DesktopHostEvent) => void): () => void {
      const cleanups: Array<() => void> = [];

      const offUrl = UrlScheme.on("open", ({ url }) => {
        listener({ kind: "url_open", url });
      });
      cleanups.push(offUrl);

      if (desktopAvailable) {
        try {
          cleanups.push(
            Notifications.on("press", ({ id }) => {
              listener({ kind: "notification_press", id });
            }),
          );
        } catch {
          // Ignore when Notifications are unavailable
        }
        Application.setQuitMode("explicit");
        cleanups.push(Application.on("reopen", () => listener({ kind: "reopen" })));
        cleanups.push(Application.on("quitRequest", () => listener({ kind: "quit_request" })));
        cleanups.push(Application.on("quit", () => listener({ kind: "quit" })));
      }

      return () => {
        for (const fn of cleanups) {
          try {
            fn();
          } catch {
            // Ignore teardown errors
          }
        }
      };
    },

    syncChrome(snapshot: DesktopChromeSnapshot): void {
      if (!desktopAvailable) return;
      try {
        Notifications.setBadge(snapshot.dockBadgeCount > 0 ? snapshot.dockBadgeCount : 0);
      } catch {
        // Ignore if unavailable
      }

      if (snapshot.tray) {
        try {
          Tray.set({
            icon: opts?.trayIcon,
            tooltip: snapshot.tray.tooltip,
            title: snapshot.tray.title,
            menu: snapshot.tray.menu,
          });
        } catch {
          // Ignore when Tray is unavailable
        }
      }

      if (snapshot.dockMenu !== undefined) {
        try {
          Menu.setDockMenu(snapshot.dockMenu);
        } catch {
          // Ignore on platforms/hosts without Dock menus
        }
      }

      if (snapshot.applicationMenu) {
        try {
          Menu.setApplicationMenu(snapshot.applicationMenu);
        } catch {
          // Ignore when Menu is unavailable
        }
      }
    },

    async notify(plan: SystemNotificationPlan): Promise<void> {
      if (!desktopAvailable) return;
      try {
        if (plan.requestAttention) {
          const win = Window.get("main");
          if (win && !win.state()?.focused) {
            win.requestAttention({ critical: false });
          }
        }
        if (!notificationPermissionAsked) {
          notificationPermissionAsked = true;
          await Notifications.requestPermission();
        }
        await Notifications.show({
          id: plan.id,
          title: plan.title,
          body: plan.body,
          silent: plan.silent,
        });
      } catch {
        // Notifications return "unavailable" inside unbundled `nsh run` hosts
      }
    },

    closeNotification(id: string): void {
      if (!desktopAvailable || !id) return;
      try {
        void Notifications.close(id).catch(() => {});
      } catch {
        // Ignore if unavailable
      }
    },

    focusWindow(windowId: string): void {
      if (!desktopAvailable) return;
      Window.get(windowId)?.focus();
      queueMicrotask(() => {
        Window.get(windowId)?.focus();
      });
    },

    setWindowAlwaysOnTop(windowId: string, alwaysOnTop: boolean): void {
      if (!desktopAvailable) return;
      Window.get(windowId)?.set({ level: alwaysOnTop ? "floating" : "normal" });
    },

    openExternalUrl(url: string): void {
      void openUrl(url).catch(() => {});
    },

    async pickWorkspaceDirectory(title?: string): Promise<string | null> {
      if (!desktopAvailable) return null;
      return await FileDialog.openFolder({
        title: title ?? L("Select Marklet Workspace Directory", "选择 Marklet 工作区目录"),
      });
    },

    setGlobalShortcut(shortcut: string | null, onTrigger: () => void): () => void {
      if (!desktopAvailable) return () => {};
      const next = shortcut?.trim() || "";
      if (!next) return () => {};

      let disposed = false;
      let registered = true;
      const token = ++shortcutErrorToken;

      void GlobalShortcut.register(next, onTrigger)
        .then((ok) => {
          if (!ok && !disposed && token === shortcutErrorToken) {
            registered = false;
            pushToast({
              title: L(
                `Global shortcut "${next}" could not be registered`,
                `全局快捷键「${next}」注册失败，可能已被其他应用占用`,
              ),
              tone: "warning",
              timeoutMs: 3500,
            });
          }
        })
        .catch(() => {
          registered = false;
        });

      return () => {
        disposed = true;
        if (registered) {
          registered = false;
          try {
            GlobalShortcut.unregister(next);
          } catch {
            // Ignore unregister errors
          }
        }
      };
    },

    quitApp(): void {
      if (!desktopAvailable) return;
      try {
        Menu.setDockMenu(null);
      } catch {
        // Ignore
      }
      Application.quit();
    },

    restartApp(): void {
      if (!desktopAvailable) return;
      try {
        Menu.setDockMenu(null);
      } catch {
        // Ignore
      }
      Application.restart();
    },
  };
}
