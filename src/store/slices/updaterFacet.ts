import { type Accessor, batch, computed, signal, untracked } from "nsh";
import { APP_VERSION, GITHUB_REPO_URL } from "../../lib/appVersion";
import { currentLang, L } from "../../lib/i18n";
import {
  getUpdatePrefs,
  isUpdateCheckDue,
  updateUpdatePrefs,
} from "../../lib/preferences";
import { pushToast } from "../../ui";
import type { DesktopHostPort } from "../ports/desktopHostPort";
import type { ShellInfo, UpdaterPort } from "../ports/updaterPort";

export type UpdaterPhase = "idle" | "checking" | "downloading" | "installing" | "ready";

export interface UpdateCandidate {
  version: string;
  notes: string;
  url: string;
  releasePageUrl: string;
  canInstall: boolean;
  shell: boolean;
}

export interface UpdateDownloadProgress {
  received: number;
  total: number | null;
}

export interface UpdaterFacetDeps {
  updater: UpdaterPort;
  host: DesktopHostPort;
  now: () => number;
  prepareForRestart: () => Promise<void>;
  isDisposed: () => boolean;
}

const MAX_NOTES_CHARS = 20_000;
const DEFAULT_STARTUP_DELAY_MS = 5_000;
const UNKNOWN_TOTAL_STEP_BYTES = 65_536;

/** Strips a leading `v`/`V` prefix from a version or tag string. */
export function normalizeVersion(raw: string): string {
  return raw.trim().replace(/^v/i, "");
}

/**
 * Removes a redundant leading `## ...` heading line (such as git-cliff's
 * release header) that repeats the dialog/popover title, and caps long notes.
 */
export function stripLeadingReleaseHeading(rawNotes: string): string {
  const trimmedStart = rawNotes.trimStart();
  if (!trimmedStart) return "";
  const nlIdx = trimmedStart.indexOf("\n");
  let cleaned = trimmedStart;
  if (nlIdx >= 0) {
    const firstLine = trimmedStart.slice(0, nlIdx);
    if (firstLine.startsWith("## ")) {
      cleaned = trimmedStart.slice(nlIdx + 1).trimStart();
    }
  } else if (trimmedStart.startsWith("## ")) {
    cleaned = "";
  }
  cleaned = cleaned.trim();
  if (cleaned.length > MAX_NOTES_CHARS) {
    return `${cleaned.slice(0, MAX_NOTES_CHARS)}…`;
  }
  return cleaned;
}

function buildReleasePageUrl(version: string, fallbackUrl?: string | null): string {
  const clean = normalizeVersion(version);
  if (clean) {
    return `${GITHUB_REPO_URL}/releases/tag/v${clean}`;
  }
  return fallbackUrl?.trim() || `${GITHUB_REPO_URL}/releases/latest`;
}

function isAbortError(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  const e = err as { name?: unknown; code?: unknown };
  return e.name === "AbortError" || e.code === "ABORT_ERR";
}

/**
 * Reactive self-update state machine built on `nsh/updater` (`UpdaterPort`):
 * startup delayed background check, manual checks, session dismiss vs persistent
 * skipped version, streaming download with AbortController, `installOnQuit` atomic
 * staging, and graceful daemon-flushed `Application.restart()`.
 */
