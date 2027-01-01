import { batch, Storage, signal } from "nsh";
import {
  applyHydratedI18nPrefs,
  getLangPref,
  getThemePref,
  type LangPref,
  setI18nPrefChangeListener,
  type ThemePref,
} from "./i18n";

export type UiDensity = "comfortable" | "compact";
export type DefaultEditorMode = "visual" | "split" | "editor";
export type EditorFontSize = 12 | 13 | 14 | 15;
export type DefaultHomeTab = "overview" | "sessions";

export type SessionSourceFilter = "all" | "manual" | "schedule";
export type SessionStatusFilter = "all" | "waiting_approval" | "running" | "completed" | "failed";
export type StatsRangePref = "today" | "7d" | "30d" | "all";
export type StatsScopePref = "workspace" | "all";
export type SchedulesFilter = "all" | "services" | "workflows";
export type ToolsSourceFilter = "used" | "all" | "local" | "mcp";

export interface RetentionPolicyPrefs {
  runRetentionDays: number;
  emptyPatrolRetentionHours: number;
  traceLogRetentionDays: number;
  skipEmptyPatrolTraceLogs: boolean;
}

export type KvCacheBackendPref = "local" | "redis" | "redis_cluster";
export type KvFallbackPolicyPref = "error" | "local";

export interface GlobalKvCachePrefs {
  backend: KvCacheBackendPref;
  redisUrl: string;
  keyPrefix: string;
  timeoutMs: number;
  fallback: KvFallbackPolicyPref;
}

export type WebSearchProviderPref = "" | "tavily" | "brave" | "serper" | "searxng";

export interface GlobalWebSearchPrefs {
  provider: WebSearchProviderPref;
  apiKey: string;
  baseUrl: string;
  maxResults: number;
}

export type NotificationModePref = "enabled" | "silent" | "muted";

export interface NotificationPrefs {
  mode: NotificationModePref;
  onFailure: boolean;
  onApproval: boolean;
}

export const UPDATE_CHECK_INTERVAL_SECS = 2 * 24 * 60 * 60;

export interface UpdatePrefs {
  autoCheck: boolean;
  lastCheckAt: number;
  skippedVersion: string;
}

export interface DetachedPanelPref {
  workspaceId: string;
  panelName: string;
  alwaysOnTop: boolean;
}

export interface SidebarSectionVisibility {
  quickRuns: boolean;
  approvals: boolean;
  running: boolean;
  recent: boolean;
}

export interface CustomWorkflowTemplate {
  id: string;
  name: string;
  description: string;
  markdown: string;
  createdAt: string;
}

export interface QuickRunPreset {
  id: string;
  title: string;
  workflow: string;
  workspace?: string;
  input: Record<string, unknown>;
  pinned: boolean;
  useClipboard?: boolean;
  createdAt: string;
}

export interface PreferencesFilePayload {
  language: LangPref;
  theme: ThemePref;
  density: UiDensity;
  default_home_tab: DefaultHomeTab;
  default_editor_mode: DefaultEditorMode;
  editor_font_size: EditorFontSize;
  show_test_runner_by_default: boolean;
  show_dev_gallery: boolean;
  reduce_transparency?: boolean;
  high_contrast?: boolean;
  onboarding_dismissed: boolean;
  active_workspace_id: string;
  sidebar_open: boolean;
  sidebar_recent_open: boolean;
  panel_column_open?: boolean;
  panel_column_width?: number;
  recent_runs_limit: number;
  sidebar_sections: {
    quick_runs: boolean;
    approvals: boolean;
    running: boolean;
    recent: boolean;
  };
  sessions_hide_empty: boolean;
  sessions_source_filter: SessionSourceFilter;
  sessions_status_filter: SessionStatusFilter;
  sessions_workspace_filter: string;
  stats_range: StatsRangePref;
  stats_scope: StatsScopePref;
  schedules_filter: SchedulesFilter;
  tools_source_filter: ToolsSourceFilter;
  last_overview_visit_at?: string | null;
  retention?: {
    run_retention_days: number;
    empty_patrol_retention_hours: number;
    trace_log_retention_days: number;
    skip_empty_patrol_trace_logs: boolean;
  };
  kv_cache?: {
    backend: string;
    redis_url: string;
    key_prefix: string;
    timeout_ms: number;
    fallback: string;
  };
  web_search?: {
    provider?: string | null;
    api_key?: string | null;
    base_url?: string | null;
    max_results?: number;
  };
  notifications?: {
    mode: NotificationModePref;
    on_failure: boolean;
    on_approval: boolean;
  };
  updates?: {
    auto_check: boolean;
    last_check_at: number;
    skipped_version?: string;
  };
  quick_run_shortcut?: string;
  quick_run_presets: {
    id: string;
    title: string;
    workflow: string;
    workspace?: string;
    input: Record<string, unknown>;
    pinned: boolean;
    use_clipboard?: boolean;
    created_at: string;
  }[];
  custom_templates: {
    id: string;
    name: string;
    description: string;
    markdown: string;
    created_at: string;
  }[];
  detached_panels?: {
    workspace_id: string;
    panel_name: string;
    always_on_top: boolean;
  }[];
}

export const PREFS_STORAGE_KEY = "marklet.prefs.v1";
export const TEMPLATES_STORAGE_KEY = "marklet.templates.v1";
export const PRESETS_STORAGE_KEY = "marklet.presets.v1";

let storageNamespace = "";
let filePersistenceReady = false;
let hadLegacyStorageData = false;
let writeChain: Promise<void> = Promise.resolve();
const resetListeners = new Set<() => void>();
let preferencesFileSaver: ((payload: PreferencesFilePayload) => Promise<void>) | null = null;

export function setPrefsStorageNamespace(ns: string): void {
  storageNamespace = ns;
}

export function setPreferencesResetListener(fn: (() => void) | null): () => void {
  if (!fn) return () => {};
  resetListeners.add(fn);
  return () => {
    resetListeners.delete(fn);
  };
}

const preferencesSaverStack: Array<(payload: PreferencesFilePayload) => Promise<void>> = [];

/** Inject the persistence saver (wired by `WorkbenchStore` to `daemon.call("system.preferencesSave", ...)`). */
export function setPreferencesFileSaver(
  saver: ((payload: PreferencesFilePayload) => Promise<void>) | null,
): () => void {
  if (!saver) {
    preferencesSaverStack.length = 0;
    preferencesFileSaver = null;
    return () => {};
  }
  preferencesSaverStack.push(saver);
  preferencesFileSaver = saver;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const idx = preferencesSaverStack.lastIndexOf(saver);
    if (idx >= 0) {
      preferencesSaverStack.splice(idx, 1);
    }
    if (preferencesFileSaver === saver) {
      preferencesFileSaver = preferencesSaverStack[preferencesSaverStack.length - 1] ?? null;
    }
  };
}

export function flushPreferencesSave(): Promise<void> {
  return writeChain;
}

function scopedKey(key: string): string {
  return storageNamespace ? `${storageNamespace}${key}` : key;
}

