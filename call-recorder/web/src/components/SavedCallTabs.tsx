import { FileAudio } from 'lucide-react'
import { type KeyboardEvent, useEffect, useRef, useState } from 'react'
import { type Call, explain, request } from '../api'
import { CallDiagnostics } from './CallDiagnostics'

const tabs = [
  { key: 'diagnostics', label: 'Call diagnostics' },
  { key: 'transcribe', label: 'Transcribe' },
] as const
type Tab = typeof tabs[number]['key']
type Transcript = { state: 'checking' | 'idle' | 'pending' } | { state: 'ready' | 'failed' | 'lookupFailed'; text: string }

export function SavedCallTabs({ call, open, visible }: { call: Call; open: boolean; visible: boolean }) {
  const [tab, setTab] = useState<Tab>('diagnostics')
  const [transcript, setTranscript] = useState<Transcript>({ state: 'checking' })
  const tabList = useRef<HTMLDivElement>(null)
  const tabId = (key: Tab) => `${call.id}-${key}-tab`
  const panelId = (key: Tab) => `${call.id}-${key}-panel`
  const transcriptUrl = `/api/calls/${call.id}/transcript`

  useEffect(() => {
    if (!open || !visible || tab !== 'transcribe') {
      if (transcript.state === 'idle') setTranscript({ state: 'checking' })
      return
    }
    if (transcript.state !== 'checking') return
    const controller = new AbortController()
    request<{ text: string } | null>(transcriptUrl, { signal: controller.signal })
      .then(result => {
        if (!controller.signal.aborted) setTranscript(result ? { state: 'ready', text: result.text.trim() } : { state: 'idle' })
      })
      .catch(error => {
        if (!controller.signal.aborted) setTranscript({ state: 'lookupFailed', text: explain(error) })
      })
    return () => controller.abort()
  }, [open, visible, tab, transcript.state, transcriptUrl])

  function moveTab(event: KeyboardEvent<HTMLButtonElement>, current: Tab) {
    let next: Tab
    switch (event.key) {
      case 'ArrowLeft':
      case 'ArrowRight': next = current === 'diagnostics' ? 'transcribe' : 'diagnostics'; break
      case 'Home': next = 'diagnostics'; break
      case 'End': next = 'transcribe'; break
      default: return
    }
    event.preventDefault()
    setTab(next)
    tabList.current?.querySelector<HTMLButtonElement>(`[data-tab="${next}"]`)?.focus()
  }

  async function generate() {
    if (transcript.state !== 'idle' && transcript.state !== 'failed') return
    setTranscript({ state: 'pending' })
    try {
      const { text } = await request<{ text: string }>(transcriptUrl, { method: 'POST' })
      setTranscript({ state: 'ready', text: text.trim() })
    } catch (error) {
      setTranscript({ state: 'failed', text: explain(error) })
    }
  }

  if (!open) return null

  return <div className="saved-call-tabs">
    <div ref={tabList} className="call-tabs" role="tablist" aria-label="Saved call details">
      {tabs.map(({ key, label }) => <button key={key} type="button" role="tab" id={tabId(key)} data-tab={key}
        aria-selected={tab === key} aria-controls={panelId(key)} tabIndex={tab === key ? 0 : -1}
        onKeyDown={event => moveTab(event, key)} onClick={() => setTab(key)}>{label}</button>)}
    </div>
    <div role="tabpanel" id={panelId('diagnostics')} aria-labelledby={tabId('diagnostics')} tabIndex={0} hidden={tab !== 'diagnostics'}>
      <CallDiagnostics call={call} visible={visible} tabbed />
    </div>
    <div role="tabpanel" id={panelId('transcribe')} aria-labelledby={tabId('transcribe')} tabIndex={0} hidden={tab !== 'transcribe'}>
      <section className="transcript-card">
        <span className="transcript-icon"><FileAudio size={22} aria-hidden="true" /></span>
        <div className="transcript-summary">
          <h2>Call transcript</h2>
          {(transcript.state === 'idle' || transcript.state === 'pending' || transcript.state === 'failed') &&
            <p className="secondary">Generate a transcript from this call’s audio.</p>}
        </div>
        {transcript.state === 'checking' && <p className="secondary" role="status">Checking for a saved transcript…</p>}
        {transcript.state === 'lookupFailed' && <button type="button" className="secondary-button" onClick={() => setTranscript({ state: 'checking' })}>Retry loading transcript</button>}
        {(transcript.state === 'idle' || transcript.state === 'pending' || transcript.state === 'failed') && <div className="transcript-action">
          <button type="button" className="primary" disabled={transcript.state === 'pending'}
            aria-describedby={`${call.id}-transcript-disclosure`} onClick={() => void generate()}>
            {transcript.state === 'pending' ? 'Generating transcript…' : 'Generate transcript'}
          </button>
          <p id={`${call.id}-transcript-disclosure`} className="secondary">Audio is sent to OpenRouter for transcription.</p>
        </div>}
        <div className="transcript-result">
          <div aria-live="polite">
            {transcript.state === 'ready' && <p className="transcript-text">{transcript.text || 'No speech was detected in this recording.'}</p>}
          </div>
          {(transcript.state === 'failed' || transcript.state === 'lookupFailed') && <p className="error" role="alert">{transcript.text}</p>}
        </div>
      </section>
    </div>
  </div>
}
