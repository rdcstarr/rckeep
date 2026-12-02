import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { locale } from "@tauri-apps/plugin-os";
import en from "@/locales/en.json";
import ro from "@/locales/ro.json";

export type Language = "en" | "ro";

/** Maps an OS locale tag such as "ro-RO" to a supported language, English for anything else. */
export function pickLanguage(osLocale: string | null | undefined): Language {
  return osLocale?.toLowerCase().startsWith("ro") ? "ro" : "en";
}

/** Reads the OS language through the Tauri OS plugin, English when it is unavailable. */
async function detectLanguage(): Promise<Language> {
  try {
    // WebKit's navigator.language does not follow the macOS language for an app without localizations.
    return pickLanguage(await locale());
  } catch {
    // Outside the Tauri shell (browser preview, tests) there is no OS plugin to ask.
    return "en";
  }
}

/** Initialises i18next with the OS language; call once before the first render. */
export async function setupI18n(): Promise<void> {
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en }, ro: { translation: ro } },
    lng: await detectLanguage(),
    fallbackLng: "en",
    interpolation: { escapeValue: false },
  });
}