interface PersistedPrefs {
  density: UiDensity;
  defaultHomeTab: DefaultHomeTab;
  defaultEditorMode: DefaultEditorMode;
  editorFontSize: EditorFontSize;
  showTestRunnerByDefault: boolean;
  showDevGallery: boolean;
  reduceTransparency: boolean;
  highContrast: boolean;
  sidebarSections: SidebarSectionVisibility;
  recentRunsLimit: number;
  onboardingDismissed: boolean;
  activeWorkspaceId: string;
  sidebarOpen: boolean;
  sidebarRecentOpen: boolean;
  panelColumnOpen: boolean;
  panelColumnWidth: number;
  sessionsHideEmpty: boolean;
  sessionsSourceFilter: SessionSourceFilter;
  sessionsStatusFilter: SessionStatusFilter;
  sessionsWorkspaceFilter: string;
  statsRange: StatsRangePref;
  statsScope: StatsScopePref;
  schedulesFilter: SchedulesFilter;
  toolsSourceFilter: ToolsSourceFilter;
  lastOverviewVisitAt: string | null;
  retention: RetentionPolicyPrefs;
  kvCache: GlobalKvCachePrefs;
  webSearch: GlobalWebSearchPrefs;
  notifications: NotificationPrefs;
  updates: UpdatePrefs;
  quickRunShortcut: string;
  detachedPanels: DetachedPanelPref[];
}

const DEFAULT_RETENTION_POLICY: RetentionPolicyPrefs = {
  runRetentionDays: 30,
  emptyPatrolRetentionHours: 2,
  traceLogRetentionDays: 7,
  skipEmptyPatrolTraceLogs: true,
};

const DEFAULT_KV_CACHE_PREFS: GlobalKvCachePrefs = {
  backend: "local",
  redisUrl: "",
  keyPrefix: "marklet",
  timeoutMs: 1500,
  fallback: "error",
};

const DEFAULT_WEB_SEARCH_PREFS: GlobalWebSearchPrefs = {
  provider: "",
  apiKey: "",
  baseUrl: "",
  maxResults: 5,
};

const DEFAULT_NOTIFICATION_PREFS: NotificationPrefs = {
  mode: "enabled",
  onFailure: true,
  onApproval: true,
};

const DEFAULT_UPDATE_PREFS: UpdatePrefs = {
  autoCheck: true,
  lastCheckAt: 0,
  skippedVersion: "",
};

const DEFAULT_SIDEBAR_SECTIONS: SidebarSectionVisibility = {
  quickRuns: true,
  approvals: true,
  running: true,
  recent: true,
};

const DEFAULT_PREFS: PersistedPrefs = {
  density: "comfortable",
  defaultHomeTab: "overview",
  defaultEditorMode: "visual",
  editorFontSize: 13,
  showTestRunnerByDefault: true,
  showDevGallery: false,
  reduceTransparency: false,
  highContrast: false,
  sidebarSections: { ...DEFAULT_SIDEBAR_SECTIONS },
  recentRunsLimit: 8,
  onboardingDismissed: false,
  activeWorkspaceId: "starter",
  sidebarOpen: true,
  sidebarRecentOpen: true,
  panelColumnOpen: true,
  panelColumnWidth: 340,
  sessionsHideEmpty: false,
  sessionsSourceFilter: "all",
  sessionsStatusFilter: "all",
  sessionsWorkspaceFilter: "all",
  statsRange: "7d",
  statsScope: "all",
  schedulesFilter: "all",
  toolsSourceFilter: "used",
  lastOverviewVisitAt: null,
  retention: { ...DEFAULT_RETENTION_POLICY },
  kvCache: { ...DEFAULT_KV_CACHE_PREFS },
  webSearch: { ...DEFAULT_WEB_SEARCH_PREFS },
  notifications: { ...DEFAULT_NOTIFICATION_PREFS },
  updates: { ...DEFAULT_UPDATE_PREFS },
  quickRunShortcut: "",
  detachedPanels: [],
};

const uiDensity = signal<UiDensity>(DEFAULT_PREFS.density);
const defaultHomeTab = signal<DefaultHomeTab>(DEFAULT_PREFS.defaultHomeTab);
const defaultEditorMode = signal<DefaultEditorMode>(DEFAULT_PREFS.defaultEditorMode);
const editorFontSize = signal<EditorFontSize>(DEFAULT_PREFS.editorFontSize);
const showTestRunnerByDefault = signal<boolean>(DEFAULT_PREFS.showTestRunnerByDefault);
const showDevGallery = signal<boolean>(DEFAULT_PREFS.showDevGallery);
const reduceTransparency = signal<boolean>(DEFAULT_PREFS.reduceTransparency);
const highContrast = signal<boolean>(DEFAULT_PREFS.highContrast);
const sidebarSections = signal<SidebarSectionVisibility>({ ...DEFAULT_SIDEBAR_SECTIONS });
const recentRunsLimit = signal<number>(DEFAULT_PREFS.recentRunsLimit);
const onboardingDismissed = signal<boolean>(DEFAULT_PREFS.onboardingDismissed);

const activeWorkspaceIdPref = signal<string>(DEFAULT_PREFS.activeWorkspaceId);
const sidebarOpenPref = signal<boolean>(DEFAULT_PREFS.sidebarOpen);
const sidebarRecentOpen = signal<boolean>(DEFAULT_PREFS.sidebarRecentOpen);
const panelColumnOpenPref = signal<boolean>(DEFAULT_PREFS.panelColumnOpen);
const panelColumnWidthPref = signal<number>(DEFAULT_PREFS.panelColumnWidth);
const sessionHideEmptyPref = signal<boolean>(DEFAULT_PREFS.sessionsHideEmpty);

function clampPanelWidth(w: number): number {
  return Math.round(Math.max(260, Math.min(560, Number.isFinite(w) ? w : 340)));
}
const sessionSourceFilterPref = signal<SessionSourceFilter>(DEFAULT_PREFS.sessionsSourceFilter);
const sessionStatusFilterPref = signal<SessionStatusFilter>(DEFAULT_PREFS.sessionsStatusFilter);
const sessionWorkspaceFilterPref = signal<string>(DEFAULT_PREFS.sessionsWorkspaceFilter);
const statsRangePref = signal<StatsRangePref>(DEFAULT_PREFS.statsRange);
const statsScopePref = signal<StatsScopePref>(DEFAULT_PREFS.statsScope);
const schedulesFilter = signal<SchedulesFilter>(DEFAULT_PREFS.schedulesFilter);
const toolsSourceFilter = signal<ToolsSourceFilter>(DEFAULT_PREFS.toolsSourceFilter);
const lastOverviewVisitAtPref = signal<string | null>(DEFAULT_PREFS.lastOverviewVisitAt);
const retentionPolicy = signal<RetentionPolicyPrefs>({ ...DEFAULT_RETENTION_POLICY });
const kvCachePrefs = signal<GlobalKvCachePrefs>({ ...DEFAULT_KV_CACHE_PREFS });
const webSearchPrefs = signal<GlobalWebSearchPrefs>({ ...DEFAULT_WEB_SEARCH_PREFS });
const notificationPrefs = signal<NotificationPrefs>({ ...DEFAULT_NOTIFICATION_PREFS });
const updatePrefs = signal<UpdatePrefs>({ ...DEFAULT_UPDATE_PREFS });
const quickRunShortcutPref = signal<string>(DEFAULT_PREFS.quickRunShortcut);
const detachedPanelsPref = signal<DetachedPanelPref[]>([]);
const preferencesFilePath = signal<string>("");

const customTemplates = signal<CustomWorkflowTemplate[]>([]);
const quickRunPresets = signal<QuickRunPreset[]>([]);

/** Non-persisted UI flag for jumping directly to Settings -> Customize. */
const customizeTabActive = signal<boolean>(false);

export const isCustomizeTabActive = () => customizeTabActive();
export function setCustomizeTabActive(active: boolean): void {
  customizeTabActive.set(active);
}

