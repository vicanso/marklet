import { expect, test } from "nsh/test";
import { setCustomizeTabActive } from "../lib/preferences";
import { InMemoryDaemonAdapter, openWithDaemon } from "../store/testing/inMemoryDaemonAdapter";

test("Headless UI Settings -> Customize -> macOS Widgets lists cards, shows stale/sync state, confirms removal, and renders empty state in light and dark modes", async () => {
  setCustomizeTabActive(false);

  const daemon = InMemoryDaemonAdapter.withStarterDefaults();
  daemon.namespace = "ui_widgets_settings:";
  daemon.preferencesExists = true;
  daemon.preferences = {
    language: "en",
    theme: "light",
    active_workspace_id: "starter",
    onboarding_dismissed: true,
    default_home_tab: "overview",
  };

  const staleTs = new Date(Date.now() - 3_600_000).toISOString();
  const freshTs = new Date().toISOString();
  daemon.seedWidgetCard({
    workspaceId: "starter",
    workspaceName: "Starter",
    widgetId: "stale-ops",
    compositeId: "starter:stale-ops",
    spec: {
      template: "status",
      title: "Ops Stale Status",
      staleAfter: "5m",
      refreshWorkflow: { name: "sync_ops", input: {} },
      statuses: [{ label: "Worker", state: "warn", detail: "Delayed" }],
    },
    staleAfterMs: 300_000,
    createdAt: staleTs,
    updatedAt: staleTs,
  });
  daemon.seedWidgetCard({
    workspaceId: "starter",
    workspaceName: "Starter",
    widgetId: "fresh-note",
    compositeId: "starter:fresh-note",
    spec: {
      template: "text",
      title: "Fresh Note Card",
      summary: "Up to date",
    },
    staleAfterMs: 3_600_000,
    createdAt: freshTs,
    updatedAt: freshTs,
  });

  const app = await openWithDaemon("../../App.tsx", daemon, {
    platform: "macos",
    width: 1320,
    height: 860,
    colorScheme: "light",
  });

  try {
    await app.waitFor("id:nav-settings", { timeout: 10_000 });
    await app.press("id:nav-settings");
    await app.waitFor("id:settings-tab-customize", { timeout: 10_000 });
    await app.press("id:settings-tab-customize");

    // Both widget cards appear; only stale-ops renders stale badge and Sync button
    await app.waitFor("id:settings-widgets-reload-btn", { timeout: 10_000 });
    await app.waitFor("id:widget-card-row-starter:stale-ops", { timeout: 10_000 });
    await app.waitFor("id:widget-card-row-starter:fresh-note", { timeout: 10_000 });
    expect(app.shows("id:widget-card-stale-starter:stale-ops")).toBe(true);
    expect(app.shows("id:widget-card-stale-starter:fresh-note")).toBe(false);
    expect(app.shows("id:widget-card-refresh-btn-starter:stale-ops")).toBe(true);
    expect(app.shows("id:widget-card-refresh-btn-starter:fresh-note")).toBe(false);

    // Reload Widgets triggers widgets.reload and native reloadWidgets
    const reloadCallsBefore = daemon.reloadWidgetsCalls;
    await app.press("id:settings-widgets-reload-btn");
    await app.waitUntil(
      () => daemon.calls.some((c) => c.route === "widgets.reload") && daemon.reloadWidgetsCalls > reloadCallsBefore,
      { timeout: 5_000 },
    );

    // Sync button triggers widgets.refreshCard
    await app.press("id:widget-card-refresh-btn-starter:stale-ops");
    await app.waitUntil(
      () => daemon.calls.some((c) => c.route === "widgets.refreshCard"),
      { timeout: 5_000 },
    );

    // First remove press without handler cancels AlertDialog -> row stays
    await app.press("id:widget-card-remove-btn-starter:stale-ops");
    expect(app.dialogs().length).toBe(1);
    expect(app.shows("id:widget-card-row-starter:stale-ops")).toBe(true);

    // Confirm removal via AlertDialog handler for both cards -> empty state renders
    app.onDialog(() => "Remove");
    await app.press("id:widget-card-remove-btn-starter:stale-ops");
    await app.waitFor("id:widget-card-row-starter:stale-ops", { state: "gone", timeout: 5_000 });

    await app.press("id:widget-card-remove-btn-starter:fresh-note");
    await app.waitFor("id:widget-card-row-starter:fresh-note", { state: "gone", timeout: 5_000 });
    await app.waitFor("id:settings-widgets-empty", { timeout: 5_000 });

    // Switch to dark color scheme and verify macOS Widgets controls remain visible
    await app.setColorScheme("dark");
    await app.waitFor("id:settings-widgets-empty", { timeout: 5_000 });
    expect(app.shows("id:settings-widgets-reload-btn")).toBe(true);
  } finally {
    setCustomizeTabActive(false);
    app.dispose();
  }
});
