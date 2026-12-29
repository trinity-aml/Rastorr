import i18n from 'i18next'
import LanguageDetector from 'i18next-browser-languagedetector'
import { initReactI18next } from 'react-i18next'
import bg from '~/locales/bg.json'
import en from '~/locales/en.json'
import fr from '~/locales/fr.json'
import ro from '~/locales/ro.json'
import ru from '~/locales/ru.json'
import ua from '~/locales/ua.json'
import zh from '~/locales/zh.json'
import { brand } from '~/brand'

const texts = { bg, en, fr, ro, ru, ua, zh }

export const LANGUAGES: { code: keyof typeof texts; name: string }[] = [
  { code: 'bg', name: 'Български' },
  { code: 'en', name: 'English' },
  { code: 'fr', name: 'Français' },
  { code: 'ro', name: 'Română' },
  { code: 'ru', name: 'Русский' },
  { code: 'ua', name: 'Українська' },
  { code: 'zh', name: '中文' },
]

// What a browser calls a language, and what it is called here
export const languageOf = (code: string) => {
  const short = code.toLowerCase().slice(0, 2)
  return short === 'uk' ? 'ua' : short
}

const applyToPage = (language: string) => {
  document.documentElement.lang = language === 'ua' ? 'uk' : language
}

i18n
  .use(LanguageDetector)
  .use(initReactI18next)
  .init({
    fallbackLng: 'en',
    supportedLngs: Object.keys(texts),
    // React escapes by itself
    interpolation: { escapeValue: false, defaultVariables: { app: brand.name } },
    detection: { convertDetectedLanguage: languageOf },
    resources: Object.fromEntries(Object.entries(texts).map(([code, translation]) => [code, { translation }])),
  })
i18n.on('languageChanged', applyToPage)
applyToPage(i18n.language)

export default i18n
