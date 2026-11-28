import { ChevronDown, Link2, Phone, Plus, RotateCw, X } from 'lucide-react'
import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { type Account, type Change, type Pairing, displayIdentity, explain, request } from '../api'

const connectionLabels = {
  connected: 'Connected',
  connecting: 'Connecting',
  disconnected: 'Disconnected',
  reconnecting: 'WhatsApp reconnecting',
}
const pairingLabels = {
  starting: 'Getting a QR code',
  waiting_for_scan: 'Waiting for scan',
  qr_expired: 'QR expired',
  connected: 'Connected',
  cancelled: 'Pairing cancelled',
  failed: 'Pairing failed',
}

type Props = {
  accounts: Account[] | null
  error: string
  refresh: () => void
  change: Change
}

export function LinkedAccounts({ accounts, error, refresh, change }: Props) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <header className="page-heading">
        <h1>Linked Accounts</h1>
        <button className="primary" onClick={() => setOpen(true)} disabled={open}>
          <Plus aria-hidden="true" size={18} />Link account
        </button>
      </header>
      {error && <p className="notice error" role="alert">{error} <button onClick={refresh}>Retry</button></p>}
      {accounts && accounts.length > 0 ? (
        <ul className="panel account-list">
          {accounts.map(account => <AccountRow key={account.id} account={account} refresh={refresh} />)}
        </ul>
      ) : !error && (
        <div className="panel empty">{accounts ? 'Link a WhatsApp account to configure recording.' : 'Loading accounts…'}</div>
      )}
      {open && <PairingPanel change={change} close={() => setOpen(false)} refresh={refresh} />}
    </>
  )
}

type SettingsChange = 'toggle' | 'allowlist' | 'allow-all'

function AccountRow({ account, refresh }: { account: Account; refresh: () => void }) {
  const [settings, setSettings] = useState(false)
  const [draft, setDraft] = useState<string | null>(null)
  const [pending, setPending] = useState<SettingsChange | 'retry' | null>(null)
  const [confirmed, setConfirmed] = useState<Account | null>(null)
  const [failure, setFailure] = useState<{ scope: typeof pending; message: string } | null>(null)
  const [optimistic, setOptimistic] = useState<boolean | null>(null)
  const last = confirmed ?? account
  useEffect(() => setConfirmed(null), [account])

  async function patch(body: Partial<Account>, scope: SettingsChange) {
    if (scope === 'toggle') setOptimistic(body.recordingEnabled ?? null)
    setPending(scope)
    setFailure(null)
    try {
      const updated = await request<Account>('/api/accounts/' + account.id, { method: 'PATCH', body: JSON.stringify(body) })
      setConfirmed(updated)
      if (scope === 'allowlist') setDraft(null)
      refresh()
    } catch (error) {
      setFailure({ scope, message: explain(error) })
    } finally {
      setOptimistic(null)
      setPending(null)
    }
  }

  async function retry() {
    setPending('retry')
    setFailure(null)
    try {
      await request('/api/accounts/' + account.id + '/reconnect', { method: 'POST' })
      refresh()
    } catch (error) {
      setFailure({ scope: 'retry', message: explain(error) })
    } finally {
      setPending(null)
    }
  }

  const enabled = optimistic ?? last.recordingEnabled
  return (
    <li>
      <div className="account-row">
        <div className="account-identity">
          <span className="account-mark"><Phone size={19} aria-hidden="true" /></span>
          <div><strong>{account.label}</strong><span className="secondary">{displayIdentity(account.phone)}</span></div>
        </div>
        <span className={'connection ' + account.connectionState}><span className="dot" />{connectionLabels[account.connectionState]}</span>
        <div className="record-setting">
          <button
            type="button" className="switch-button" role="switch" aria-checked={enabled}
            aria-label={'Recording bot for ' + account.label} disabled={pending !== null}
            onClick={() => void patch({ recordingEnabled: !enabled }, 'toggle')}
          >
            Recording bot <span className="track" aria-hidden="true"><span /></span>
          </button>
          {failure?.scope === 'toggle' && <span className="inline-error" role="alert">{failure.message}</span>}
        </div>
        <button className="icon-button disclosure" aria-expanded={settings} aria-label={'Settings for ' + account.label}
          onClick={() => setSettings(value => !value)}>
          <ChevronDown size={18} aria-hidden="true" />
        </button>
      </div>
      {settings && (
        <div className="account-settings">
          <form onSubmit={event => {
            event.preventDefault()
            if (last.allowAllNumbers) return
            const value = draft ?? last.allowedCallers.join('\n')
            void patch({ allowedCallers: value.split(/[\n,]+/).map(entry => entry.trim()).filter(Boolean) }, 'allowlist')
          }}>
            <div>
              <button
                type="button" className="switch-button" role="switch" aria-checked={last.allowAllNumbers}
                disabled={pending !== null}
                onClick={() => void patch({ allowAllNumbers: !last.allowAllNumbers }, 'allow-all')}
              >
                Allow all numbers <span className="track" aria-hidden="true"><span /></span>
              </button>
              {failure?.scope === 'allow-all' && <p className="inline-error" role="alert">{failure.message}</p>}
            </div>
            <label htmlFor={'callers-' + account.id}>Allowed callers</label>
            <textarea id={'callers-' + account.id} rows={3} value={draft ?? last.allowedCallers.join('\n')}
              disabled={last.allowAllNumbers || pending !== null}
              placeholder="+15550100999 or 12345@lid" onChange={event => setDraft(event.target.value)} />
            <p className="field-help">{last.allowAllNumbers ? 'Any number can call when Recording bot is on.' : 'Enter one phone number or WhatsApp LID per line.'}</p>
            <button className="secondary-button" disabled={pending !== null || draft === null || last.allowAllNumbers}>Save allowlist</button>
            {failure?.scope === 'allowlist' && <p className="inline-error" role="alert">{failure.message}</p>}
          </form>
          <div>
            <button className="secondary-button" onClick={() => void retry()} disabled={pending !== null}>
              <RotateCw size={16} aria-hidden="true" />Retry connection
            </button>
            {failure?.scope === 'retry' && <p className="inline-error" role="alert">{failure.message}</p>}
          </div>
        </div>
      )}
    </li>
  )
}

