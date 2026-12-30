import { expect, open, test } from "nsh/test";
import { setLangPref, getLangPref } from "../lib/i18n";
import {
  flushPreferencesSave,
  getUpdatePrefs,
  hydratePreferencesFromFile,
  isUpdateCheckDue,
  resetPreferences,
  setPreferencesFileSaver,
  UPDATE_CHECK_INTERVAL_SECS,
  updateUpdatePrefs,
} from "../lib/preferences";
import {
  normalizeVersion,
  stripLeadingReleaseHeading,
} from "../store/slices/updaterFacet";
import { FakeDesktopHostAdapter } from "../store/testing/fakeDesktopHostAdapter";
import { FakeUpdaterAdapter } from "../store/testing/fakeUpdaterAdapter";
import { InMemoryDaemonAdapter } from "../store/testing/inMemoryDaemonAdapter";
import { createWorkbenchStore } from "../store/workbenchStore";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

test("updater pure helpers normalize versions, strip redundant headings, and compute check intervals", () => {
  expect(normalizeVersion("v0.3.0")).toBe("0.3.0");
  expect(normalizeVersion("  V1.2.3-rc.1  ")).toBe("1.2.3-rc.1");

  expect(
    stripLeadingReleaseHeading("## [0.3.0](https://github.com/vicanso/marklet) - 2026-12-30\n\n### Features\n- Auto update"),
  ).toBe("### Features\n- Auto update");
  expect(stripLeadingReleaseHeading("- Bullet only\n- Second line")).toBe("- Bullet only\n- Second line");
  expect(stripLeadingReleaseHeading("## [0.3.0]")).toBe("");
  expect(stripLeadingReleaseHeading("### Features\n- Kept")).toBe("### Features\n- Kept");

  expect(isUpdateCheckDue(0, 1_000_000)).toBe(true);
  expect(isUpdateCheckDue(1_000_000, 1_000_000 + UPDATE_CHECK_INTERVAL_SECS - 1)).toBe(false);
  expect(isUpdateCheckDue(1_000_000, 1_000_000 + UPDATE_CHECK_INTERVAL_SECS)).toBe(true);
  expect(isUpdateCheckDue(1_000_000, 999_000)).toBe(true);
});

test("update preferences hydrate, persist, sanitize, and reset cleanly", async () => {
  const savedPayloads: unknown[] = [];
  const disposeSaver = setPreferencesFileSaver(async (payload) => {
    savedPayloads.push(payload);
  });

  try {
    const hydrated = hydratePreferencesFromFile(
      {
        updates: {
          auto_check: false,
          last_check_at: 1_700_000_000,
          skipped_version: " v0.3.0 ",
        },
      },
      true,
    );
    expect(hydrated.updates).toEqual({
      auto_check: false,
      last_check_at: 1_700_000_000,
      skipped_version: "0.3.0",
    });
    expect(getUpdatePrefs()).toEqual({
      autoCheck: false,
      lastCheckAt: 1_700_000_000,
      skippedVersion: "0.3.0",
    });

    updateUpdatePrefs({ autoCheck: true, skippedVersion: "v0.4.0" });
    await flushPreferencesSave();
    expect(getUpdatePrefs().autoCheck).toBe(true);
    expect(getUpdatePrefs().skippedVersion).toBe("0.4.0");
    expect(savedPayloads.length).toBeGreaterThan(0);

    resetPreferences();
    await flushPreferencesSave();
    expect(getUpdatePrefs()).toEqual({
      autoCheck: true,
      lastCheckAt: 0,
      skippedVersion: "",
    });
  } finally {
    disposeSaver();
  }
});

