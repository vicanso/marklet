import { Storage, colorScheme, locale, setColorScheme, signal } from "nsh";
import type {
  CandidateStatus,
  EscalationKind,
  FileChangeKind,
  RevertMode,
  RevisionKind,
} from "../store/types";

export type LangPref = "system" | "en" | "zh";
export type Lang = "en" | "zh";
export type ThemePref = "system" | "light" | "dark";

export const LANG_STORAGE_KEY = "marklet.lang";
export const THEME_STORAGE_KEY = "marklet.theme";

let storageNamespace = "";
let prefChangeListener: (() => void) | null = null;

export function setI18nStorageNamespace(ns: string): void {
  storageNamespace = ns;
}

export function setI18nPrefChangeListener(fn: (() => void) | null): void {
  prefChangeListener = fn;
}

function scopedKey(key: string): string {
  return storageNamespace ? `${storageNamespace}${key}` : key;
}

const langPref = signal<LangPref>("system");
const themePref = signal<ThemePref>("system");

/** Reactive effective UI language derived from user preference and system locale. */
export function currentLang(): Lang {
  const pref = langPref();
  if (pref === "en" || pref === "zh") return pref;
  return locale().toLowerCase().startsWith("zh") ? "zh" : "en";
}

/** Current language preference (`system`, `en`, or `zh`). */
export function getLangPref(): LangPref {
  return langPref();
}

/** Current appearance preference (`system`, `light`, or `dark`). */
export function getThemePref(): ThemePref {
  return themePref();
}

/** Pick localized English or Simplified Chinese copy reactively. */
export function L<T>(en: T, zh: T): T {
  return currentLang() === "zh" ? zh : en;
}

/** Localize secret resolution source badge (`env` / `dotenv` / `keychain` / `missing`). */
export function localizeSecretSource(source: "env" | "dotenv" | "keychain" | "missing"): string {
  switch (source) {
    case "env":
      return L("Env", "环境变量");
    case "dotenv":
      return ".env.local";
    case "keychain":
      return L("Configured", "已配置");
    case "missing":
      return L("Missing", "未配置");
    default:
      return source;
  }
}

/** Localize workflow run trigger source (`studio` / `cli` / `http` / `schedule`). */
export function localizeRunSource(source: string): string {
  switch (source) {
    case "studio":
      return L("Studio", "工作台");
    case "cli":
      return "CLI";
    case "http":
      return "HTTP API";
    case "schedule":
      return L("Schedule", "定时触发");
    default:
      return source;
  }
}

/** Localize approval decision actor (`studio-user` / `system`). */
export function localizeActor(actor?: string | null): string {
  if (!actor || actor === "system") return L("System", "系统");
  if (actor === "studio-user") return L("You (Studio)", "当前用户");
  return actor;
}

/** Localize workspace revision kind badge (`baseline` / `manual` / `promoted` / `reverted`). */
export function localizeRevisionKind(kind: RevisionKind | string): string {
  switch (kind) {
    case "baseline":
      return L("Baseline", "基线");
    case "manual":
      return L("Snapshot", "手动快照");
    case "promoted":
      return L("Promoted", "已切换");
    case "reverted":
      return L("Reverted", "已回退");
    default:
      return kind;
  }
}

/** Localize candidate status badge (`staged` / `verified` / `promoted` / `discarded` / `failed`). */
export function localizeCandidateStatus(status: CandidateStatus | string): string {
  switch (status) {
    case "staged":
      return L("Staged", "已暂存");
    case "verified":
      return L("Verified", "已验证");
    case "promoted":
      return L("Promoted", "已切换");
    case "discarded":
      return L("Discarded", "已放弃");
    case "failed":
      return L("Failed", "未通过");
    default:
      return status;
  }
}

/** Localize candidate file change kind (`added` / `modified` / `deleted`). */
export function localizeFileChangeKind(kind: FileChangeKind | string): string {
  switch (kind) {
    case "added":
      return L("Added", "新增");
    case "modified":
      return L("Modified", "修改");
    case "deleted":
      return L("Deleted", "删除");
    default:
      return kind;
  }
}

/** Localize candidate tool privilege escalation kind. */
export function localizeEscalationKind(kind: EscalationKind | string): string {
  switch (kind) {
    case "new_host_or_bash_tool":
      return L("New host or bash tool", "新增宿主机或 Bash 工具");
    case "runtime_upgraded_to_host":
      return L("Upgraded to host runtime", "升级为宿主机运行时");
    case "new_secret_env_binding":
      return L("New secret env binding", "新增密钥环境变量绑定");
    case "sandbox_allowed_hosts_widened":
      return L("Allowed hosts widened", "扩大沙箱外网白名单");
    case "approval_gate_relaxed":
      return L("Approval gate relaxed", "放宽审批关口限制");
    case "side_effect_flag_relaxed":
      return L("Side-effect flag relaxed", "取消副作用标记");
    default:
      return kind;
  }
}

/** Localize revision revert mode label. */
export function localizeRevertMode(mode: RevertMode): string {
  return mode === "undo_revision"
    ? L("Undo revision", "撤销此次修订")
    : L("Restore snapshot", "恢复至此快照");
}

/** Update and persist the UI language preference. */
export function setLangPref(pref: LangPref): void {
  langPref.set(pref);
  const key = scopedKey(LANG_STORAGE_KEY);
  if (pref === "system") {
    void Storage.removeItem(key).catch(() => {});
  } else {
    void Storage.setItem(key, pref).catch(() => {});
  }
  prefChangeListener?.();
}

/** Update and persist the app appearance preference (`system`, `light`, or `dark`). */
export function setThemePref(pref: ThemePref): void {
  themePref.set(pref);
  setColorScheme(pref);
  const key = scopedKey(THEME_STORAGE_KEY);
  if (pref === "system") {
    void Storage.removeItem(key).catch(() => {});
  } else {
    void Storage.setItem(key, pref).catch(() => {});
  }
  prefChangeListener?.();
}

/** Hydrate language & appearance from `config/preferences.yaml` without re-triggering file save. */
export function applyHydratedI18nPrefs(lang: LangPref, theme: ThemePref): void {
  langPref.set(lang);
  themePref.set(theme);
  setColorScheme(theme);
  const langKey = scopedKey(LANG_STORAGE_KEY);
  if (lang === "system") {
    void Storage.removeItem(langKey).catch(() => {});
  } else {
    void Storage.setItem(langKey, lang).catch(() => {});
  }
  const themeKey = scopedKey(THEME_STORAGE_KEY);
  if (theme === "system") {
    void Storage.removeItem(themeKey).catch(() => {});
  } else {
    void Storage.setItem(themeKey, theme).catch(() => {});
  }
}

/** Toggle directly between light and dark based on the currently active color scheme. */
export function toggleTheme(): void {
  setThemePref(colorScheme() === "dark" ? "light" : "dark");
}

/** Restore persisted language and appearance preferences before showing the main UI. */
export async function initPreferences(): Promise<void> {
  try {
    const [savedLang, savedTheme] = await Promise.all([
      Storage.getItem(scopedKey(LANG_STORAGE_KEY)),
      Storage.getItem(scopedKey(THEME_STORAGE_KEY)),
    ]);
    if (savedLang === "en" || savedLang === "zh" || savedLang === "system") {
      langPref.set(savedLang);
    }
    if (savedTheme === "light" || savedTheme === "dark" || savedTheme === "system") {
      themePref.set(savedTheme);
      setColorScheme(savedTheme);
    }
  } catch {
    // Ignore storage read errors in restricted or ephemeral test contexts.
  }
}
