import { ChevronDown, Clock3, MicOff } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { type Account, type Call, type Change, type History, callQuery, displayIdentity, explain, request } from '../api'
import { formatDuration, RecordingPlayer } from '../components/RecordingPlayer'
import { CallDiagnostics } from '../components/CallDiagnostics'
import { SavedCallTabs } from '../components/SavedCallTabs'
import { Waveform } from '../components/Waveform'

const statusLabels = {
  joining: 'Joining',
  waiting_for_audio: 'Waiting for audio',
  recording: 'Recording now',
  saving: 'Saving',
  saved: 'Saved',
  no_audio: 'No audio captured',
  failed: 'Failed',
  busy: 'Bot busy',
}
const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
const callLabel = (call: Call) => call.kind === 'group' ? call.groupName || 'Group call' : displayIdentity(call.caller)

type Snapshot = { account: string; active: Call[]; history: History }
type Older = { account: string; headCursor: string | null; history: History }

export function CallHistory({ accounts, error, refreshAccounts, change, visible }: {
  accounts: Account[] | null
  error: string
  refreshAccounts: () => void
  change: Change
  visible: boolean
}) {
  const [account, setAccount] = useState('')
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null)
  const [older, setOlder] = useState<Older | null>(null)
  const [expanded, setExpanded] = useState<string | null>(null)
  const [loadingMore, setLoadingMore] = useState(false)
  const [historyError, setHistoryError] = useState('')
  const [retry, setRetry] = useState(0)
  const pageRequest = useRef<AbortController | null>(null)
  const positions = useRef(new Map<string, number>())
  const observed = change.event === 'open' ||
    (change.event === 'calls.changed' && (!account || !change.accountId || change.accountId === account)) ? change : null

  useEffect(() => {
    if (!visible) return
    const controller = new AbortController()
    const signal = controller.signal
    const query = callQuery(account)
    Promise.all([request<Call[]>('/api/calls/active' + query, { signal }), request<History>('/api/calls' + query, { signal })])
      .then(([active, history]) => { setSnapshot({ account, active, history }); setHistoryError('') })
      .catch(error => { if (!signal.aborted) setHistoryError(explain(error)) })
    return () => controller.abort()
  }, [account, observed, retry, visible])

  useEffect(() => () => pageRequest.current?.abort(), [])

  const current = snapshot?.account === account ? snapshot : null
  const extra = older?.account === account && older.headCursor === current?.history.nextCursor ? older.history : null
  const cursor = extra ? extra.nextCursor : current?.history.nextCursor
  const complete = current?.history.calls ?? []
  const firstPageIds = new Set(complete.map(call => call.id))
  const completed = [...complete, ...(extra?.calls.filter(call => !firstPageIds.has(call.id)) ?? [])]

  async function loadMore() {
    if (!current || !cursor || loadingMore) return
    const controller = new AbortController()
    pageRequest.current = controller
    setLoadingMore(true)
    try {
      const history = await request<History>('/api/calls' + callQuery(account, cursor), { signal: controller.signal })
      setOlder({ account, headCursor: current.history.nextCursor, history: { ...history, calls: [...(extra?.calls ?? []), ...history.calls] } })
      setHistoryError('')
    } catch (error) {
      if (!controller.signal.aborted) setHistoryError(explain(error))
    } finally {
      if (pageRequest.current === controller) setLoadingMore(false)
    }
  }

  function selectAccount(next: string) {
    pageRequest.current?.abort()
    pageRequest.current = null
    setLoadingMore(false)
    setHistoryError('')
    setOlder(null)
    setAccount(next)
  }

  const accountById = new Map(accounts?.map(item => [item.id, item]))
  return (
    <>
      <header className="page-heading"><h1>Call History</h1></header>
      {(error || historyError) && <p className="notice error" role="alert">{error || historyError} <button onClick={() => { if (error) refreshAccounts(); setRetry(value => value + 1) }}>Retry</button></p>}

      <div className="filter">
        <label htmlFor="account-filter">Account</label>
        <select id="account-filter" aria-label="Filter calls by account" value={account} onChange={event => selectAccount(event.target.value)}>
          <option value="">All accounts</option>
          {accounts?.map(item => <option key={item.id} value={item.id}>{item.label}</option>)}
        </select>
      </div>

      {current && current.active.length > 0 && (
        <section className="live-section" aria-label="Active calls">
          <ul className="live-list">
            {current.active.map(call => <LiveCall key={call.id} call={call} account={accountById.get(call.accountId)} visible={visible} />)}
          </ul>
        </section>
      )}

      <section className="panel history" aria-label="Completed calls">
        {completed.length ? (
          <>
            <div className="history-grid table-head" aria-hidden="true">
              <span /><span>Started</span><span>Account</span><span>Caller</span><span>Participant numbers</span><span>Waveform</span><span>Duration</span><span>Status</span>
            </div>
            <ul className="history-list">
              {completed.map(call => <HistoryRow key={call.id} call={call} account={accountById.get(call.accountId)}
                open={expanded === call.id} visible={visible}
                toggle={() => setExpanded(expanded === call.id ? null : call.id)}
                savedPosition={positions.current.get(call.id) ?? 0}
                savePosition={seconds => positions.current.set(call.id, seconds)} />)}
            </ul>
          </>
        ) : (
          <div className="empty">
            <Clock3 size={21} aria-hidden="true" />
            <span>{current ? 'No completed calls' : 'Loading call history…'}</span>
          </div>
        )}
        {cursor && <div className="more"><button className="secondary-button" disabled={loadingMore} onClick={() => void loadMore()}>{loadingMore ? 'Loading…' : 'Load more'}</button></div>}
      </section>
    </>
  )
}

