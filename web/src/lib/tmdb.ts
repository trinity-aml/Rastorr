import { get, urls } from './api'

export interface TmdbSettings {
  APIKey?: string
  APIURL?: string
  ImageURL?: string
  ImageURLRu?: string
}

let known: Promise<TmdbSettings> | undefined

// To be called when the settings change
export const forgetTmdb = () => {
  known = undefined
}

export const tmdbSettings = () => {
  known ||= get<TmdbSettings>(urls.tmdb()).catch(() => {
    known = undefined
    return {}
  })
  return known
}

const address = (url: string | undefined, usual: string) => {
  const text = (url || usual).trim().replace(/\/$/, '')
  return /^https?:\/\//i.test(text) ? text : `https://${text.replace(/^\/\//, '')}`
}

// What a proxy of the API has in front of `/3/...`. Its address may be that of the search.
const apiAddress = (url?: string) =>
  address(url, 'https://api.themoviedb.org')
    .replace(/\/3(?:\/.*)?$/, '')
    .replace(/\/search.*$/, '')

// An answer of TMDB, null without a key for it
export const askTmdb = async <T>(path: string, params: Record<string, unknown>, signal?: AbortSignal) => {
  const { APIKey: key, APIURL: api } = await tmdbSettings()
  return key ? get<T>(`${apiAddress(api)}/3/${path}`, { api_key: key, ...params }, signal) : null
}

// The address of the pictures. People in Russia have one of their own.
export const pictureHost = async (language: string) => {
  const { ImageURL: images, ImageURLRu: russian } = await tmdbSettings()
  return language === 'ru' ? address(russian, 'https://imagetmdb.com') : address(images, 'https://image.tmdb.org')
}
