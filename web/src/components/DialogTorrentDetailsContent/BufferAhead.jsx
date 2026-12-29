import { useTranslation } from 'react-i18next'
import styled from 'styled-components'
import bufferAhead from 'utils/bufferAhead'
import { shortTime } from 'utils/time'
import { humanizeSize } from 'utils/Utils'

const Wrapper = styled.div`
  margin-top: 15px;
  color: ${({ theme }) => theme.dialogTorrentDetailsContent.titleFontColor};
`

const Track = styled.div`
  height: 8px;
  margin-top: 5px;
  border-radius: 4px;
  overflow: hidden;
  background: ${({ theme }) => theme.speedChart.trackColor};

  div {
    height: 100%;
    border-radius: 4px;
    background: ${({ theme }) => theme.speedChart.meterColor};
    transition: width 0.3s;
  }
`

// How long a film can go on if the download stops. `bitRate` is 0 if it is not known.
export default function BufferAhead({ cache, bitRate }) {
  const { t } = useTranslation()
  const ahead = bufferAhead(cache, bitRate)
  if (!ahead) return null

  const { loaded, wanted, seconds } = ahead
  const percentage = Math.round((loaded / wanted) * 100)
  const text = [humanizeSize(loaded) || `0 ${t('B')}`, seconds !== null && `≈ ${shortTime(seconds)}`]
    .filter(Boolean)
    .join(' · ')

  return (
    <Wrapper>
      {t('BufferAhead')}: <strong>{text}</strong>
      <Track
        role='progressbar'
        aria-label={t('BufferAhead')}
        aria-valuenow={percentage}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuetext={text}
      >
        <div style={{ width: `${percentage}%` }} />
      </Track>
    </Wrapper>
  )
}
