import { useQuery } from '@tanstack/react-query'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { findPosters, hasPosters, shortTitle } from '~/lib/posters'

// Milliseconds without a key pressed
const PAUSE = 700
const MOST = 12

export const POSTERS = ['posters']

const useSettled = (value: string) => {
  const [settled, setSettled] = useState(value)
  useEffect(() => {
    // the first one is no typing
    const timer = window.setTimeout(() => setSettled(value), settled ? PAUSE : 0)
    return () => window.clearTimeout(timer)
  }, [value, settled])
  return settled
}

// Posters of TMDB for a title. `found` is there when it has answered.
export const usePosters = (title: string) => {
  const { i18n } = useTranslation()
  const [language, setLanguage] = useState(i18n.language === 'ru' ? 'ru' : 'en')
  const query = useSettled(shortTitle(title) || title)
  const isPossible = useQuery({ queryKey: [...POSTERS, 'key'], queryFn: hasPosters, staleTime: 60_000 }).data
  const { data, isFetching, refetch } = useQuery({
    queryKey: [...POSTERS, language, query],
    queryFn: async ({ signal }) => (await findPosters(query, language, signal)).slice(0, MOST),
    enabled: Boolean(isPossible && query),
    staleTime: Infinity,
  })
  return { isPossible, found: data, isFetching, refetch, language, setLanguage }
}