export function createUpdaterFacet(deps: UpdaterFacetDeps) {
  const phase = signal<UpdaterPhase>("idle");
  const isManualCheck = signal(false);
  const available = signal<UpdateCandidate | null>(null);
  const dismissedForSession = signal(false);
  const popoverOpen = signal(false);
  const progress = signal<UpdateDownloadProgress | null>(null);
  const error = signal<string | null>(null);
  const statusNote = signal<string | null>(null);

  const shell = computed<ShellInfo>(() => deps.updater.shellInfo());
  const currentVersion = computed<string>(() => {
    const v = normalizeVersion(deps.updater.shellInfo().version ?? "");
    return v || APP_VERSION;
  });
  const downloadPercent = computed<number | null>(() => {
    const p = progress();
    if (!p || typeof p.total !== "number" || p.total <= 0) return null;
    return Math.max(0, Math.min(100, Math.floor((p.received * 100) / p.total)));
  });
  const isChipVisible = computed<boolean>(() => {
    if (phase() !== "idle") return true;
    return available() !== null && !dismissedForSession();
  });

  let startupTimer: ReturnType<typeof setTimeout> | null = null;
  let activeAbortController: AbortController | null = null;

  const clearStartupTimer = () => {
    if (startupTimer !== null) {
      clearTimeout(startupTimer);
      startupTimer = null;
    }
  };

  const scheduleStartupCheck = (delayMs: number = DEFAULT_STARTUP_DELAY_MS) => {
    clearStartupTimer();
    if (deps.isDisposed() || !deps.host.isDesktop) return;
    // Unbundled `nsh dev` / `nsh test` runs have `shellInfo().version == null`;
    // skip automatic checks there so dev & test runs make no background network or prefs writes.
    if (deps.updater.shellInfo().version == null) return;
    const prefs = getUpdatePrefs();
    const nowSec = Math.floor(deps.now() / 1000);
    if (!prefs.autoCheck || !isUpdateCheckDue(prefs.lastCheckAt, nowSec)) {
      return;
    }
    startupTimer = setTimeout(() => {
      startupTimer = null;
      if (!deps.isDisposed()) {
        void check({ manual: false });
      }
    }, Math.max(0, delayMs));
  };

  const check = async (opts?: { manual?: boolean }): Promise<UpdateCandidate | null> => {
    const manual = Boolean(opts?.manual);
    clearStartupTimer();
    if (deps.isDisposed()) return null;

    const curPhase = untracked(phase);
    if (curPhase === "ready") {
      if (manual) {
        popoverOpen.set(false);
        pushToast({
          title: L("Update ready to restart", "更新已就绪，请重启应用"),
          tone: "info",
        });
      }
      return untracked(available);
    }
    if (curPhase !== "idle") {
      return untracked(available);
    }

    batch(() => {
      phase.set("checking");
      isManualCheck.set(manual);
      error.set(null);
      statusNote.set(null);
    });

    const packaged = deps.updater.shellInfo().version != null;
    if (packaged) {
      updateUpdatePrefs({ lastCheckAt: Math.floor(deps.now() / 1000) });
    }

    try {
      const locale = currentLang() === "zh" ? "zh-CN" : "en";
      const found = await deps.updater.checkForUpdate({ locale });
      if (deps.isDisposed()) return null;

      if (!found) {
        batch(() => {
          phase.set("idle");
          available.set(null);
          dismissedForSession.set(false);
          popoverOpen.set(false);
        });
        if (manual) {
          if (!packaged) {
            const note = L(
              "Automatic updates are only available in packaged releases.",
              "仅打包后的正式版本支持自动更新检查。",
            );
            statusNote.set(note);
            pushToast({ title: note, tone: "info" });
          } else {
            const ver = untracked(currentVersion);
            const note = L(
              `Marklet v${ver} is up to date.`,
              `Marklet v${ver} 已是最新版本。`,
            );
            statusNote.set(note);
            pushToast({ title: note, tone: "success" });
          }
        }
        return null;
      }

      const version = normalizeVersion(found.version);
      const candidate: UpdateCandidate = {
        version,
        notes: stripLeadingReleaseHeading(found.notes ?? ""),
        url: found.url,
        releasePageUrl: buildReleasePageUrl(version, found.url),
        canInstall: Boolean(found.canInstall),
        shell: Boolean(found.shell),
      };

      const skipped = getUpdatePrefs().skippedVersion;
      if (!manual && skipped && skipped === version) {
        batch(() => {
          phase.set("idle");
          available.set(null);
        });
        return null;
      }

      batch(() => {
        phase.set("idle");
        available.set(candidate);
        dismissedForSession.set(false);
        statusNote.set(
          L(`Marklet v${version} is available.`, `发现新版本 Marklet v${version}。`),
        );
        if (manual) {
          popoverOpen.set(true);
        }
      });

      if (!manual) {
        pushToast({
          title: L(`Marklet v${version} is available`, `发现新版本 Marklet v${version}`),
          description: L(
            "Click the version badge in the top bar to view release notes or update.",
            "点击顶栏版本号可查看更新说明或立即更新。",
          ),
          tone: "info",
        });
      }

      return candidate;
    } catch (err) {
      if (deps.isDisposed()) return null;
      const msg = err instanceof Error ? err.message : String(err);
      phase.set("idle");
      if (manual) {
        statusNote.set(L(`Update check failed: ${msg}`, `检查更新失败：${msg}`));
        pushToast({
          title: L("Failed to check for updates", "检查更新失败"),
          description: msg,
          tone: "danger",
        });
      }
      return null;
    }
  };

  const checkManual = () => check({ manual: true });

  const dismiss = () => {
    if (untracked(phase) !== "idle") return;
    batch(() => {
      popoverOpen.set(false);
      dismissedForSession.set(true);
      error.set(null);
    });
  };

  const skipVersion = () => {
    const cur = untracked(available);
    if (!cur || untracked(phase) !== "idle") return;
    updateUpdatePrefs({ skippedVersion: cur.version });
    batch(() => {
      popoverOpen.set(false);
      available.set(null);
      dismissedForSession.set(false);
      error.set(null);
      statusNote.set(null);
    });
  };

  const restartToApplyUpdate = async () => {
    if (deps.isDisposed() || untracked(phase) !== "ready") return;
    await deps.prepareForRestart();
    if (!deps.isDisposed()) {
      deps.host.restartApp();
    }
  };

  const downloadAndInstall = async (): Promise<void> => {
    if (deps.isDisposed() || untracked(phase) !== "idle") return;
    const cur = untracked(available);
    if (!cur) return;

    popoverOpen.set(false);
    if (!cur.canInstall) {
      deps.host.openExternalUrl(cur.url || cur.releasePageUrl);
      return;
    }

    const controller = new AbortController();
    activeAbortController = controller;
    let lastReportedPct = -1;
    let lastReportedBytes = -1;

    batch(() => {
      phase.set("downloading");
      error.set(null);
      statusNote.set(null);
      dismissedForSession.set(false);
      progress.set({ received: 0, total: null });
    });

    try {
      await deps.updater.downloadUpdate(
        (p) => {
          if (deps.isDisposed() || controller.signal.aborted) return;
          const total = typeof p.total === "number" && p.total > 0 ? p.total : null;
          if (total !== null) {
            const pct = Math.max(0, Math.min(100, Math.floor((p.received * 100) / total)));
            if (pct !== lastReportedPct || p.received >= total) {
              lastReportedPct = pct;
              progress.set({ received: p.received, total });
            }
          } else if (
            lastReportedBytes < 0 ||
            p.received - lastReportedBytes >= UNKNOWN_TOTAL_STEP_BYTES
          ) {
            lastReportedBytes = p.received;
            progress.set({ received: p.received, total: null });
          }
        },
        { signal: controller.signal },
      );

      if (deps.isDisposed() || controller.signal.aborted) return;

      batch(() => {
        phase.set("installing");
        progress.set(null);
      });

      await deps.updater.installOnQuit();
      if (deps.isDisposed()) return;

      phase.set("ready");
      await restartToApplyUpdate();
    } catch (err) {
      if (deps.isDisposed()) return;
      if (controller.signal.aborted || isAbortError(err)) {
        batch(() => {
          phase.set("idle");
          progress.set(null);
          error.set(null);
        });
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      batch(() => {
        phase.set("idle");
        progress.set(null);
        error.set(msg);
        dismissedForSession.set(false);
      });
      pushToast({
        title: L("Failed to install update", "更新安装失败"),
        description: msg,
        tone: "danger",
      });
    } finally {
      if (activeAbortController === controller) {
        activeAbortController = null;
      }
    }
  };

  const cancelDownload = () => {
    activeAbortController?.abort();
  };

  const dispose = () => {
    clearStartupTimer();
    activeAbortController?.abort();
    activeAbortController = null;
  };

  return {
    phase: phase as Accessor<UpdaterPhase>,
    isManualCheck: isManualCheck as Accessor<boolean>,
    available: available as Accessor<UpdateCandidate | null>,
    dismissedForSession: dismissedForSession as Accessor<boolean>,
    popoverOpen: popoverOpen as Accessor<boolean>,
    setPopoverOpen: (open: boolean) => popoverOpen.set(open),
    progress: progress as Accessor<UpdateDownloadProgress | null>,
    downloadPercent,
    error: error as Accessor<string | null>,
    statusNote: statusNote as Accessor<string | null>,
    shell,
    currentVersion,
    isChipVisible,

    scheduleStartupCheck,
    check,
    checkManual,
    dismiss,
    skipVersion,
    downloadAndInstall,
    cancelDownload,
    restartToApplyUpdate,
    dispose,
  };
}

export type UpdaterFacet = ReturnType<typeof createUpdaterFacet>;
