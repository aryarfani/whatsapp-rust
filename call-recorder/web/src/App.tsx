import { AudioLines, History, Link2, Settings as SettingsIcon } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'
import type { MouseEvent } from 'react'
import { type Account, type Change, explain, request } from './api'
import { CallHistory } from './pages/CallHistory'
import { LinkedAccounts } from './pages/LinkedAccounts'
import { Settings } from './pages/Settings'

const paths = [
  { url: '/', label: 'Linked Accounts', icon: Link2 },
  { url: '/history', label: 'Call History', icon: History },
  { url: '/settings', label: 'Settings', icon: SettingsIcon },
] as const

function currentPath() {
  return paths.find(({ url }) => url === location.pathname)?.url ?? '/'
}

export function App() {
  const [path, setPath] = useState(currentPath)
  const [accounts, setAccounts] = useState<Account[] | null>(null)
  const [accountsError, setAccountsError] = useState('')
  const [accountRevision, setAccountRevision] = useState(0)
  const [callChange, setCallChange] = useState<Change>({ event: 'open' })
  const [pairingChange, setPairingChange] = useState<Change>({ event: 'open' })
  const [reconnecting, setReconnecting] = useState(false)
  const refreshAccounts = useCallback(() => setAccountRevision(value => value + 1), [])

  useEffect(() => {
    const pop = () => setPath(currentPath())
    window.addEventListener('popstate', pop)
    return () => window.removeEventListener('popstate', pop)
  }, [])

  useEffect(() => {
    const controller = new AbortController()
    request<Account[]>('/api/accounts', { signal: controller.signal })
      .then(value => { setAccounts(value); setAccountsError('') })
      .catch(error => { if (!controller.signal.aborted) setAccountsError(explain(error)) })
    return () => controller.abort()
  }, [accountRevision])

  useEffect(() => {
    const source = new EventSource('/api/events')
    source.onopen = () => {
      setReconnecting(false)
      refreshAccounts()
      setCallChange({ event: 'open' })
      setPairingChange({ event: 'open' })
    }
    source.onerror = () => setReconnecting(true)
    const forward = (event: Event) => {
      if (event.type === 'accounts.changed') {
        refreshAccounts()
        return
      }
      const data = JSON.parse((event as MessageEvent<string>).data) as Omit<Change, 'event'>
      const change = { ...data, event: event.type }
      if (event.type === 'calls.changed') setCallChange(change)
      else setPairingChange(change)
    }
    const types = ['accounts.changed', 'calls.changed', 'pairing.changed']
    types.forEach(type => source.addEventListener(type, forward))
    return () => source.close()
  }, [refreshAccounts])

  function navigate(event: MouseEvent<HTMLAnchorElement>, target: typeof path) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
    event.preventDefault()
    if (target === path) return
    history.pushState(null, '', target)
    setPath(target)
  }

  return (
    <div className="shell">
      <aside className="sidebar">
        <div className="brand"><AudioLines aria-hidden="true" size={27} strokeWidth={2.5} />Call Recorder</div>
        <nav aria-label="Dashboard">
          {paths.map(({ url, label, icon: Icon }) => (
            <a key={url} href={url} aria-current={url === path ? 'page' : undefined} onClick={event => navigate(event, url)}>
              <Icon aria-hidden="true" size={19} />{label}
            </a>
          ))}
        </nav>
      </aside>
      <main>
        {reconnecting && <p className="connection-banner" role="status"><span className="dot" />Dashboard reconnecting</p>}
        <div hidden={path !== '/'}>
          <LinkedAccounts accounts={accounts} error={accountsError} refresh={refreshAccounts} change={pairingChange} />
        </div>
        <div hidden={path !== '/history'}>
          <CallHistory accounts={accounts} error={accountsError} refreshAccounts={refreshAccounts} change={callChange} visible={path === '/history'} />
        </div>
        {path === '/settings' && <Settings />}
      </main>
    </div>
  )
}