function HistoryRow({ call, account, open, visible, toggle, savedPosition, savePosition }: {
  call: Call
  account?: Account
  open: boolean
  visible: boolean
  toggle: () => void
  savedPosition: number
  savePosition: (seconds: number) => void
}) {
  const row = useRef<HTMLLIElement>(null)
  const [requested, setRequested] = useState(false)
  const [peaks, setPeaks] = useState<number[] | null>(null)
  const [unavailable, setUnavailable] = useState(false)
  const [position, setPosition] = useState(savedPosition)
  const saved = call.status === 'saved'
  const shouldLoad = requested || open

  useEffect(() => {
    if (!saved || !visible || requested || !row.current) return
    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) {
        setRequested(true)
        observer.disconnect()
      }
    })
    observer.observe(row.current)
    return () => observer.disconnect()
  }, [saved, visible, requested])

  useEffect(() => {
    if (!saved || !visible || !shouldLoad || peaks || unavailable) return
    const controller = new AbortController()
    request<number[]>('/api/calls/' + call.id + '/waveform', { signal: controller.signal })
      .then(values => { if (!controller.signal.aborted) setPeaks(values) })
      .catch(() => { if (!controller.signal.aborted) setUnavailable(true) })
    return () => controller.abort()
  }, [call.id, saved, visible, shouldLoad, peaks, unavailable])

  const participants = [...(call.joinedParticipants ?? []), ...(call.participants ?? [])].map(person => person.id)
  if (call.acceptedAt) {
    if (call.kind === 'direct') participants.push(call.caller)
  }
  // The account's own number is shown under the account label, not as a participant.
  const ownNumber = account?.phone.replace(/^\+/, '')
  const numbers = [...new Set(participants.map(id => id.replace(/^\+/, '')))]
    .filter(id => /^\d{5,15}$/.test(id) && id !== ownNumber).map(displayIdentity)
  const descriptionId = 'history-numbers-' + call.id
  const duration = (call.recordingDurationMs ?? 0) / 1000

  return <li ref={row}>
    <button type="button" className="history-grid history-row" aria-expanded={open}
      aria-label={'Details for ' + callLabel(call)} aria-describedby={descriptionId} onClick={toggle}>
      <ChevronDown className="disclosure" size={17} aria-hidden="true" />
      <time dateTime={call.startedAt} className="started">{date.format(new Date(call.startedAt))}</time>
      <span className="by-account">
        {account?.label ?? 'Linked account'}
        {account?.phone && <span className="account-phone">{displayIdentity(ownNumber!)}</span>}
      </span>
      <span className="caller">{callLabel(call)}</span>
      <span className="history-numbers" id={descriptionId}>
        <span className="history-mobile-label">Participant numbers</span>
        {numbers.length > 0 ? numbers.map(number => <span key={number}>{number}</span>) : <span aria-label="Participant numbers unavailable">—</span>}
      </span>
      <span className="history-wave">
        {peaks ? <Waveform peaks={peaks} progress={duration ? position / duration : 0} compact /> : <span aria-hidden="true">—</span>}
      </span>
      <span className="tabular time">{formatDuration(call.durationMs)}</span>
      <span className="history-status"><Status call={call} /></span>
    </button>
    {saved ? <div className="history-detail" hidden={!open}>
      {open && (
        <RecordingPlayer call={call} visible={visible} savedPosition={position} peaks={peaks}
          savePosition={seconds => { setPosition(seconds); savePosition(seconds) }} />
      )}
      <SavedCallTabs call={call} open={open} visible={visible} />
    </div> : open && <div className="history-detail">
      {call.status !== 'no_audio' && <p className="secondary">No recording available.</p>}
      <CallDiagnostics call={call} visible={visible} />
    </div>}
  </li>
}