test("WorkbenchStore.updater handles startup checks, skip vs dismiss, download cancellation, error recovery, and installOnQuit restart", async () => {
  const prevLang = getLangPref();
  setLangPref("en");

  let fakeNowMs = 1_800_000_000_000;
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "updater_store_1:";
  daemon.preferencesExists = true;
  daemon.preferences = {
    language: "en",
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    updates: {
      auto_check: true,
      last_check_at: 0,
      skipped_version: "0.3.0",
    },
  };

  const host = new FakeDesktopHostAdapter();
  const updater = new FakeUpdaterAdapter({ version: "0.2.0", build: 1, nshVersion: "0.11.1", packages: false });
  updater.nextUpdate = {
    version: "0.3.0",
    notes: "## [0.3.0]\n\n- Added auto-updater",
    url: "https://github.com/vicanso/marklet/releases/download/v0.3.0/marklet-macos-universal.tar.gz",
    canInstall: true,
    shell: false,
  };

  const store = createWorkbenchStore({
    daemon,
    host,
    updater,
    now: () => fakeNowMs,
  });

  try {
    await store.boot();

    // 1. Auto-check skips previously skipped exact version `0.3.0` silently
    await store.updater.check({ manual: false });
    expect(updater.checkCalls.length).toBe(1);
    expect(store.updater.available()).toBeNull();
    expect(store.updater.isChipVisible()).toBe(false);
    expect(getUpdatePrefs().lastCheckAt).toBe(1_800_000_000);

    // 2. Manual check overrides skipped version and opens the popover
    await store.updater.checkManual();
    expect(store.updater.available()?.version).toBe("0.3.0");
    expect(store.updater.available()?.notes).toBe("- Added auto-updater");
    expect(store.updater.popoverOpen()).toBe(true);
    expect(store.updater.isChipVisible()).toBe(true);

    // 3. Session dismiss hides chip without overwriting skippedVersion
    store.updater.dismiss();
    expect(store.updater.isChipVisible()).toBe(false);
    expect(getUpdatePrefs().skippedVersion).toBe("0.3.0");

    // 4. Subsequent patch version 0.3.1 is NOT suppressed by skippedVersion === "0.3.0"
    updater.nextUpdate = {
      version: "0.3.1",
      notes: "- Hotfix",
      url: "https://github.com/vicanso/marklet/releases/download/v0.3.1/marklet-macos-universal.tar.gz",
      canInstall: true,
      shell: false,
    };
    await store.updater.check({ manual: false });
    expect(store.updater.available()?.version).toBe("0.3.1");
    expect(store.updater.isChipVisible()).toBe(true);

    // 5. Permanent skip records 0.3.1
    store.updater.skipVersion();
    expect(getUpdatePrefs().skippedVersion).toBe("0.3.1");
    expect(store.updater.available()).toBeNull();

    // 6. Manual check with up-to-date result sets status note
    updater.nextUpdate = null;
    await store.updater.checkManual();
    expect(store.updater.statusNote()).toBe("Marklet v0.2.0 is up to date.");

    // 7. Manual check with error surfaces diagnostic without crashing
    updater.checkHandler = async () => {
      throw new Error("network timeout");
    };
    await store.updater.checkManual();
    expect(store.updater.statusNote()).toContain("network timeout");
    updater.checkHandler = null;

    // 8. Non-installable update opens external URL via host port
    updater.nextUpdate = {
      version: "0.4.0",
      notes: "- Manual release",
      url: "https://github.com/vicanso/marklet/releases/tag/v0.4.0",
      canInstall: false,
      shell: false,
    };
    await store.updater.checkManual();
    await store.updater.downloadAndInstall();
    expect(host.openedUrls).toContain("https://github.com/vicanso/marklet/releases/tag/v0.4.0");
    expect(updater.downloadCalls).toBe(0);

    // 9. Installable update: cancellation resets cleanly
    updater.nextUpdate = {
      version: "0.5.0",
      notes: "- Streamed release",
      url: "https://github.com/vicanso/marklet/releases/download/v0.5.0/marklet-macos-universal.tar.gz",
      canInstall: true,
      shell: false,
    };
    await store.updater.checkManual();
    let cancelSignalSeen = false;
    updater.downloadHandler = (onProgress, dlOpts) =>
      new Promise((_resolve, reject) => {
        onProgress?.({ received: 420, total: 1000 });
        dlOpts?.signal?.addEventListener("abort", () => {
          cancelSignalSeen = true;
          reject(Object.assign(new Error("Aborted"), { name: "AbortError", code: "ABORT_ERR" }));
        });
      });
    const pendingCancel = store.updater.downloadAndInstall();
    expect(store.updater.phase()).toBe("downloading");
    expect(store.updater.downloadPercent()).toBe(42);
    store.updater.cancelDownload();
    await pendingCancel;
    expect(cancelSignalSeen).toBe(true);
    expect(store.updater.phase()).toBe("idle");
    expect(store.updater.error()).toBeNull();

    // 10. Failure during installOnQuit keeps daemon alive and stores retryable error
    updater.downloadHandler = async (onProgress) => {
      onProgress?.({ received: 1000, total: 1000 });
    };
    updater.installOnQuitHandler = async () => {
      throw new Error("codesign verification failed");
    };
    await store.updater.downloadAndInstall();
    expect(store.updater.phase()).toBe("idle");
    expect(store.updater.error()).toBe("codesign verification failed");
    expect(host.restartCount).toBe(0);

    // 11. Retrying after failure calls installOnQuit -> flushes prefs -> shuts down daemon -> restarts app
    updater.installOnQuitHandler = null;
    let daemonShutdownCalled = false;
    const origShutdown = daemon.shutdown.bind(daemon);
    daemon.shutdown = async () => {
      daemonShutdownCalled = true;
      await origShutdown();
    };
    await store.updater.downloadAndInstall();
    expect(updater.installOnQuitCalls).toBe(2);
    expect(store.updater.phase()).toBe("ready");
    expect(daemonShutdownCalled).toBe(true);
    expect(host.restartCount).toBe(1);
  } finally {
    store.dispose();
    setLangPref(prevLang);
  }
});