setI18nPrefChangeListener(() => {
  if (filePersistenceReady) {
    enqueueFileSave();
  }
});

function makeId(prefix: string): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 7)}`;
}

function snapshotPrefs(): PersistedPrefs {
  return {
    density: uiDensity(),
    defaultHomeTab: defaultHomeTab(),
    defaultEditorMode: defaultEditorMode(),
    editorFontSize: editorFontSize(),
    showTestRunnerByDefault: showTestRunnerByDefault(),
    showDevGallery: showDevGallery(),
    reduceTransparency: reduceTransparency(),
    highContrast: highContrast(),
    sidebarSections: { ...sidebarSections() },
    recentRunsLimit: recentRunsLimit(),
    onboardingDismissed: onboardingDismissed(),
    activeWorkspaceId: activeWorkspaceIdPref(),
    sidebarOpen: sidebarOpenPref(),
    sidebarRecentOpen: sidebarRecentOpen(),
    panelColumnOpen: panelColumnOpenPref(),
    panelColumnWidth: panelColumnWidthPref(),
    sessionsHideEmpty: sessionHideEmptyPref(),
    sessionsSourceFilter: sessionSourceFilterPref(),
    sessionsStatusFilter: sessionStatusFilterPref(),
    sessionsWorkspaceFilter: sessionWorkspaceFilterPref(),
    statsRange: statsRangePref(),
    statsScope: statsScopePref(),
    schedulesFilter: schedulesFilter(),
    toolsSourceFilter: toolsSourceFilter(),
    lastOverviewVisitAt: lastOverviewVisitAtPref(),
    retention: { ...retentionPolicy() },
    kvCache: { ...kvCachePrefs() },
    webSearch: { ...webSearchPrefs() },
    notifications: { ...notificationPrefs() },
    updates: { ...updatePrefs() },
    quickRunShortcut: quickRunShortcutPref(),
    detachedPanels: detachedPanelsPref().map((d) => ({ ...d })),
  };
}

function buildPreferencesFilePayload(): PreferencesFilePayload {
  const sec = sidebarSections();
  const ret = retentionPolicy();
  const kv = kvCachePrefs();
  const ws = webSearchPrefs();
  const notif = notificationPrefs();
  const upd = updatePrefs();
  return {
    language: getLangPref(),
    theme: getThemePref(),
    density: uiDensity(),
    default_home_tab: defaultHomeTab(),
    default_editor_mode: defaultEditorMode(),
    editor_font_size: editorFontSize(),
    show_test_runner_by_default: showTestRunnerByDefault(),
    show_dev_gallery: showDevGallery(),
    reduce_transparency: reduceTransparency(),
    high_contrast: highContrast(),
    onboarding_dismissed: onboardingDismissed(),
    active_workspace_id: activeWorkspaceIdPref(),
    sidebar_open: sidebarOpenPref(),
    sidebar_recent_open: sidebarRecentOpen(),
    panel_column_open: panelColumnOpenPref(),
    panel_column_width: panelColumnWidthPref(),
    recent_runs_limit: recentRunsLimit(),
    sidebar_sections: {
      quick_runs: sec.quickRuns,
      approvals: sec.approvals,
      running: sec.running,
      recent: sec.recent,
    },
    sessions_hide_empty: sessionHideEmptyPref(),
    sessions_source_filter: sessionSourceFilterPref(),
    sessions_status_filter: sessionStatusFilterPref(),
    sessions_workspace_filter: sessionWorkspaceFilterPref(),
    stats_range: statsRangePref(),
    stats_scope: statsScopePref(),
    schedules_filter: schedulesFilter(),
    tools_source_filter: toolsSourceFilter(),
    ...(lastOverviewVisitAtPref() ? { last_overview_visit_at: lastOverviewVisitAtPref()! } : {}),
    retention: {
      run_retention_days: ret.runRetentionDays,
      empty_patrol_retention_hours: ret.emptyPatrolRetentionHours,
      trace_log_retention_days: ret.traceLogRetentionDays,
      skip_empty_patrol_trace_logs: ret.skipEmptyPatrolTraceLogs,
    },
    kv_cache: {
      backend: kv.backend,
      redis_url: kv.redisUrl,
      key_prefix: kv.keyPrefix,
      timeout_ms: kv.timeoutMs,
      fallback: kv.fallback,
    },
    web_search: {
      ...(ws.provider ? { provider: ws.provider } : {}),
      ...(ws.apiKey ? { api_key: ws.apiKey } : {}),
      ...(ws.baseUrl ? { base_url: ws.baseUrl } : {}),
      max_results: ws.maxResults,
    },
    notifications: {
      mode: notif.mode,
      on_failure: notif.onFailure,
      on_approval: notif.onApproval,
    },
    updates: {
      auto_check: upd.autoCheck,
      last_check_at: upd.lastCheckAt,
      ...(upd.skippedVersion ? { skipped_version: upd.skippedVersion } : {}),
    },
    ...(quickRunShortcutPref().trim() ? { quick_run_shortcut: quickRunShortcutPref().trim() } : {}),
    quick_run_presets: quickRunPresets().map((p) => ({
      id: p.id,
      title: p.title,
      workflow: p.workflow,
      ...(p.workspace ? { workspace: p.workspace } : {}),
      input: p.input ?? {},
      pinned: p.pinned,
      ...(p.useClipboard ? { use_clipboard: true } : {}),
      created_at: p.createdAt,
    })),
    custom_templates: customTemplates().map((t) => ({
      id: t.id,
      name: t.name,
      description: t.description,
      markdown: t.markdown,
      created_at: t.createdAt,
    })),
    detached_panels: detachedPanelsPref().map((d) => ({
      workspace_id: d.workspaceId,
      panel_name: d.panelName,
      always_on_top: d.alwaysOnTop,
    })),
  };
}

function enqueueFileSave(): void {
  if (!filePersistenceReady || !preferencesFileSaver) return;
  const payload = buildPreferencesFilePayload();
  const saver = preferencesFileSaver;
  writeChain = writeChain
    .catch(() => {})
    .then(async () => {
      await saver(payload);
    })
    .catch(() => {});
}

function persistPrefs(): void {
  void Storage.setItem(scopedKey(PREFS_STORAGE_KEY), JSON.stringify(snapshotPrefs())).catch(() => {});
  enqueueFileSave();
}

function persistTemplates(): void {
  void Storage.setItem(scopedKey(TEMPLATES_STORAGE_KEY), JSON.stringify(customTemplates())).catch(() => {});
  enqueueFileSave();
}

function persistPresets(): void {
  void Storage.setItem(scopedKey(PRESETS_STORAGE_KEY), JSON.stringify(quickRunPresets())).catch(() => {});
  enqueueFileSave();
}

function isValidLang(v: unknown): v is LangPref {
  return v === "system" || v === "en" || v === "zh";
}

function isValidTheme(v: unknown): v is ThemePref {
  return v === "system" || v === "light" || v === "dark";
}

function isValidDensity(v: unknown): v is UiDensity {
  return v === "comfortable" || v === "compact";
}

function isValidEditorMode(v: unknown): v is DefaultEditorMode {
  return v === "visual" || v === "split" || v === "editor";
}

function isValidFontSize(v: unknown): v is EditorFontSize {
  return v === 12 || v === 13 || v === 14 || v === 15;
}

function isValidHomeTab(v: unknown): v is DefaultHomeTab {
  return v === "overview" || v === "sessions";
}

function isValidSessionSource(v: unknown): v is SessionSourceFilter {
  return v === "all" || v === "manual" || v === "schedule";
}

export function isValidSessionStatus(v: unknown): v is SessionStatusFilter {
  return (
    v === "all" ||
    v === "waiting_approval" ||
    v === "running" ||
    v === "completed" ||
    v === "failed"
  );
}

function sanitizeIsoTimestamp(v: unknown): string | null {
  if (typeof v !== "string") return null;
  const trimmed = v.trim();
  if (!trimmed) return null;
  const parsed = Date.parse(trimmed);
  return Number.isFinite(parsed) ? trimmed : null;
}

function isValidStatsRange(v: unknown): v is StatsRangePref {
  return v === "today" || v === "7d" || v === "30d" || v === "all";
}

function isValidStatsScope(v: unknown): v is StatsScopePref {
  return v === "workspace" || v === "all";
}

function isValidSchedulesFilter(v: unknown): v is SchedulesFilter {
  return v === "all" || v === "services" || v === "workflows";
}

function isValidToolsSourceFilter(v: unknown): v is ToolsSourceFilter {
  return v === "used" || v === "all" || v === "local" || v === "mcp";
}

function sanitizeRetentionPolicy(raw?: Partial<RetentionPolicyPrefs> | null): RetentionPolicyPrefs {
  const runDaysRaw = typeof raw?.runRetentionDays === "number" ? Math.round(raw.runRetentionDays) : DEFAULT_RETENTION_POLICY.runRetentionDays;
  const patrolHoursRaw =
    typeof raw?.emptyPatrolRetentionHours === "number"
      ? Math.round(raw.emptyPatrolRetentionHours)
      : DEFAULT_RETENTION_POLICY.emptyPatrolRetentionHours;
  const logDaysRaw =
    typeof raw?.traceLogRetentionDays === "number"
      ? Math.round(raw.traceLogRetentionDays)
      : DEFAULT_RETENTION_POLICY.traceLogRetentionDays;
  return {
    runRetentionDays: runDaysRaw <= 0 ? 0 : Math.min(3650, runDaysRaw),
    emptyPatrolRetentionHours: patrolHoursRaw <= 0 ? 0 : Math.min(8760, patrolHoursRaw),
    traceLogRetentionDays: logDaysRaw <= 0 ? 0 : Math.min(365, logDaysRaw),
    skipEmptyPatrolTraceLogs:
      typeof raw?.skipEmptyPatrolTraceLogs === "boolean"
        ? raw.skipEmptyPatrolTraceLogs
        : DEFAULT_RETENTION_POLICY.skipEmptyPatrolTraceLogs,
  };
}

function normalizeKvBackendPref(v: unknown): KvCacheBackendPref {
  const s = typeof v === "string" ? v.trim().toLowerCase() : "";
  if (s === "redis") return "redis";
  if (s === "redis_cluster" || s === "cluster") return "redis_cluster";
  return "local";
}

function sanitizeKvCachePrefs(raw?: Partial<GlobalKvCachePrefs> | null): GlobalKvCachePrefs {
  const backend = normalizeKvBackendPref(raw?.backend);
  const redisUrl = typeof raw?.redisUrl === "string" ? raw.redisUrl.trim() : "";
  const prefixRaw = typeof raw?.keyPrefix === "string" ? raw.keyPrefix.trim() : "";
  const timeoutRaw =
    typeof raw?.timeoutMs === "number" && Number.isFinite(raw.timeoutMs)
      ? Math.round(raw.timeoutMs)
      : DEFAULT_KV_CACHE_PREFS.timeoutMs;
  const fallback: KvFallbackPolicyPref =
    typeof raw?.fallback === "string" && raw.fallback.trim().toLowerCase() === "local"
      ? "local"
      : "error";
  return {
    backend,
    redisUrl,
    keyPrefix: prefixRaw || DEFAULT_KV_CACHE_PREFS.keyPrefix,
    timeoutMs: Math.min(30_000, Math.max(100, timeoutRaw)),
    fallback,
  };
}

function normalizeWebSearchProviderPref(v: unknown): WebSearchProviderPref {
  const s = typeof v === "string" ? v.trim().toLowerCase() : "";
  if (s === "tavily" || s === "brave" || s === "serper" || s === "searxng") {
    return s;
  }
  return "";
}

function sanitizeWebSearchPrefs(raw?: Partial<GlobalWebSearchPrefs> | null): GlobalWebSearchPrefs {
  const provider = normalizeWebSearchProviderPref(raw?.provider);
  const apiKey = typeof raw?.apiKey === "string" ? raw.apiKey.trim() : "";
  const baseUrl = typeof raw?.baseUrl === "string" ? raw.baseUrl.trim().replace(/\/+$/, "") : "";
  const maxRaw =
    typeof raw?.maxResults === "number" && Number.isFinite(raw.maxResults)
      ? Math.round(raw.maxResults)
      : DEFAULT_WEB_SEARCH_PREFS.maxResults;
  const maxResults = maxRaw <= 0 ? DEFAULT_WEB_SEARCH_PREFS.maxResults : Math.min(10, Math.max(1, maxRaw));
  return {
    provider,
    apiKey,
    baseUrl,
    maxResults,
  };
}

function normalizeNotificationMode(v: unknown): NotificationModePref {
  const s = typeof v === "string" ? v.trim().toLowerCase() : "";
  if (s === "silent") return "silent";
  if (s === "muted") return "muted";
  return "enabled";
}

function sanitizeNotificationPrefs(raw?: Partial<NotificationPrefs> | null): NotificationPrefs {
  return {
    mode: normalizeNotificationMode(raw?.mode),
    onFailure:
      typeof raw?.onFailure === "boolean"
        ? raw.onFailure
        : DEFAULT_NOTIFICATION_PREFS.onFailure,
    onApproval:
      typeof raw?.onApproval === "boolean"
        ? raw.onApproval
        : DEFAULT_NOTIFICATION_PREFS.onApproval,
  };
}

function sanitizeUpdatePrefs(raw?: Partial<UpdatePrefs> | null): UpdatePrefs {
  const lastRaw =
    typeof raw?.lastCheckAt === "number" && Number.isFinite(raw.lastCheckAt) && raw.lastCheckAt > 0
      ? Math.floor(raw.lastCheckAt)
      : 0;
  const skipped =
    typeof raw?.skippedVersion === "string"
      ? raw.skippedVersion.trim().replace(/^v/i, "").slice(0, 64)
      : "";
  return {
    autoCheck:
      typeof raw?.autoCheck === "boolean"
        ? raw.autoCheck
        : DEFAULT_UPDATE_PREFS.autoCheck,
    lastCheckAt: lastRaw,
    skippedVersion: skipped,
  };
}

function sanitizeDetachedPanels(raw: unknown): DetachedPanelPref[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: DetachedPanelPref[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const obj = item as {
      workspaceId?: unknown;
      panelName?: unknown;
      alwaysOnTop?: unknown;
      workspace_id?: unknown;
      panel_name?: unknown;
      always_on_top?: unknown;
    };
    const ws = String(obj.workspaceId ?? obj.workspace_id ?? "").trim();
    const panel = String(obj.panelName ?? obj.panel_name ?? "").trim();
    if (!ws || !panel) continue;
    const key = `${ws}::${panel}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({
      workspaceId: ws,
      panelName: panel,
      alwaysOnTop: Boolean(obj.alwaysOnTop ?? obj.always_on_top),
    });
    if (out.length >= 20) break;
  }
  return out;
}

