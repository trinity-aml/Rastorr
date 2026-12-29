import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join } from 'node:path'

import { describe, expect, it } from 'vitest'

import { DEFAULTS } from '~/features/settings/form'

type Texts = { [name: string]: string | Texts }

const read = (code: string): Texts => JSON.parse(readFileSync(`src/locales/${code}.json`, 'utf8'))
const codes = readdirSync('src/locales')
  .filter(name => name.endsWith('.json'))
  .map(name => name.replace('.json', ''))

const flat = (texts: Texts, before = ''): [string, string][] =>
  Object.entries(texts).flatMap(([name, text]): [string, string][] =>
    typeof text === 'string' ? [[before + name, text]] : flat(text, `${before}${name}.`),
  )

const sources = (folder: string): string[] =>
  readdirSync(folder).flatMap(name => {
    const path = join(folder, name)
    if (statSync(path).isDirectory()) return sources(path)
    return /\.tsx?$/.test(name) && !/\.test\./.test(name) && folder !== 'src/test' ? [readFileSync(path, 'utf8')] : []
  })

const english = new Map(flat(read('en')))
const placeholders = (text: string) => (text.match(/\{\{\w+\}\}/g) || []).sort()

describe('texts', () => {
  it.each(codes)('are all there in "%s", with the same places for values', code => {
    const texts = new Map(flat(read(code)))
    expect([...texts.keys()].sort()).toEqual([...english.keys()].sort())
    const wrong = [...texts].filter(([key, text]) => `${placeholders(text)}` !== `${placeholders(english.get(key)!)}`)
    expect(wrong).toEqual([])
  })

  it('exist for every key that the page asks for', () => {
    const code = sources('src').join('\n')
    const asked = [
      // t('Key') and t(x ? 'Key' : 'Other')
      ...[...code.matchAll(/\bt\(([^()]*?)[,)]/g)].flatMap(([, inside]) =>
        [...inside.matchAll(/'([A-Z][^']+)'/g)].map(([, key]) => key),
      ),
      // names with a dot are keys wherever they are
      ...[...code.matchAll(/'([A-Z][A-Za-z]+\.[A-Z][\w.]*)'/g)].map(([, key]) => key),
      ...[...code.matchAll(/\b(?:label|hint|name): '([A-Z][a-z]+(?:[A-Z][a-z]+)+)'/g)].map(([, key]) => key),
    ]
    // fields of the settings, and names that are the same in all languages
    const names = [...Object.keys(DEFAULTS), 'TMDBSettings.APIKey', 'CacheParts', 'AudioLang', 'JacRed', 'VidHub']
    const missing = [...new Set(asked)].filter(key => !english.has(key) && !names.includes(key)).sort()
    expect(missing).toEqual([])
  })
})
