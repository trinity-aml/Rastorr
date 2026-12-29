import { streamHost } from 'utils/Hosts'
import isEqual from 'lodash/isEqual'
import { humanizeSize, detectStandaloneApp } from 'utils/Utils'
import ptt from 'parse-torrent-title'
import { Button, IconButton } from '@material-ui/core'
import CheckCircleIcon from '@material-ui/icons/CheckCircle'
import RadioButtonUncheckedIcon from '@material-ui/icons/RadioButtonUnchecked'
import CopyToClipboard from 'react-copy-to-clipboard'
import { useTranslation } from 'react-i18next'
import {
  gstreamerHeartbeatUrl,
  gstreamerMasterUrl,
  gstreamerReleaseUrl,
  shouldUseGStreamerPlayer,
  useGStreamerRuntime,
} from 'utils/GStreamer'
import { externalLink, useExternalMediaBase } from 'utils/MediaBase'
import { externalPlayers, fileLink } from 'utils/ExternalPlayers'
import { memo, useState } from 'react'

import MediaInfo, { useHasMediaInfo } from '../../MediaInfo'
import VideoPlayer from '../../VideoPlayer'
import PlayFromHere from './PlayFromHere'
import { TableStyle, ShortTableWrapper, ShortTable } from './style'

// russian episode detection support
ptt.addHandler('episode', /(\d{1,4})[- |. ]серия|серия[- |. ](\d{1,4})/i, {
  type: 'integer',
})
ptt.addHandler('season', /sezon[- |. ](\d{1,3})|(\d{1,3})[- |. ]sezon/i, {
  type: 'integer',
})
ptt.addHandler('season', /сезон[- |. ](\d{1,3})|(\d{1,3})[- |. ]сезон/i, {
  type: 'integer',
})

