import { CheckCircle2 } from 'lucide-react'
import { type FormEvent, useEffect, useState } from 'react'
import { explain, request } from '../api'

type TranscriptionSettings = { keyConfigured: boolean; model: string }
type Feedback = { error: boolean; message: string }

const transcriptionUrl = '/api/settings/transcription'

export function Settings() {
  return <div className="settings-page">
    <div className="page-heading"><h1>Settings</h1></div>
    <Transcription />
    <DashboardPassword />
  </div>
}

function Transcription() {
  const [settings, setSettings] = useState<TranscriptionSettings | null>(null)
  const [model, setModel] = useState('')
  const [key, setKey] = useState('')
  const [saving, setSaving] = useState(false)
  const [feedback, setFeedback] = useState<Feedback | null>(null)

  useEffect(() => {
    const controller = new AbortController()
    request<TranscriptionSettings>(transcriptionUrl, { signal: controller.signal })
      .then(value => {
        if (controller.signal.aborted) return
        setSettings(value)
        setModel(value.model)
      })
      .catch(error => {
        if (!controller.signal.aborted) setFeedback({ error: true, message: explain(error) })
      })
    return () => controller.abort()
  }, [])

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!settings || saving) return
    setSaving(true)
    setFeedback(null)
    try {
      const value = await request<TranscriptionSettings>(transcriptionUrl, {
        method: 'PUT', body: JSON.stringify({ model: model.trim(), apiKey: key.trim() || undefined }),
      })
      setSettings(value)
      setModel(value.model)
      setKey('')
      setFeedback({ error: false, message: 'Transcription settings saved.' })
    } catch (error) {
      setFeedback({ error: true, message: explain(error) })
    } finally {
      setSaving(false)
    }
  }

  return <form className="panel settings-panel" aria-labelledby="transcription-heading" onSubmit={save}>
    <header>
      <h2 id="transcription-heading">Transcription</h2>
      <p className="secondary">Configure OpenRouter for call transcripts.</p>
    </header>
    <div className="settings-row">
      <div>
        <label htmlFor="openrouter-key">OpenRouter API key</label>
        <p id="openrouter-key-help" className="field-help">Leave blank to keep the current key.</p>
      </div>
      <div className="settings-control">
        <input id="openrouter-key" type="password" autoComplete="off" maxLength={512}
          placeholder="Enter a new API key" aria-describedby="openrouter-key-help openrouter-key-status"
          value={key} onChange={event => setKey(event.target.value)} disabled={!settings || saving} />
        <p id="openrouter-key-status" className="settings-key-status field-help">
          {settings?.keyConfigured && <CheckCircle2 size={15} aria-hidden="true" />}
          {settings ? (settings.keyConfigured ? 'Key configured' : 'No key configured') : feedback ? 'Key status unavailable' : 'Checking key status…'}
        </p>
      </div>
    </div>
    <div className="settings-row">
      <div>
        <label htmlFor="transcription-model">Transcription model</label>
        <p id="transcription-model-help" className="field-help">Enter an OpenRouter speech-to-text model ID.</p>
      </div>
      <input id="transcription-model" aria-describedby="transcription-model-help" spellCheck={false}
        autoComplete="off" maxLength={200} value={model} onChange={event => setModel(event.target.value)} required disabled={!settings || saving} />
    </div>
    <footer className="settings-actions">
      <FormFeedback feedback={feedback} />
      <button className="primary" disabled={!settings || saving || (!key.trim() && model.trim() === settings.model)}>
        {saving ? 'Saving…' : 'Save transcription settings'}
      </button>
    </footer>
  </form>
}

function DashboardPassword() {
  const [saving, setSaving] = useState(false)
  const [feedback, setFeedback] = useState<Feedback | null>(null)

  async function change(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (saving) return
    const form = event.currentTarget
    const fields = new FormData(form)
    const currentPassword = fields.get('currentPassword')
    const newPassword = fields.get('newPassword')
    const confirmPassword = fields.get('confirmPassword')
    if (newPassword !== confirmPassword) {
      setFeedback({ error: true, message: 'The new passwords do not match.' })
      return
    }
    setSaving(true)
    setFeedback(null)
    try {
      await request('/api/settings/password', {
        method: 'PUT', body: JSON.stringify({ currentPassword, newPassword, confirmPassword }),
      })
      form.reset()
      window.location.reload()
    } catch (error) {
      setFeedback({ error: true, message: explain(error) })
      setSaving(false)
    }
  }

  return <form className="panel settings-panel" aria-labelledby="password-heading" onSubmit={change}>
    <header>
      <h2 id="password-heading">Dashboard password</h2>
      <p className="secondary">Change the password you use to sign in to Call Recorder.</p>
    </header>
    <div className="settings-row">
      <label htmlFor="current-password">Current password</label>
      <input id="current-password" name="currentPassword" type="password" autoComplete="current-password" required disabled={saving} />
    </div>
    <div className="settings-row">
      <label htmlFor="new-password">New password</label>
      <input id="new-password" name="newPassword" type="password" autoComplete="new-password" required disabled={saving} />
    </div>
    <div className="settings-row">
      <label htmlFor="confirm-password">Confirm new password</label>
      <input id="confirm-password" name="confirmPassword" type="password" autoComplete="new-password" required disabled={saving} />
    </div>
    <footer className="settings-actions">
      <FormFeedback feedback={feedback} />
      <button className="secondary-button" disabled={saving}>{saving ? 'Changing password…' : 'Change password'}</button>
    </footer>
  </form>
}

function FormFeedback({ feedback }: { feedback: Feedback | null }) {
  return <div className="settings-feedback">
    {feedback?.error ? <p className="error" role="alert">{feedback.message}</p> : <p role="status">{feedback?.message}</p>}
  </div>
}