export async function initUserPreferences(): Promise<void> {
  filePersistenceReady = false;
  hadLegacyStorageData = false;
  try {
    const [rawPrefs, rawTemplates, rawPresets] = await Promise.all([
      Storage.getItem(scopedKey(PREFS_STORAGE_KEY)),
      Storage.getItem(scopedKey(TEMPLATES_STORAGE_KEY)),
      Storage.getItem(scopedKey(PRESETS_STORAGE_KEY)),
    ]);
    hadLegacyStorageData = Boolean(rawPrefs || rawTemplates || rawPresets);

    if (rawPrefs) {
      try {
        const parsed = JSON.parse(rawPrefs) as Partial<PersistedPrefs>;
        if (isValidDensity(parsed.density)) uiDensity.set(parsed.density);
        if (isValidHomeTab(parsed.defaultHomeTab)) defaultHomeTab.set(parsed.defaultHomeTab);
        if (isValidEditorMode(parsed.defaultEditorMode)) defaultEditorMode.set(parsed.defaultEditorMode);
        if (isValidFontSize(parsed.editorFontSize)) editorFontSize.set(parsed.editorFontSize);
        if (typeof parsed.showTestRunnerByDefault === "boolean") {
          showTestRunnerByDefault.set(parsed.showTestRunnerByDefault);
        }
        if (typeof parsed.showDevGallery === "boolean") {
          showDevGallery.set(parsed.showDevGallery);
        }
        if (typeof parsed.reduceTransparency === "boolean") {
          reduceTransparency.set(parsed.reduceTransparency);
        }
        if (typeof parsed.highContrast === "boolean") {
          highContrast.set(parsed.highContrast);
        }
        if (parsed.sidebarSections && typeof parsed.sidebarSections === "object") {
          const s = parsed.sidebarSections as Partial<SidebarSectionVisibility>;
          sidebarSections.set({
            quickRuns: typeof s.quickRuns === "boolean" ? s.quickRuns : DEFAULT_SIDEBAR_SECTIONS.quickRuns,
            approvals: typeof s.approvals === "boolean" ? s.approvals : DEFAULT_SIDEBAR_SECTIONS.approvals,
            running: typeof s.running === "boolean" ? s.running : DEFAULT_SIDEBAR_SECTIONS.running,
            recent: typeof s.recent === "boolean" ? s.recent : DEFAULT_SIDEBAR_SECTIONS.recent,
          });
        }
        if (typeof parsed.recentRunsLimit === "number" && parsed.recentRunsLimit >= 1 && parsed.recentRunsLimit <= 50) {
          recentRunsLimit.set(parsed.recentRunsLimit);
        }
        if (typeof parsed.onboardingDismissed === "boolean") {
          onboardingDismissed.set(parsed.onboardingDismissed);
        }
        if (typeof parsed.activeWorkspaceId === "string" && parsed.activeWorkspaceId.trim()) {
          activeWorkspaceIdPref.set(parsed.activeWorkspaceId.trim());
        }
        if (typeof parsed.sidebarOpen === "boolean") {
          sidebarOpenPref.set(parsed.sidebarOpen);
        }
        if (typeof parsed.sidebarRecentOpen === "boolean") {
          sidebarRecentOpen.set(parsed.sidebarRecentOpen);
        }
        if (typeof parsed.panelColumnOpen === "boolean") {
          panelColumnOpenPref.set(parsed.panelColumnOpen);
        }
        if (typeof parsed.panelColumnWidth === "number") {
          panelColumnWidthPref.set(clampPanelWidth(parsed.panelColumnWidth));
        }
        if (typeof parsed.sessionsHideEmpty === "boolean") {
          sessionHideEmptyPref.set(parsed.sessionsHideEmpty);
        }
        if (isValidSessionSource(parsed.sessionsSourceFilter)) {
          sessionSourceFilterPref.set(parsed.sessionsSourceFilter);
        }
        if (isValidSessionStatus(parsed.sessionsStatusFilter)) {
          sessionStatusFilterPref.set(parsed.sessionsStatusFilter);
        }
        if (typeof parsed.sessionsWorkspaceFilter === "string" && parsed.sessionsWorkspaceFilter.trim()) {
          sessionWorkspaceFilterPref.set(parsed.sessionsWorkspaceFilter.trim());
        }
        if (isValidStatsRange(parsed.statsRange)) {
          statsRangePref.set(parsed.statsRange);
        }
        if (isValidStatsScope(parsed.statsScope)) {
          statsScopePref.set(parsed.statsScope);
        }
        if (isValidSchedulesFilter(parsed.schedulesFilter)) {
          schedulesFilter.set(parsed.schedulesFilter);
        }
        if (isValidToolsSourceFilter(parsed.toolsSourceFilter)) {
          toolsSourceFilter.set(parsed.toolsSourceFilter);
        }
        if (parsed.lastOverviewVisitAt !== undefined) {
          lastOverviewVisitAtPref.set(sanitizeIsoTimestamp(parsed.lastOverviewVisitAt));
        }
        if (parsed.retention && typeof parsed.retention === "object") {
          retentionPolicy.set(sanitizeRetentionPolicy(parsed.retention));
        }
        if (parsed.kvCache && typeof parsed.kvCache === "object") {
          kvCachePrefs.set(sanitizeKvCachePrefs(parsed.kvCache));
        }
        if (parsed.webSearch && typeof parsed.webSearch === "object") {
          webSearchPrefs.set(sanitizeWebSearchPrefs(parsed.webSearch));
        }
        if (parsed.notifications && typeof parsed.notifications === "object") {
          notificationPrefs.set(sanitizeNotificationPrefs(parsed.notifications));
        }
        if (parsed.updates && typeof parsed.updates === "object") {
          updatePrefs.set(sanitizeUpdatePrefs(parsed.updates));
        }
        if (typeof parsed.quickRunShortcut === "string") {
          quickRunShortcutPref.set(parsed.quickRunShortcut.trim());
        }
        if (Array.isArray(parsed.detachedPanels)) {
          detachedPanelsPref.set(sanitizeDetachedPanels(parsed.detachedPanels));
        }
      } catch {
        // Ignore malformed persisted preferences
      }
    }

    if (rawTemplates) {
      try {
        const parsed = JSON.parse(rawTemplates);
        if (Array.isArray(parsed)) {
          customTemplates.set(
            parsed.filter(
              (item): item is CustomWorkflowTemplate =>
                Boolean(item) &&
                typeof item === "object" &&
                typeof item.id === "string" &&
                typeof item.name === "string" &&
                typeof item.markdown === "string",
            ),
          );
        }
      } catch {
        // Ignore malformed custom templates
      }
    }

    if (rawPresets) {
      try {
        const parsed = JSON.parse(rawPresets);
        if (Array.isArray(parsed)) {
          quickRunPresets.set(
            parsed.filter(
              (item): item is QuickRunPreset =>
                Boolean(item) &&
                typeof item === "object" &&
                typeof item.id === "string" &&
                typeof item.title === "string" &&
                typeof item.workflow === "string",
            ),
          );
        }
      } catch {
        // Ignore malformed quick-run presets
      }
    }
  } catch {
    // Ignore storage access errors in ephemeral test contexts
  }
}