function Status({ call }: { call: Call }) {
  return <span className={'status ' + call.status}>{statusLabels[call.status]}</span>
}

function LiveCall({ call, account, visible }: { call: Call; account?: Account; visible: boolean }) {
  const [time, setTime] = useState(Date.now)
  const accepted = call.acceptedAt
  useEffect(() => {
    if (!accepted || call.endedAt) return
    const timer = window.setInterval(() => setTime(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [accepted, call.endedAt])
  const elapsed = accepted ? Math.max(0, (call.endedAt ? Date.parse(call.endedAt) : time) - Date.parse(accepted)) : null
  const completeRoster = call.participants != null && call.participantsComplete !== false
  const participants = (call.participants ?? []).map(person => person.id)
  if (!completeRoster) {
    participants.push(call.caller)
    if (account?.phone) participants.push(account.phone)
  }
  const identities = [...new Set(participants.map(id => id.replace(/^\+/, '')))]
  return (
    <li className="live-row">
      <div className="live-line">
        <div>
          <div className="live-title">
            <strong><span className={'live-dot ' + call.status} />Live call</strong>
            <span>{call.kind === 'group' ? callLabel(call) : 'Direct call'}</span>
            {completeRoster && <span>{identities.length} participants</span>}
          </div>
          <div className="live-details">
            <span>{account?.label ?? 'Linked account'}</span>
            <Status call={call} />
            {call.muted && <span className="muted"><MicOff size={15} aria-hidden="true" />Bot muted</span>}
          </div>
        </div>
        <IncomingLevel id={call.id} visible={visible && Boolean(accepted) && !call.endedAt} />
        <span className="tabular elapsed" aria-label="Elapsed time" aria-live="off">{formatDuration(elapsed)}</span>
      </div>
      <div className="live-participants">
        <strong>Participants</strong>
        <ul aria-label="Participant phone numbers">
          {identities.map(id => <li key={id}>{/^\d{5,15}$/.test(id) ? displayIdentity(id) : 'Number unavailable'}</li>)}
        </ul>
      </div>
    </li>
  )
}

function IncomingLevel({ id, visible }: { id: string; visible: boolean }) {
  const [level, setLevel] = useState<number | null>(null)
  useEffect(() => {
    if (!visible) return
    const controller = new AbortController()
    let timer: number | undefined
    async function refresh() {
      try {
        const { peakDbfs } = await request<{ peakDbfs: number | null }>('/api/calls/' + id + '/level', { signal: controller.signal })
        if (!controller.signal.aborted) setLevel(peakDbfs)
      } catch {
        if (!controller.signal.aborted) setLevel(null)
      }
      if (!controller.signal.aborted) timer = window.setTimeout(refresh, 250)
    }
    void refresh()
    return () => { controller.abort(); window.clearTimeout(timer) }
  }, [id, visible])
  const current = visible ? level : null
  const segments = 18
  const lit = current == null ? 0 : Math.max(1, Math.min(segments, Math.round((current + 60) / 60 * segments)))
  return <div className="incoming-level">
    <span>Incoming audio</span>
    <span className="meter-segments" aria-hidden="true">
      {Array.from({ length: segments }, (_, index) => <i key={index} className={index < lit ? 'lit' : ''} />)}
    </span>
    <span className="tabular level-reading" aria-live="off">{current == null ? 'No signal' : Math.round(current) + ' dBFS'}</span>
  </div>
}


