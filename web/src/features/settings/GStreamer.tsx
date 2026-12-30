import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { get, post, urls } from '~/lib/api'
import { GST_KEY, useGstRuntime } from '~/lib/gstreamer'
import type { Values } from './form'
import { Setting, type Item } from './Setting'

const OLDEST = 1.22

const LANGUAGES = [
  ['', 'GStreamer.AudioLangDefault'],
  ['ru', 'Русский'],
  ['en', 'English'],
  ['uk', 'Українська'],
  ['bg', 'Български'],
  ['zh', '中文'],
  ['fr', 'Français'],
  ['ro', 'Română'],
].map(([value, label]) => ({ value, label }))

const number = (name: string, min = 0): Item => ({
  kind: 'number',
  name,
  min,
  label: `GStreamer.${name}`,
  hint: `GStreamer.${name}Hint`,
})
const toggle = (name: string, hasHint = true): Item => ({
  kind: 'switch',
  name,
  label: `GStreamer.${name}`,
  hint: hasHint ? `GStreamer.${name}Hint` : undefined,
})

const GROUPS: { name: string; hint?: string; items: Item[] }[] = [
  {
    name: 'GStreamer.SectionGeneral',
    items: [
      { kind: 'number', name: 'GSTVersion', min: OLDEST, label: 'GStreamer.Version', hint: 'GStreamer.VersionHint' },
      { kind: 'text', name: 'GSTPath', label: 'GStreamer.Path', hint: 'GStreamer.PathHint' },
      {
        kind: 'choice',
        name: 'Source',
        label: 'GStreamer.Source',
        hint: 'GStreamer.SourceHint',
        options: [
          { value: 'stream', label: 'GStreamer.SourceStream' },
          { value: 'play', label: 'GStreamer.SourcePlay' },
        ],
      },
      toggle('Proxy'),
      {
        kind: 'choice',
        name: 'AudioLang',
        label: 'GStreamer.AudioLang',
        hint: 'GStreamer.AudioLangHint',
        options: LANGUAGES,
      },
    ],
  },
  {
    name: 'GStreamer.SectionPipeline',
    items: [number('MaxTasks'), number('InactiveMinutes', 1), number('SegmentSeconds', 1), number('SegmentDiff')],
  },
  {
    name: 'GStreamer.SectionAudio',
    items: [number('AACBitrateKbps', 32), number('AACChannels'), number('AACSamplerate')],
  },
  {
    name: 'GStreamer.SectionTranscoding',
    hint: 'GStreamer.TranscodeHint',
    items: [
      number('VideoBitrate', 100),
      ...['TranscodeH264', 'TranscodeH265', 'TranscodeAV1', 'TranscodeVP9', 'TranscodeVP8', 'TranscodeAVI'].map(name =>
        toggle(name, false),
      ),
      toggle('HDRToSDR'),
    ],
  },
  {
    name: 'GStreamer.SectionAdvanced',
    items: [toggle('Subtitles'), toggle('UseGPU'), toggle('HardwareAcceleration'), toggle('X264Ultrafast')],
  },
]

export const GST_TEXTS = GROUPS.flatMap(({ items }) => items.flatMap(({ label, hint = '' }) => [label, hint]))

interface Component {
  found?: boolean
  available?: boolean
  works?: boolean
  error?: string
}

const stateOf = (component?: Component) => {
  if (component?.works) return 'GStreamer.StatusWorks'
  return component?.available || component?.found ? 'GStreamer.StatusAvailable' : 'GStreamer.StatusMissing'
}

const Runtime = () => {
  const { t } = useTranslation()
  const { data } = useQuery({
    queryKey: [...GST_KEY, 'echo'],
    queryFn: () => get<{ gstreamer?: Component; gst_discoverer?: Component }>(urls.gstEcho()),
    retry: false,
  })
  if (!data) return null
  const parts = [
    { name: 'GStreamer.Runtime', component: data.gstreamer },
    { name: 'GStreamer.Discoverer', component: data.gst_discoverer },
  ]
  return (
    <dl className='facts'>
      {parts.map(({ name, component }) => (
        <div key={name}>
          <dt>{t(name)}</dt>
          <dd className={component?.works ? 'good' : 'bad'}>
            {t(stateOf(component))}
            {component?.error && <small>{component.error}</small>}
          </dd>
        </div>
      ))}
    </dl>
  )
}

// Converts films that browsers cannot play. These settings are saved with a button of their own.
export const GStreamer = () => {
  const { t } = useTranslation()
  const client = useQueryClient()
  const { config = {} } = useGstRuntime()
  const [changes, setChanges] = useState<Values>({})
  const [message, setMessage] = useState<{ isGood: boolean; text: string }>()
  const [isBusy, setIsBusy] = useState(false)
  const values = { ...config, ...changes }

  const send = async (body: unknown) => {
    setIsBusy(true)
    setMessage(undefined)
    try {
      await post(urls.gst(), body)
      await client.invalidateQueries({ queryKey: GST_KEY })
      // what was changed meanwhile is not saved yet
      setChanges(now => Object.fromEntries(Object.entries(now).filter(([name, value]) => value !== changes[name])))
      setMessage({ isGood: true, text: t('GStreamer.SettingsSaved') })
    } catch (error) {
      setMessage({ isGood: false, text: `${t('SettingsDialog.SaveError')}${(error as Error).message}` })
    }
    setIsBusy(false)
  }

  return (
    <>
      <Runtime />
      {GROUPS.map(({ name, hint, items }) => (
        <section key={name} aria-label={t(name)}>
          <h3>{t(name)}</h3>
          {hint && <p className='soft'>{t(hint)}</p>}
          {items.map(item => (
            <Setting
              key={item.name}
              item={item}
              isPro
              form={{ values, change: more => setChanges({ ...changes, ...more }) }}
            />
          ))}
        </section>
      ))}
      <div className='row'>
        <button
          type='button'
          className='button button-main'
          disabled={isBusy}
          onClick={() =>
            void send({
              action: 'set',
              config: { ...values, GSTVersion: Math.max(Number(values.GSTVersion) || 0, OLDEST) },
            })
          }
        >
          {t('GStreamer.SaveSettings')}
        </button>
        <button type='button' className='button' disabled={isBusy} onClick={() => void send({ action: 'def' })}>
          {t('SettingsDialog.ResetToDefault')}
        </button>
        {message && (
          <span role='status' className={message.isGood ? 'good' : 'bad'}>
            {message.text}
          </span>
        )}
      </div>
    </>
  )
}