/** Hydrate all persisted settings and view filters from `<marklet_home>/config/preferences.yaml`. */
export function hydratePreferencesFromFile(
  filePrefs: Partial<PreferencesFilePayload> | null | undefined,
  exists: boolean,
  filePath?: string,
): PreferencesFilePayload {
  filePersistenceReady = false;
  preferencesFilePath.set(filePath ?? "");

  if (exists && filePrefs && typeof filePrefs === "object") {
    batch(() => {
      const nextLang = isValidLang(filePrefs.language) ? filePrefs.language : getLangPref();
      const nextTheme = isValidTheme(filePrefs.theme) ? filePrefs.theme : getThemePref();
      applyHydratedI18nPrefs(nextLang, nextTheme);

      if (isValidDensity(filePrefs.density)) uiDensity.set(filePrefs.density);
      if (isValidHomeTab(filePrefs.default_home_tab)) defaultHomeTab.set(filePrefs.default_home_tab);
      if (isValidEditorMode(filePrefs.default_editor_mode)) {
        defaultEditorMode.set(filePrefs.default_editor_mode);
      }
      if (isValidFontSize(filePrefs.editor_font_size)) {
        editorFontSize.set(filePrefs.editor_font_size);
      }
      if (typeof filePrefs.show_test_runner_by_default === "boolean") {
        showTestRunnerByDefault.set(filePrefs.show_test_runner_by_default);
      }
      if (typeof filePrefs.show_dev_gallery === "boolean") {
        showDevGallery.set(filePrefs.show_dev_gallery);
      }
      reduceTransparency.set(
        typeof filePrefs.reduce_transparency === "boolean"
          ? filePrefs.reduce_transparency
          : DEFAULT_PREFS.reduceTransparency,
      );
      highContrast.set(
        typeof filePrefs.high_contrast === "boolean"
          ? filePrefs.high_contrast
          : DEFAULT_PREFS.highContrast,
      );
      if (typeof filePrefs.onboarding_dismissed === "boolean") {
        onboardingDismissed.set(filePrefs.onboarding_dismissed);
      }
      if (typeof filePrefs.active_workspace_id === "string" && filePrefs.active_workspace_id.trim()) {
        activeWorkspaceIdPref.set(filePrefs.active_workspace_id.trim());
      }
      if (typeof filePrefs.sidebar_open === "boolean") {
        sidebarOpenPref.set(filePrefs.sidebar_open);
      }
      if (typeof filePrefs.sidebar_recent_open === "boolean") {
        sidebarRecentOpen.set(filePrefs.sidebar_recent_open);
      }
      if (typeof filePrefs.panel_column_open === "boolean") {
        panelColumnOpenPref.set(filePrefs.panel_column_open);
      }
      if (typeof filePrefs.panel_column_width === "number" && filePrefs.panel_column_width > 0) {
        panelColumnWidthPref.set(clampPanelWidth(filePrefs.panel_column_width));
      }
      if (
        typeof filePrefs.recent_runs_limit === "number" &&
        filePrefs.recent_runs_limit >= 1 &&
        filePrefs.recent_runs_limit <= 50
      ) {
        recentRunsLimit.set(Math.round(filePrefs.recent_runs_limit));
      }
      if (filePrefs.sidebar_sections && typeof filePrefs.sidebar_sections === "object") {
        const s = filePrefs.sidebar_sections;
        sidebarSections.set({
          quickRuns:
            typeof s.quick_runs === "boolean" ? s.quick_runs : DEFAULT_SIDEBAR_SECTIONS.quickRuns,
          approvals:
            typeof s.approvals === "boolean" ? s.approvals : DEFAULT_SIDEBAR_SECTIONS.approvals,
          running: typeof s.running === "boolean" ? s.running : DEFAULT_SIDEBAR_SECTIONS.running,
          recent: typeof s.recent === "boolean" ? s.recent : DEFAULT_SIDEBAR_SECTIONS.recent,
        });
      }
      if (typeof filePrefs.sessions_hide_empty === "boolean") {
        sessionHideEmptyPref.set(filePrefs.sessions_hide_empty);
      }
      if (isValidSessionSource(filePrefs.sessions_source_filter)) {
        sessionSourceFilterPref.set(filePrefs.sessions_source_filter);
      }
      if (isValidSessionStatus(filePrefs.sessions_status_filter)) {
        sessionStatusFilterPref.set(filePrefs.sessions_status_filter);
      }
      if (
        typeof filePrefs.sessions_workspace_filter === "string" &&
        filePrefs.sessions_workspace_filter.trim()
      ) {
        sessionWorkspaceFilterPref.set(filePrefs.sessions_workspace_filter.trim());
      }
      if (isValidStatsRange(filePrefs.stats_range)) {
        statsRangePref.set(filePrefs.stats_range);
      }
      if (isValidStatsScope(filePrefs.stats_scope)) {
        statsScopePref.set(filePrefs.stats_scope);
      }
      if (isValidSchedulesFilter(filePrefs.schedules_filter)) {
        schedulesFilter.set(filePrefs.schedules_filter);
      }
      if (isValidToolsSourceFilter(filePrefs.tools_source_filter)) {
        toolsSourceFilter.set(filePrefs.tools_source_filter);
      }
      if (filePrefs.last_overview_visit_at !== undefined) {
        lastOverviewVisitAtPref.set(sanitizeIsoTimestamp(filePrefs.last_overview_visit_at));
      }
      if (filePrefs.retention && typeof filePrefs.retention === "object") {
        retentionPolicy.set(
          sanitizeRetentionPolicy({
            runRetentionDays: filePrefs.retention.run_retention_days,
            emptyPatrolRetentionHours: filePrefs.retention.empty_patrol_retention_hours,
            traceLogRetentionDays: filePrefs.retention.trace_log_retention_days,
            skipEmptyPatrolTraceLogs: filePrefs.retention.skip_empty_patrol_trace_logs,
          }),
        );
      }
      if (filePrefs.kv_cache && typeof filePrefs.kv_cache === "object") {
        kvCachePrefs.set(
          sanitizeKvCachePrefs({
            backend: normalizeKvBackendPref(filePrefs.kv_cache.backend),
            redisUrl: filePrefs.kv_cache.redis_url,
            keyPrefix: filePrefs.kv_cache.key_prefix,
            timeoutMs: filePrefs.kv_cache.timeout_ms,
            fallback: filePrefs.kv_cache.fallback === "local" ? "local" : "error",
          }),
        );
      }
      if (filePrefs.web_search && typeof filePrefs.web_search === "object") {
        webSearchPrefs.set(
          sanitizeWebSearchPrefs({
            provider: normalizeWebSearchProviderPref(filePrefs.web_search.provider),
            apiKey: filePrefs.web_search.api_key ?? "",
            baseUrl: filePrefs.web_search.base_url ?? "",
            maxResults: filePrefs.web_search.max_results,
          }),
        );
      }
      if (filePrefs.notifications && typeof filePrefs.notifications === "object") {
        notificationPrefs.set(
          sanitizeNotificationPrefs({
            mode: normalizeNotificationMode(filePrefs.notifications.mode),
            onFailure: filePrefs.notifications.on_failure,
            onApproval: filePrefs.notifications.on_approval,
          }),
        );
      }
      if (filePrefs.updates && typeof filePrefs.updates === "object") {
        updatePrefs.set(
          sanitizeUpdatePrefs({
            autoCheck: filePrefs.updates.auto_check,
            lastCheckAt: filePrefs.updates.last_check_at,
            skippedVersion: filePrefs.updates.skipped_version ?? "",
          }),
        );
      }
      if (typeof filePrefs.quick_run_shortcut === "string") {
        quickRunShortcutPref.set(filePrefs.quick_run_shortcut.trim());
      }

      if (Array.isArray(filePrefs.quick_run_presets)) {
        quickRunPresets.set(
          filePrefs.quick_run_presets
            .filter(
              (item) =>
                Boolean(item) &&
                typeof item === "object" &&
                typeof item.id === "string" &&
                typeof item.title === "string" &&
                typeof item.workflow === "string",
            )
            .map((item) => ({
              id: item.id,
              title: item.title,
              workflow: item.workflow,
              ...(typeof item.workspace === "string" && item.workspace.trim()
                ? { workspace: item.workspace.trim() }
                : {}),
              input:
                item.input && typeof item.input === "object" && !Array.isArray(item.input)
                  ? item.input
                  : {},
              pinned: Boolean(item.pinned),
              ...(typeof item.use_clipboard === "boolean" && item.use_clipboard
                ? { useClipboard: true }
                : {}),
              createdAt: typeof item.created_at === "string" ? item.created_at : "",
            })),
        );
      }

      if (Array.isArray(filePrefs.custom_templates)) {
        customTemplates.set(
          filePrefs.custom_templates
            .filter(
              (item) =>
                Boolean(item) &&
                typeof item === "object" &&
                typeof item.id === "string" &&
                typeof item.name === "string" &&
                typeof item.markdown === "string",
            )
            .map((item) => ({
              id: item.id,
              name: item.name,
              description: typeof item.description === "string" ? item.description : "",
              markdown: item.markdown,
              createdAt: typeof item.created_at === "string" ? item.created_at : "",
            })),
        );
      }

      if (Array.isArray(filePrefs.detached_panels)) {
        detachedPanelsPref.set(sanitizeDetachedPanels(filePrefs.detached_panels));
      }
    });

    filePersistenceReady = true;
    void Storage.setItem(scopedKey(PREFS_STORAGE_KEY), JSON.stringify(snapshotPrefs())).catch(() => {});
  } else {
    filePersistenceReady = true;
    if (hadLegacyStorageData || getLangPref() !== "system" || getThemePref() !== "system") {
      persistPrefs();
    }
  }

  return buildPreferencesFilePayload();
}