const Table = memo(
  ({
    playableFileList,
    viewedFileList,
    selectedSeason,
    seasonAmount,
    hash,
    name,
    // what the user wants to see of the list
    query = '',
    isOnlyNotViewed = false,
    markViewed,
  }) => {
    const { t } = useTranslation()
    const [unsupportedPlayers, setUnsupportedPlayers] = useState({})
    const [described, setDescribed] = useState(null)
    const hasMediaInfo = useHasMediaInfo()
    const gstRuntime = useGStreamerRuntime()
    const mediaBase = useExternalMediaBase()
    const preloadBuffer = fileId => fetch(`${streamHost()}?link=${hash}&index=${fileId}&preload`)
    const getFileLink = (path, id) => fileLink(hash, { id, path })
    const getPlayer = (path, id) => {
      const hls = shouldUseGStreamerPlayer(path, gstRuntime)
      return {
        key: `${id}:${hls ? 'gst' : 'stream'}`,
        src: hls ? gstreamerMasterUrl(hash, id) : getFileLink(path, id),
        hls,
        heartbeatSrc: hls ? gstreamerHeartbeatUrl(hash) : '',
        releaseSrc: hls ? gstreamerReleaseUrl(hash) : '',
      }
    }
    const markPlayerUnsupported = key => {
      setUnsupportedPlayers(current => ({ ...current, [key]: true }))
    }
    const fileHasEpisodeText = !!playableFileList?.find(({ path }) => ptt.parse(path).episode)
    const fileHasSeasonText = !!playableFileList?.find(({ path }) => ptt.parse(path).season)
    const fileHasResolutionText = !!playableFileList?.find(({ path }) => ptt.parse(path).resolution)

    // if files in list is more then 1 and no season text detected by ptt.parse, show full name
    const shouldDisplayFullFileName = playableFileList?.length > 1 && !fileHasEpisodeText

    const players = externalPlayers()
    const shouldShowOpenLink = !detectStandaloneApp() || !players.length
    const playerButtons = link =>
      players.map(player => (
        <a key={player.name} style={{ textDecoration: 'none' }} href={player.file(link, mediaBase)}>
          <Button style={{ width: '100%' }} variant='outlined' color='primary' size='small'>
            {player.name}
          </Button>
        </a>
      ))
    // from this file to the last one; there is nothing to go on with after that
    const playFromHere = index =>
      index < playableFileList.length - 1 && (
        <PlayFromHere hash={hash} name={name} files={playableFileList.slice(index)} mediaBase={mediaBase} />
      )

    const mediaInfoButton = (id, path) =>
      hasMediaInfo && (
        <Button onClick={() => setDescribed({ id, path })} variant='outlined' color='primary' size='small'>
          {t('Info')}
        </Button>
      )

    const viewedMark = (id, isViewed) => {
      const label = t(isViewed ? 'MarkNotViewed' : 'MarkViewed')
      return (
        <IconButton
          size='small'
          color='primary'
          title={label}
          aria-label={label}
          onClick={() => markViewed(id, !isViewed)}
        >
          {isViewed ? <CheckCircleIcon /> : <RadioButtonUncheckedIcon />}
        </IconButton>
      )
    }

    if (!playableFileList?.length) return 'No playable files in this torrent'

    const text = query.trim().toLowerCase()
    // `index` is the place in the whole list
    const rows = playableFileList
      .map((file, index) => ({
        ...file,
        ...ptt.parse(file.path),
        index,
        isViewed: Boolean(viewedFileList?.includes(file.id)),
      }))
      .filter(
        ({ path, season, isViewed }) =>
          (text ? path.toLowerCase().includes(text) : season === selectedSeason || !seasonAmount?.length) &&
          !(isOnlyNotViewed && isViewed),
      )

    return !rows.length ? (
      t('NothingFound')
    ) : (
      <>
        {described && (
          <MediaInfo
            hash={hash}
            fileId={described.id}
            title={described.path.split('/').pop()}
            onClose={() => setDescribed(null)}
          />
        )}

        <TableStyle>
          <thead>
            <tr>
              <th style={{ width: '0' }}>{t('Viewed')}</th>
              <th>{t('Name')}</th>
              {fileHasSeasonText && seasonAmount?.length === 1 && <th style={{ width: '0' }}>{t('Season')}</th>}
              {fileHasEpisodeText && <th style={{ width: '0' }}>{t('Episode')}</th>}
              {fileHasResolutionText && <th style={{ width: '0' }}>{t('Resolution')}</th>}
              <th style={{ width: '100px' }}>{t('Size')}</th>
              <th style={{ width: '400px' }}>{t('Actions')}</th>
            </tr>
          </thead>

          <tbody>
            {rows.map(({ id, path, length, index, isViewed, title, resolution, episode, season }) => {
              const link = getFileLink(path, id)
              const player = getPlayer(path, id)
              const playerSupported = !unsupportedPlayers[player.key]
              const fullLink = externalLink(link, mediaBase)

              return (
                <tr key={id} className={isViewed ? 'viewed-file-row' : null}>
                  <td data-label='viewed' className='viewed-cell'>
                    {viewedMark(id, isViewed)}
                  </td>
                  <td data-label='name'>{shouldDisplayFullFileName ? path : title}</td>
                  {fileHasSeasonText && seasonAmount?.length === 1 && <td data-label='season'>{season}</td>}
                  {fileHasEpisodeText && <td data-label='episode'>{episode}</td>}
                  {fileHasResolutionText && <td data-label='resolution'>{resolution}</td>}
                  <td data-label='size'>{humanizeSize(length)}</td>
                  <td>
                    <div className='button-cell'>
                      <Button onClick={() => preloadBuffer(id)} variant='outlined' color='primary' size='small'>
                        {t('Preload')}
                      </Button>
                      {playerButtons(link)}
                      {playerSupported ? (
                        <VideoPlayer
                          title={title}
                          hash={hash}
                          fileId={id}
                          videoSrc={player.src}
                          downloadSrc={link}
                          hls={player.hls}
                          heartbeatSrc={player.heartbeatSrc}
                          releaseSrc={player.releaseSrc}
                          onNotSupported={() => markPlayerUnsupported(player.key)}
                        />
                      ) : (
                        shouldShowOpenLink && (
                          <a style={{ textDecoration: 'none' }} href={link} target='_blank' rel='noreferrer'>
                            <Button style={{ width: '100%' }} variant='outlined' color='primary' size='small'>
                              {t('OpenLink')}
                            </Button>
                          </a>
                        )
                      )}
                      <CopyToClipboard text={fullLink}>
                        <Button variant='outlined' color='primary' size='small'>
                          {t('CopyLink')}
                        </Button>
                      </CopyToClipboard>
                      {playFromHere(index)}
                      {mediaInfoButton(id, path)}
                      {playerSupported && shouldShowOpenLink && (
                        <a style={{ textDecoration: 'none' }} href={link} target='_blank' rel='noreferrer'>
                          <Button style={{ width: '100%' }} variant='outlined' color='primary' size='small'>
                            {t('OpenLink')}
                          </Button>
                        </a>
                      )}
                    </div>
                  </td>
                </tr>
              )
            })}
          </tbody>
        </TableStyle>

        <ShortTableWrapper>
          {rows.map(({ id, path, length, index, isViewed, title, resolution, episode, season }) => {
            const link = getFileLink(path, id)
            const player = getPlayer(path, id)
            const playerSupported = !unsupportedPlayers[player.key]
            const fullLink = externalLink(link, mediaBase)

            return (
              <ShortTable key={id} isViewed={isViewed}>
                <div className='short-table-name'>{shouldDisplayFullFileName ? path : title}</div>
                <div className='short-table-data'>
                  <div className='short-table-field'>
                    <div className='short-table-field-name'>{t('Viewed')}</div>
                    <div className='short-table-field-value'>{viewedMark(id, isViewed)}</div>
                  </div>
                  {fileHasSeasonText && seasonAmount?.length === 1 && (
                    <div className='short-table-field'>
                      <div className='short-table-field-name'>{t('Season')}</div>
                      <div className='short-table-field-value'>{season}</div>
                    </div>
                  )}
                  {fileHasEpisodeText && (
                    <div className='short-table-field'>
                      <div className='short-table-field-name'>{t('Episode')}</div>
                      <div className='short-table-field-value'>{episode}</div>
                    </div>
                  )}
                  {fileHasResolutionText && (
                    <div className='short-table-field'>
                      <div className='short-table-field-name'>{t('Resolution')}</div>
                      <div className='short-table-field-value'>{resolution}</div>
                    </div>
                  )}
                  <div className='short-table-field'>
                    <div className='short-table-field-name'>{t('Size')}</div>
                    <div className='short-table-field-value'>{humanizeSize(length)}</div>
                  </div>
                </div>
                <div className='short-table-buttons'>
                  <Button onClick={() => preloadBuffer(id)} variant='outlined' color='primary' size='small'>
                    {t('Preload')}
                  </Button>

                  {playerButtons(link)}

                  {playerSupported && (
                    <VideoPlayer
                      title={title}
                      hash={hash}
                      fileId={id}
                      videoSrc={player.src}
                      downloadSrc={link}
                      hls={player.hls}
                      heartbeatSrc={player.heartbeatSrc}
                      releaseSrc={player.releaseSrc}
                      onNotSupported={() => markPlayerUnsupported(player.key)}
                    />
                  )}

                  {shouldShowOpenLink && (
                    <a style={{ textDecoration: 'none' }} href={link} target='_blank' rel='noreferrer'>
                      <Button style={{ width: '100%' }} variant='outlined' color='primary' size='small'>
                        {t('OpenLink')}
                      </Button>
                    </a>
                  )}

                  <CopyToClipboard text={fullLink}>
                    <Button variant='outlined' color='primary' size='small'>
                      {t('CopyLink')}
                    </Button>
                  </CopyToClipboard>

                  {playFromHere(index)}
                  {mediaInfoButton(id, path)}
                </div>
              </ShortTable>
            )
          })}
        </ShortTableWrapper>
      </>
    )
  },
  (prev, next) => isEqual(prev, next),
)

export default Table
