import {
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControl,
  InputLabel,
  MenuItem,
  Select,
  TextField,
  useMediaQuery,
} from '@material-ui/core'
import ListItem from '@material-ui/core/ListItem'
import ListItemIcon from '@material-ui/core/ListItemIcon'
import ListItemText from '@material-ui/core/ListItemText'
import SubjectIcon from '@material-ui/icons/Subject'
import { useEffect, useRef, useState } from 'react'
import axios from 'axios'
import { useQuery } from 'react-query'
import { useTranslation } from 'react-i18next'
import { logsHost } from 'utils/Hosts'

const LEVELS = ['debug', 'info', 'warn', 'error']
const COLORS = { error: '#e57373', warn: '#ffb74d', debug: '#9e9e9e' }

const fetchLogs = async ({ queryKey: [, params] }) => {
  const { data } = await axios.get(logsHost(), { params })
  return data
}

const Choice = ({ id, label, value, onChange, children }) => (
  <FormControl variant='outlined' size='small' style={{ minWidth: 130 }}>
    <InputLabel id={id}>{label}</InputLabel>
    <Select labelId={id} label={label} value={value} onChange={event => onChange(event.target.value)}>
      {children}
    </Select>
  </FormControl>
)

export default function Logs({ isOffline, isLoading }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const [level, setLevel] = useState('debug')
  const [part, setPart] = useState('')
  const [text, setText] = useState('')
  const [failure, setFailure] = useState('')
  const fullScreen = useMediaQuery('@media (max-width:930px)')
  const linesRef = useRef(null)
  // Whether the newest line is in view: then it stays there when lines are added
  const isAtEndRef = useRef(true)

  const { data, refetch } = useQuery(['logs', { level, sub: part, q: text, limit: 500 }], fetchLogs, {
    enabled: open,
    refetchInterval: open ? 2000 : false,
    keepPreviousData: true,
    retry: 1,
  })
  const entries = data?.entries || []
  const newest = entries[entries.length - 1]?.time

  useEffect(() => {
    const lines = linesRef.current
    if (lines && isAtEndRef.current) lines.scrollTop = lines.scrollHeight
  }, [newest, entries.length])

  const show = () => {
    isAtEndRef.current = true
    setFailure('')
    setOpen(true)
  }
  const onScroll = ({ currentTarget: { scrollTop, scrollHeight, clientHeight } }) => {
    isAtEndRef.current = scrollHeight - scrollTop - clientHeight < 30
  }
  const changeServerLevel = value => {
    setFailure('')
    axios
      .post(`${logsHost()}/level`, { level: value })
      .then(() => refetch())
      .catch(error => setFailure(error.response?.data?.error || t('Error')))
  }
  const levels = LEVELS.map(name => (
    <MenuItem key={name} value={name}>
      {name}
    </MenuItem>
  ))

  return (
    <>
      <ListItem disabled={isOffline || isLoading} button key={t('Logs.Title')} onClick={show}>
        <ListItemIcon>
          <SubjectIcon />
        </ListItemIcon>
        <ListItemText primary={t('Logs.Title')} />
      </ListItem>

      <Dialog open={open} onClose={() => setOpen(false)} fullScreen={fullScreen} maxWidth='lg' fullWidth>
        <DialogTitle>{t('Logs.Title')}</DialogTitle>
        <DialogContent dividers style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 12 }}>
            <Choice id='logs-shown' label={t('Logs.Show')} value={level} onChange={setLevel}>
              {levels}
            </Choice>
            <Choice id='logs-part' label={t('Logs.Part')} value={part} onChange={setPart}>
              <MenuItem value=''>{t('All')}</MenuItem>
              {Array.from(new Set([...(data?.subsystems || []), part]))
                .filter(Boolean)
                .map(name => (
                  <MenuItem key={name} value={name}>
                    {name}
                  </MenuItem>
                ))}
            </Choice>
            <TextField
              label={t('Logs.Search')}
              value={text}
              onChange={event => setText(event.target.value)}
              variant='outlined'
              size='small'
              style={{ flex: '1 1 160px' }}
            />
            {data && (
              <Choice id='logs-written' label={t('Logs.Write')} value={data.level} onChange={changeServerLevel}>
                {levels}
                <MenuItem value='none'>{t('Logs.Nothing')}</MenuItem>
              </Choice>
            )}
          </div>
          <div style={{ fontSize: 12, opacity: 0.6 }}>{t('Logs.WriteHint')}</div>
          {failure && (
            <div role='alert' style={{ color: COLORS.error }}>
              {failure}
            </div>
          )}
          <pre
            ref={linesRef}
            onScroll={onScroll}
            style={{
              flex: 1,
              height: fullScreen ? undefined : '55vh',
              minHeight: 200,
              margin: 0,
              overflow: 'auto',
              fontSize: 12,
              background: 'rgba(127,127,127,0.1)',
              padding: 12,
              borderRadius: 8,
              whiteSpace: 'pre-wrap',
              wordBreak: 'break-word',
            }}
          >
            {data && !entries.length && t('Logs.Empty')}
            {entries.map((entry, index) => (
              // eslint-disable-next-line react/no-array-index-key
              <div key={`${entry.time}:${index}`} style={{ color: COLORS[entry.level] }}>
                {entry.line}
              </div>
            ))}
          </pre>
        </DialogContent>
        <DialogActions>
          <Button component='a' href={`${logsHost()}/download`} color='primary' variant='outlined'>
            {t('Download')}
          </Button>
          <Button onClick={() => setOpen(false)} color='primary' variant='contained'>
            {t('Close')}
          </Button>
        </DialogActions>
      </Dialog>
    </>
  )
}
