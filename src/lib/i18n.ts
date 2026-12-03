import { Storage, colorScheme, locale, setColorScheme, signal } from "nsh";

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
