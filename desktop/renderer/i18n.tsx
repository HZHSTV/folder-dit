import { createContext, createElement, useContext, useEffect, useMemo, type ReactNode } from "react";
import { componentEnglish } from "./translations";
import { appEnglish } from "./app-translations";
import { workspaceEnglish } from "./workspace-translations";
import { backendEnglish, backendPatterns } from "./backend-translations";

export type Locale = "zh-CN" | "en";
export type LanguagePreference = "auto" | Locale;
export type TranslationValues = Readonly<Record<string, string | number>>;
export type Translate = (key: string, values?: TranslationValues) => string;

const english: Record<string, string> = { ...componentEnglish, ...appEnglish, ...workspaceEnglish };

export function resolveLocale(preference: LanguagePreference, languages: readonly string[]): Locale {
  if (preference !== "auto") return preference;
  for (const language of languages) {
    const primary = language.trim().toLowerCase().split(/[-_]/)[0];
    if (primary === "zh") return "zh-CN";
    if (primary === "en") return "en";
  }
  return "en";
}

/** Values are interpolated once and remain literal: filenames, tag names, and
 * other user data are never fed back through translation or placeholder parsing. */
export function translate(key: string, locale: Locale, values: TranslationValues = {}): string {
  const text = locale === "en" && Object.hasOwn(english, key) ? english[key] : key;
  return text.replace(/\{([a-zA-Z0-9_]+)\}/g, (placeholder, name: string) =>
    Object.prototype.hasOwnProperty.call(values, name) ? String(values[name]) : placeholder,
  );
}

/** Only known application messages are translated. External diagnostics and
 * captured paths/names are retained verbatim, never searched/replaced globally. */
export function translateBackend(message: string | null | undefined, locale: Locale): string {
  if (!message || locale === "zh-CN") return message ?? "";
  if (Object.hasOwn(backendEnglish, message)) return backendEnglish[message];
  for (const [pattern, render] of backendPatterns) {
    const match = pattern.exec(message);
    if (match) return render(match, (nested) => translateBackend(nested, locale));
  }
  return message;
}

const I18nContext = createContext<Locale>("zh-CN");
export function I18nProvider({ locale, children }: { locale: Locale; children: ReactNode }) {
  useEffect(() => { document.documentElement.lang = locale; }, [locale]);
  return createElement(I18nContext.Provider, { value: locale }, children);
}
export function useI18n(): { locale: Locale; t: Translate } {
  const locale = useContext(I18nContext);
  return useMemo(() => ({ locale, t: (key: string, values?: TranslationValues) => translate(key, locale, values) }), [locale]);
}