function PairingPanel({ change, close, refresh }: { change: Change; close: () => void; refresh: () => void }) {
  const [label, setLabel] = useState('')
  const [pairing, setPairing] = useState<Pairing | null>(null)
  const [error, setError] = useState('')
  const [pending, setPending] = useState(false)
  const [tick, setTick] = useState(0)
  const id = pairing?.id
  const state = pairing?.state
  const expires = pairing?.expiresAt
  const relevant = change.event === 'open' || (change.event === 'pairing.changed' && change.id === id) ? change : null

  useEffect(() => {
    if (!id || state === 'connected' || state === 'failed' || state === 'cancelled') return
    const controller = new AbortController()
    request<Pairing>('/api/pairings/' + id, { signal: controller.signal })
      .then(value => { setPairing(value); setError('') })
      .catch(error => { if (!controller.signal.aborted) setError(explain(error)) })
    return () => controller.abort()
  }, [id, state, tick, relevant])

  useEffect(() => {
    if (!expires || state !== 'waiting_for_scan') return
    const delay = Math.max(80, new Date(expires).getTime() - Date.now() + 150)
    const timer = window.setTimeout(() => setTick(count => count + 1), delay)
    return () => window.clearTimeout(timer)
  }, [expires, state, tick])

  useEffect(() => {
    if (state === 'connected') {
      refresh()
      close()
    }
  }, [state, close, refresh])

  async function start(event: FormEvent) {
    event.preventDefault()
    setError('')
    setPending(true)
    try {
      setPairing(await request<Pairing>('/api/pairings', { method: 'POST', body: JSON.stringify({ label }) }))
    } catch (error) {
      setError(explain(error))
    } finally {
      setPending(false)
    }
  }

  async function cancel() {
    if (!id || state === 'failed' || state === 'cancelled' || state === 'connected') {
      close()
      return
    }
    setPending(true)
    try {
      await request('/api/pairings/' + id, { method: 'DELETE' })
      close()
    } catch (error) {
      setError(explain(error))
      setTick(count => count + 1)
    } finally {
      setPending(false)
    }
  }

  return (
    <section className="panel pairing" aria-labelledby="pairing-heading">
      <button className="icon-button close" aria-label="Close pairing" onClick={() => void cancel()} disabled={pending}><X size={18} aria-hidden="true" /></button>
      <h2 id="pairing-heading">Link a WhatsApp account</h2>
      {!pairing || state === 'failed' || state === 'cancelled' ? (
        <form className="pairing-form" onSubmit={start}>
          <label htmlFor="account-label">Account label</label>
          <input id="account-label" value={label} onChange={event => setLabel(event.target.value)} autoFocus maxLength={80} required />
          <button className="primary" disabled={pending || !label.trim()}>
            <Link2 size={17} aria-hidden="true" />{pending ? 'Starting…' : 'Generate QR'}
          </button>
        </form>
      ) : (
        <>
          <p className="pairing-help">WhatsApp → Linked devices → Link a device</p>
          {state === 'waiting_for_scan' && <img className="qr" src={'/api/pairings/' + id + '/qr?revision=' + pairing.qrRevision}
            alt="WhatsApp pairing QR code" width={208} height={208} />}
          <p className="pairing-state" role="status"><span className="dot" />{pairingLabels[pairing.state]}</p>
        </>
      )}
      {(error || pairing?.message) && <p className="inline-error" role="alert">{error || pairing?.message}</p>}
    </section>
  )
}

