import { Storage, signal } from "nsh";

export type UiDensity = "comfortable" | "compact";
export type DefaultEditorMode = "visual" | "split" | "editor";
export type EditorFontSize = 12 | 13 | 14 | 15;
export type DefaultHomeTab = "overview" | "sessions";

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
  input: Record<string, unknown>;
  pinned: boolean;
  createdAt: string;
}

export const PREFS_STORAGE_KEY = "marklet.prefs.v1";
export const TEMPLATES_STORAGE_KEY = "marklet.templates.v1";
export const PRESETS_STORAGE_KEY = "marklet.presets.v1";

let storageNamespace = "";

export function setPrefsStorageNamespace(ns: string): void {
  storageNamespace = ns;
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
  sidebarSections: SidebarSectionVisibility;
  recentRunsLimit: number;
  onboardingDismissed: boolean;
}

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
  sidebarSections: { ...DEFAULT_SIDEBAR_SECTIONS },
  recentRunsLimit: 8,
  onboardingDismissed: false,
};

const uiDensity = signal<UiDensity>(DEFAULT_PREFS.density);
const defaultHomeTab = signal<DefaultHomeTab>(DEFAULT_PREFS.defaultHomeTab);
const defaultEditorMode = signal<DefaultEditorMode>(DEFAULT_PREFS.defaultEditorMode);
const editorFontSize = signal<EditorFontSize>(DEFAULT_PREFS.editorFontSize);
const showTestRunnerByDefault = signal<boolean>(DEFAULT_PREFS.showTestRunnerByDefault);
const showDevGallery = signal<boolean>(DEFAULT_PREFS.showDevGallery);
const sidebarSections = signal<SidebarSectionVisibility>({ ...DEFAULT_SIDEBAR_SECTIONS });
const recentRunsLimit = signal<number>(DEFAULT_PREFS.recentRunsLimit);
const onboardingDismissed = signal<boolean>(DEFAULT_PREFS.onboardingDismissed);

const customTemplates = signal<CustomWorkflowTemplate[]>([]);
const quickRunPresets = signal<QuickRunPreset[]>([]);

/** Non-persisted UI flag for jumping directly to Settings -> Customize. */
const customizeTabActive = signal<boolean>(false);

export const isCustomizeTabActive = () => customizeTabActive();
export function setCustomizeTabActive(active: boolean): void {
  customizeTabActive.set(active);
}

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
    sidebarSections: { ...sidebarSections() },
    recentRunsLimit: recentRunsLimit(),
    onboardingDismissed: onboardingDismissed(),
  };
}

function persistPrefs(): void {
  void Storage.setItem(scopedKey(PREFS_STORAGE_KEY), JSON.stringify(snapshotPrefs())).catch(() => {});
}

function persistTemplates(): void {
  void Storage.setItem(scopedKey(TEMPLATES_STORAGE_KEY), JSON.stringify(customTemplates())).catch(() => {});
}

function persistPresets(): void {
  void Storage.setItem(scopedKey(PRESETS_STORAGE_KEY), JSON.stringify(quickRunPresets())).catch(() => {});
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

export async function initUserPreferences(): Promise<void> {
  try {
    const [rawPrefs, rawTemplates, rawPresets] = await Promise.all([
      Storage.getItem(scopedKey(PREFS_STORAGE_KEY)),
      Storage.getItem(scopedKey(TEMPLATES_STORAGE_KEY)),
      Storage.getItem(scopedKey(PRESETS_STORAGE_KEY)),
    ]);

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
  const saved: QuickRunPreset = {
    id: existing?.id ?? preset.id ?? makeId("preset"),
    title: preset.title.trim(),
    workflow: preset.workflow,
    input: { ...preset.input },
    pinned: Boolean(preset.pinned),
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
  uiDensity.set(DEFAULT_PREFS.density);
  defaultHomeTab.set(DEFAULT_PREFS.defaultHomeTab);
  defaultEditorMode.set(DEFAULT_PREFS.defaultEditorMode);
  editorFontSize.set(DEFAULT_PREFS.editorFontSize);
  showTestRunnerByDefault.set(DEFAULT_PREFS.showTestRunnerByDefault);
  showDevGallery.set(DEFAULT_PREFS.showDevGallery);
  sidebarSections.set({ ...DEFAULT_SIDEBAR_SECTIONS });
  recentRunsLimit.set(DEFAULT_PREFS.recentRunsLimit);
  onboardingDismissed.set(DEFAULT_PREFS.onboardingDismissed);
  void Storage.removeItem(scopedKey(PREFS_STORAGE_KEY)).catch(() => {});
}