export function getPreferencesFilePath(): string {
  return preferencesFilePath();
}

export function getUiDensity(): UiDensity {
  return uiDensity();
}

export function setUiDensity(density: UiDensity): void {
  uiDensity.set(density);
  persistPrefs();
}

export function getDefaultHomeTab(): DefaultHomeTab {
  return defaultHomeTab();
}

export function setDefaultHomeTab(tab: DefaultHomeTab): void {
  defaultHomeTab.set(tab);
  persistPrefs();
}

export function getDefaultEditorMode(): DefaultEditorMode {
  return defaultEditorMode();
}

export function setDefaultEditorMode(mode: DefaultEditorMode): void {
  defaultEditorMode.set(mode);
  persistPrefs();
}

export function getEditorFontSize(): EditorFontSize {
  return editorFontSize();
}

export function setEditorFontSize(fontSize: EditorFontSize): void {
  editorFontSize.set(fontSize);
  persistPrefs();
}

export function getShowTestRunnerByDefault(): boolean {
  return showTestRunnerByDefault();
}

export function setShowTestRunnerByDefault(show: boolean): void {
  showTestRunnerByDefault.set(show);
  persistPrefs();
}

export function getShowDevGallery(): boolean {
  return showDevGallery();
}

export function setShowDevGallery(show: boolean): void {
  showDevGallery.set(show);
  persistPrefs();
}