test("WorkbenchStore.updater skips startup background checks when unbundled, disabled, or within 48h interval", async () => {
  const daemon1 = InMemoryDaemonAdapter.withStarterDefaults();
  daemon1.namespace = "updater_dev_skip:";
  const host1 = new FakeDesktopHostAdapter();
  const unbundled = new FakeUpdaterAdapter({ version: null, build: null, nshVersion: "0.11.1", packages: false });
  const store1 = createWorkbenchStore({ daemon: daemon1, host: host1, updater: unbundled });
  try {
    await store1.boot();
    store1.updater.scheduleStartupCheck(5);
    await wait(30);
    expect(unbundled.checkCalls.length).toBe(0);
  } finally {
    store1.dispose();
  }

  const nowMs = 1_800_000_000_000;
  const daemon2 = InMemoryDaemonAdapter.withStarterDefaults();
  daemon2.namespace = "updater_due_check:";
  daemon2.preferencesExists = true;
  daemon2.preferences = {
    active_workspace_id: "starter",
    updates: {
      auto_check: true,
      last_check_at: Math.floor(nowMs / 1000) - 60, // Checked 60s ago (< 48h)
      skipped_version: "",
    },
  };
  const updater2 = new FakeUpdaterAdapter({ version: "0.2.0", build: 1 });
  const store2 = createWorkbenchStore({
    daemon: daemon2,
    host: new FakeDesktopHostAdapter(),
    updater: updater2,
    now: () => nowMs,
  });
  try {
    await store2.boot();
    store2.updater.scheduleStartupCheck(5);
    await wait(30);
    expect(updater2.checkCalls.length).toBe(0);
  } finally {
    store2.dispose();
  }
});

