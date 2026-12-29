import axios from 'axios'
import { playlistTorrHost, torrentsHost } from 'utils/Hosts'
import { removeAllViewed } from 'utils/viewed'
import { CopyToClipboard } from 'react-copy-to-clipboard'
import { Button } from '@material-ui/core'
import ptt from 'parse-torrent-title'
import { useTranslation } from 'react-i18next'

import { SmallLabel, MainSectionButtonGroup } from './style'
import { SectionSubName } from '../style'

export default function TorrentFunctions({ hash, viewedFileList, playableFileList, name, title }) {
  const { t } = useTranslation()
  // a playlist begins there as well, see `fromlast`
  const latestViewedFile = playableFileList?.filter(({ id }) => viewedFileList?.includes(id)).pop()?.path
  const isOnlyOnePlayableFile = playableFileList?.length === 1
  const { season, episode } = ptt.parse(latestViewedFile || '')
  const latestName = latestViewedFile?.split('/').pop()
  const dropTorrent = () => axios.post(torrentsHost(), { action: 'drop', hash })
  const fullPlaylistLink = `${playlistTorrHost()}/${encodeURIComponent(name || title || 'file')}.m3u?link=${hash}&m3u`
  const partialPlaylistLink = `${fullPlaylistLink}&fromlast`
  const magnet = `magnet:?xt=urn:btih:${hash}&dn=${encodeURIComponent(name || title)}`

  return (
    <>
      {!isOnlyOnePlayableFile && latestViewedFile && (
        <>
          <SmallLabel>{t('DownloadPlaylist')}</SmallLabel>
          <SectionSubName mb={10}>
            {t('LatestFilePlayed')}{' '}
            <strong>
              {ptt.parse(latestName).title || latestName}.{season && ` ${t('Season')}: ${season}.`}
              {episode && ` ${t('Episode')}: ${episode}.`}
            </strong>
          </SectionSubName>

          <MainSectionButtonGroup>
            <a style={{ textDecoration: 'none' }} href={fullPlaylistLink}>
              <Button style={{ width: '100%' }} variant='contained' color='primary' size='large'>
                {t('Full')}
              </Button>
            </a>

            <a style={{ textDecoration: 'none' }} href={partialPlaylistLink}>
              <Button style={{ width: '100%' }} variant='contained' color='primary' size='large'>
                {t('FromLatestFile')}
              </Button>
            </a>
          </MainSectionButtonGroup>
        </>
      )}
      <SmallLabel mb={10}>{t('TorrentState')}</SmallLabel>
      <MainSectionButtonGroup>
        <Button onClick={() => removeAllViewed(hash)} variant='contained' color='primary' size='large'>
          {t('RemoveViews')}
        </Button>
        <Button onClick={() => dropTorrent()} variant='contained' color='primary' size='large'>
          {t('DropTorrent')}
        </Button>
      </MainSectionButtonGroup>
      <SmallLabel mb={10}>{t('Info')}</SmallLabel>
      <MainSectionButtonGroup>
        {(isOnlyOnePlayableFile || !latestViewedFile) && (
          <a style={{ textDecoration: 'none' }} href={fullPlaylistLink}>
            <Button style={{ width: '100%' }} variant='contained' color='primary' size='large'>
              {t('DownloadPlaylist')}
            </Button>
          </a>
        )}
        <CopyToClipboard text={magnet}>
          <Button variant='contained' color='primary' size='large'>
            {t('CopyHash')}
          </Button>
        </CopyToClipboard>
      </MainSectionButtonGroup>
    </>
  )
}