export function getReduceTransparency(): boolean {
  return reduceTransparency();
}

export function setReduceTransparency(next: boolean): void {
  reduceTransparency.set(Boolean(next));
  persistPrefs();
}

export function getHighContrast(): boolean {
  return highContrast();
}

export function setHighContrast(next: boolean): void {
  highContrast.set(Boolean(next));
  persistPrefs();
}

export function getSidebarSections(): SidebarSectionVisibility {
  return sidebarSections();
}

export function setSidebarSections(next: Partial<SidebarSectionVisibility>): void {
  sidebarSections.set({ ...sidebarSections(), ...next });
  persistPrefs();
}

export function getRecentRunsLimit(): number {
  return recentRunsLimit();
}

export function setRecentRunsLimit(limit: number): void {
  const clamped = Math.max(1, Math.min(50, Math.round(limit)));
  recentRunsLimit.set(clamped);
  persistPrefs();
}

export function getOnboardingDismissed(): boolean {
  return onboardingDismissed();
}

export function setOnboardingDismissed(dismissed: boolean): void {
  onboardingDismissed.set(dismissed);
  persistPrefs();
}

export function getSidebarRecentOpen(): boolean {
  return sidebarRecentOpen();
}

export function setSidebarRecentOpen(open: boolean): void {
  sidebarRecentOpen.set(open);
  persistPrefs();
}

export function getSchedulesFilter(): SchedulesFilter {
  return schedulesFilter();
}

export function setSchedulesFilter(next: SchedulesFilter): void {
  schedulesFilter.set(next);
  persistPrefs();
}

export function getToolsSourceFilter(): ToolsSourceFilter {
  return toolsSourceFilter();
}

export function setToolsSourceFilter(next: ToolsSourceFilter): void {
  toolsSourceFilter.set(next);
  persistPrefs();
}

export function getLastOverviewVisitAt(): string | null {
  return lastOverviewVisitAtPref();
}

export function setLastOverviewVisitAt(iso: string | null): void {
  lastOverviewVisitAtPref.set(sanitizeIsoTimestamp(iso));
  persistPrefs();
}

export function getRetentionPolicy(): RetentionPolicyPrefs {
  return retentionPolicy();
}

export function updateRetentionPolicy(patch: Partial<RetentionPolicyPrefs>): void {
  retentionPolicy.set(sanitizeRetentionPolicy({ ...retentionPolicy(), ...patch }));
  persistPrefs();
}

export function getKvCachePrefs(): GlobalKvCachePrefs {
  return kvCachePrefs();
}

export async function updateKvCachePrefs(patch: Partial<GlobalKvCachePrefs>): Promise<void> {
  kvCachePrefs.set(sanitizeKvCachePrefs({ ...kvCachePrefs(), ...patch }));
  persistPrefs();
  if (filePersistenceReady) {
    await writeChain;
  }
}

export function getGlobalWebSearchPrefs(): GlobalWebSearchPrefs {
  return webSearchPrefs();
}

export async function updateWebSearchPrefs(patch: Partial<GlobalWebSearchPrefs>): Promise<void> {
  webSearchPrefs.set(sanitizeWebSearchPrefs({ ...webSearchPrefs(), ...patch }));
  persistPrefs();
  if (filePersistenceReady) {
    await writeChain;
  }
}

export function getNotificationPrefs(): NotificationPrefs {
  return notificationPrefs();
}

export function updateNotificationPrefs(patch: Partial<NotificationPrefs>): void {
  notificationPrefs.set(sanitizeNotificationPrefs({ ...notificationPrefs(), ...patch }));
  persistPrefs();
}

export function setNotificationMode(mode: NotificationModePref): void {
  updateNotificationPrefs({ mode });
}

export function getUpdatePrefs(): UpdatePrefs {
  return updatePrefs();
}

export function updateUpdatePrefs(patch: Partial<UpdatePrefs>): void {
  updatePrefs.set(sanitizeUpdatePrefs({ ...updatePrefs(), ...patch }));
  persistPrefs();
}

/** Whether a background update check is due (never checked, clock moved backwards, or >= interval elapsed). */
export function isUpdateCheckDue(
  lastCheckAtSec: number,
  nowSec: number,
  intervalSec: number = UPDATE_CHECK_INTERVAL_SECS,
): boolean {
  return lastCheckAtSec <= 0 || nowSec < lastCheckAtSec || nowSec - lastCheckAtSec >= intervalSec;
}