test("Headless UI renders Software Updates settings, About dialog, TitlebarUpdateChip popover, download progress, and retry flow in light and dark modes", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_updater_flow:";
  daemon.preferencesExists = true;
  daemon.preferences = {
    language: "en",
    theme: "light",
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
    updates: {
      auto_check: true,
      last_check_at: Math.floor(Date.now() / 1000), // avoid startup check firing during test
      skipped_version: "",
    },
  };

  let downloadAttempt = 0;
  let releaseDownload!: () => void;
  let restartCalls = 0;
  let nextCheckResult: {
    version: string;
    notes?: string;
    url: string;
    canInstall: boolean;
    shell: boolean;
  } | null = {
    version: "0.3.0",
    notes: "## [0.3.0] - 2026-12-30\n\n- Built-in updater chip and About dialog",
    url: "https://github.com/vicanso/marklet/releases/download/v0.3.0/marklet-macos-universal.tar.gz",
    canInstall: true,
    shell: false,
  };

  const app = await open("../../App.tsx", {
    platform: "macos",
    width: 1320,
    height: 860,
    colorScheme: "light",
    modules: {
      "marklet-native": daemon.toNativeModuleStub(),
      "nsh/desktop": {
        "Application.restart": () => {
          restartCalls += 1;
        },
      },
      "nsh/updater": {
        shellInfo: {
          version: "0.2.0",
          build: 42,
          nshVersion: "0.11.1",
          packages: false,
        },
        checkForUpdate: async () => nextCheckResult,
        downloadUpdate: async (onProgress?: ((p: { received: number; total?: number | null }) => void) | null) => {
          downloadAttempt += 1;
          onProgress?.({ received: 420, total: 1000 });
          if (downloadAttempt === 1) {
            await new Promise<void>((resolve) => {
              releaseDownload = resolve;
            });
            throw new Error("checksum mismatch");
          }
          onProgress?.({ received: 1000, total: 1000 });
        },
        installOnQuit: async () => {},
        installAndRestart: async () => {},
      },
    },
  });

  try {
    await app.waitFor("id:nav-settings", { timeout: 10_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-updates-group", { timeout: 10_000 });
    await app.waitFor("Current version: v0.2.0", { timeout: 5_000 });

    // Open About dialog from Settings and verify metadata
    await app.press("id:settings-open-about-btn");
    await app.waitFor("id:about-marklet-dialog", { timeout: 5_000 });
    await app.waitFor("v0.2.0 (build 42)", { timeout: 5_000 });
    await app.waitFor("v0.11.1", { timeout: 5_000 });
    await app.press("id:about-close-btn");
    await app.waitFor("id:about-marklet-dialog", { state: "gone", timeout: 5_000 });

    // Toggle auto-check switch and verify persistence call
    await app.press("id:pref-auto-update-switch");
    await app.waitUntil(
      () =>
        daemon.calls.some(
          (c) =>
            c.route === "system.preferencesSave" &&
            (c.req as { updates?: { auto_check?: boolean } }).updates?.auto_check === false,
        ),
      { timeout: 5_000 },
    );

    // Trigger Check for Updates -> titlebar chip appears and popover opens with stripped notes
    await app.press("id:settings-check-updates-btn");
    await app.waitFor("id:titlebar-update-chip", { timeout: 10_000 });
    await app.waitFor("id:titlebar-update-popover-content", { timeout: 5_000 });
    await app.waitFor("Marklet v0.3.0 available", { timeout: 5_000 });
    await app.waitFor("Built-in updater chip and About dialog", { timeout: 5_000 });

    // Click Update & Restart -> closes popover and renders in-place download progress in titlebar
    await app.press("id:popover-update-install");
    await app.waitFor("id:titlebar-update-downloading", { timeout: 5_000 });
    await app.waitFor("Downloading…", { timeout: 5_000 });
    await app.waitFor("Downloading v0.3.0…", { timeout: 5_000 });

    // Simulate download failure -> transitions to Retry chip and exposes error in Popover
    releaseDownload();
    await app.waitFor("id:titlebar-update-retry-chip", { timeout: 5_000 });

    // Switch to dark mode and verify retry popover renders & completes installOnQuit -> restart
    await app.setColorScheme("dark");
    await app.press("id:titlebar-update-retry-chip");
    await app.waitFor("id:popover-update-error", { timeout: 5_000 });
    await app.press("id:popover-update-install");
    await app.waitFor("id:titlebar-update-restart", { timeout: 5_000 });
    await app.waitUntil(() => restartCalls === 1, { timeout: 5_000 });
  } finally {
    app.dispose();
  }
});

test("Headless UI supports dismissing update chip for session and skipping a version permanently", async () => {
  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_updater_skip:";
  daemon.preferencesExists = true;
  daemon.preferences = {
    language: "en",
    theme: "light",
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
    updates: {
      auto_check: true,
      last_check_at: Math.floor(Date.now() / 1000),
      skipped_version: "",
    },
  };

  const app = await open("../../App.tsx", {
    platform: "macos",
    width: 1320,
    height: 860,
    colorScheme: "light",
    modules: {
      "marklet-native": daemon.toNativeModuleStub(),
      "nsh/updater": {
        shellInfo: {
          version: "0.2.0",
          build: 1,
          nshVersion: "0.11.1",
          packages: false,
        },
        checkForUpdate: async () => ({
          version: "0.3.5",
          notes: "- Polish release",
          url: "https://github.com/vicanso/marklet/releases/download/v0.3.5/marklet-macos-universal.tar.gz",
          canInstall: true,
          shell: false,
        }),
      },
    },
  });

  try {
    await app.waitFor("id:nav-settings", { timeout: 10_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-check-updates-btn", { timeout: 10_000 });
    await app.press("id:settings-check-updates-btn");
    await app.waitFor("id:titlebar-update-chip", { timeout: 10_000 });
    await app.waitFor("id:titlebar-update-popover-content", { timeout: 5_000 });

    // Skip This Version persists skipped_version and removes chip
    await app.press("id:popover-update-skip");
    await app.waitFor("id:titlebar-update-chip", { state: "gone", timeout: 5_000 });
    await app.waitUntil(
      () =>
        daemon.calls.some(
          (c) =>
            c.route === "system.preferencesSave" &&
            (c.req as { updates?: { skipped_version?: string } }).updates?.skipped_version === "0.3.5",
        ),
      { timeout: 5_000 },
    );

    // Check manually again -> chip returns, dismiss hides for session without overwriting skipped_version
    await app.press("id:settings-check-updates-btn");
    await app.waitFor("id:titlebar-update-chip", { timeout: 10_000 });
    await app.press("id:titlebar-update-dismiss");
    await app.waitFor("id:titlebar-update-chip", { state: "gone", timeout: 5_000 });
  } finally {
    app.dispose();
  }
});