export function getQuickRunShortcut(): string {
  return quickRunShortcutPref();
}

export function setQuickRunShortcut(shortcut: string): void {
  quickRunShortcutPref.set(shortcut.trim());
  persistPrefs();
}

export function savePersistedWorkspaceId(workspaceId: string): void {
  const trimmed = workspaceId.trim();
  if (!trimmed) return;
  activeWorkspaceIdPref.set(trimmed);
  persistPrefs();
}

export function savePersistedSidebarOpen(open: boolean): void {
  sidebarOpenPref.set(open);
  persistPrefs();
}

export function getPersistedPanelColumnOpen(): boolean {
  return panelColumnOpenPref();
}

export function savePersistedPanelColumnOpen(open: boolean): void {
  panelColumnOpenPref.set(open);
  persistPrefs();
}

export function getPersistedPanelColumnWidth(): number {
  return panelColumnWidthPref();
}

export function savePersistedPanelColumnWidth(width: number): void {
  panelColumnWidthPref.set(clampPanelWidth(width));
  persistPrefs();
}

export function getPersistedDetachedPanels(): DetachedPanelPref[] {
  return detachedPanelsPref();
}

export function savePersistedDetachedPanels(items: DetachedPanelPref[]): void {
  detachedPanelsPref.set(sanitizeDetachedPanels(items));
  persistPrefs();
}

export function savePersistedSessionFilters(opts: {
  workspaceId?: string;
  status?: string;
  source?: string;
  hideEmpty?: boolean;
}): void {
  let changed = false;
  batch(() => {
    if (opts.workspaceId !== undefined) {
      sessionWorkspaceFilterPref.set(opts.workspaceId.trim() || "all");
      changed = true;
    }
    if (opts.status !== undefined && isValidSessionStatus(opts.status)) {
      sessionStatusFilterPref.set(opts.status);
      changed = true;
    }
    if (opts.source !== undefined && isValidSessionSource(opts.source)) {
      sessionSourceFilterPref.set(opts.source);
      changed = true;
    }
    if (opts.hideEmpty !== undefined) {
      sessionHideEmptyPref.set(opts.hideEmpty);
      changed = true;
    }
  });
  if (changed) {
    persistPrefs();
  }
}

export function savePersistedStatsRange(range: StatsRangePref): void {
  statsRangePref.set(range);
  persistPrefs();
}

export function savePersistedStatsScope(scope: StatsScopePref): void {
  statsScopePref.set(scope);
  persistPrefs();
}

export function getCustomTemplates(): CustomWorkflowTemplate[] {
  return customTemplates();
}

export function addCustomTemplate(
  tpl: Omit<CustomWorkflowTemplate, "id" | "createdAt">,
): CustomWorkflowTemplate {
  const created: CustomWorkflowTemplate = {
    id: makeId("tpl"),
    name: tpl.name.trim(),
    description: tpl.description.trim(),
    markdown: tpl.markdown,
    createdAt: new Date().toISOString(),
  };
  customTemplates.update((prev) => [created, ...prev]);
  persistTemplates();
  return created;
}

export function removeCustomTemplate(id: string): void {
  customTemplates.update((prev) => prev.filter((t) => t.id !== id));
  persistTemplates();
}

export function getQuickRunPresets(): QuickRunPreset[] {
  return quickRunPresets();
}

export function upsertQuickRunPreset(
  preset: Omit<QuickRunPreset, "id" | "createdAt"> & { id?: string },
): QuickRunPreset {
  const existing = preset.id ? quickRunPresets().find((p) => p.id === preset.id) : undefined;
  const trimmedWs = preset.workspace?.trim() || undefined;
  const useClipboard = Boolean(preset.useClipboard);
  const saved: QuickRunPreset = {
    id: existing?.id ?? preset.id ?? makeId("preset"),
    title: preset.title.trim(),
    workflow: preset.workflow,
    ...(trimmedWs ? { workspace: trimmedWs } : {}),
    input: { ...preset.input },
    pinned: Boolean(preset.pinned),
    ...(useClipboard ? { useClipboard: true } : {}),
    createdAt: existing?.createdAt ?? new Date().toISOString(),
  };
  if (existing) {
    quickRunPresets.update((prev) => prev.map((p) => (p.id === saved.id ? saved : p)));
  } else {
    quickRunPresets.update((prev) => [saved, ...prev]);
  }
  persistPresets();
  return saved;
}

export function removeQuickRunPreset(id: string): void {
  quickRunPresets.update((prev) => prev.filter((p) => p.id !== id));
  persistPresets();
}

export function resetPreferences(): void {
  batch(() => {
    uiDensity.set(DEFAULT_PREFS.density);
    defaultHomeTab.set(DEFAULT_PREFS.defaultHomeTab);
    defaultEditorMode.set(DEFAULT_PREFS.defaultEditorMode);
    editorFontSize.set(DEFAULT_PREFS.editorFontSize);
    showTestRunnerByDefault.set(DEFAULT_PREFS.showTestRunnerByDefault);
    showDevGallery.set(DEFAULT_PREFS.showDevGallery);
    reduceTransparency.set(DEFAULT_PREFS.reduceTransparency);
    highContrast.set(DEFAULT_PREFS.highContrast);
    sidebarSections.set({ ...DEFAULT_SIDEBAR_SECTIONS });
    recentRunsLimit.set(DEFAULT_PREFS.recentRunsLimit);
    onboardingDismissed.set(DEFAULT_PREFS.onboardingDismissed);
    sidebarOpenPref.set(DEFAULT_PREFS.sidebarOpen);
    sidebarRecentOpen.set(DEFAULT_PREFS.sidebarRecentOpen);
    panelColumnOpenPref.set(DEFAULT_PREFS.panelColumnOpen);
    panelColumnWidthPref.set(DEFAULT_PREFS.panelColumnWidth);
    sessionHideEmptyPref.set(DEFAULT_PREFS.sessionsHideEmpty);
    sessionSourceFilterPref.set(DEFAULT_PREFS.sessionsSourceFilter);
    sessionStatusFilterPref.set(DEFAULT_PREFS.sessionsStatusFilter);
    sessionWorkspaceFilterPref.set(DEFAULT_PREFS.sessionsWorkspaceFilter);
    statsRangePref.set(DEFAULT_PREFS.statsRange);
    statsScopePref.set(DEFAULT_PREFS.statsScope);
    schedulesFilter.set(DEFAULT_PREFS.schedulesFilter);
    toolsSourceFilter.set(DEFAULT_PREFS.toolsSourceFilter);
    lastOverviewVisitAtPref.set(DEFAULT_PREFS.lastOverviewVisitAt);
    retentionPolicy.set({ ...DEFAULT_RETENTION_POLICY });
    kvCachePrefs.set({ ...DEFAULT_KV_CACHE_PREFS });
    webSearchPrefs.set({ ...DEFAULT_WEB_SEARCH_PREFS });
    notificationPrefs.set({ ...DEFAULT_NOTIFICATION_PREFS });
    updatePrefs.set({ ...DEFAULT_UPDATE_PREFS });
    quickRunShortcutPref.set(DEFAULT_PREFS.quickRunShortcut);
    detachedPanelsPref.set([]);
  });
  void Storage.removeItem(scopedKey(PREFS_STORAGE_KEY)).catch(() => {});
  enqueueFileSave();
  for (const listener of Array.from(resetListeners)) {
    listener();
  }
}
