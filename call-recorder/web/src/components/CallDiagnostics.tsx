import { Download } from 'lucide-react'
import { useEffect, useState } from 'react'
import { type Call, type CallReport, request } from '../api'

const eventLabels: Record<string, string> = {
  invite_admitted: 'Incoming invite admitted',
  invite_accepted: 'Bot accepted invite',
  bot_muted: 'Bot muted',
  relay_allocated: 'Relay allocated',
  media_connected: 'Media connected',
  audio_reception_stalled: 'Audio reception stalled',
  audio_reception_resumed: 'Audio reception resumed',
  audio_decode_stalled: 'Audio packets arrived without decoded output',
  first_pcm: 'First PCM buffer reached recorder',
  first_signal: 'First nonzero audio reached recorder',
  group_roster_updated: 'Group roster updated',
  recording_finalized: 'Recording finalized',
  call_ended: 'Call ended',
}

export function CallDiagnostics({ call, visible, tabbed = false }: { call: Call; visible: boolean; tabbed?: boolean }) {
  const [report, setReport] = useState<CallReport | null>(null)
  const [failed, setFailed] = useState(false)
  const url = '/api/calls/' + call.id + '/diagnostics'
  useEffect(() => {
    if (!visible) return
    const controller = new AbortController()
    request<CallReport>(url, { signal: controller.signal })
      .then(value => { setReport(value); setFailed(false) })
      .catch(() => { if (!controller.signal.aborted) setFailed(true) })
    return () => controller.abort()
  }, [url, visible])

  const diagnostics = report?.diagnostics
  const counters = diagnostics?.snapshots.at(-1)?.counters
  const start = Date.parse(report?.startedAt ?? call.startedAt)
  const elapsed = (at: string) => (Math.max(0, Date.parse(at) - start) / 1000).toFixed(1) + ' s'
  const events = [...(diagnostics?.events ?? [])]
  const capture = diagnostics?.capture
  if (capture?.firstPcmAt) events.push({ at: capture.firstPcmAt, code: 'first_pcm' })
  if (capture?.firstNonzeroAt) events.push({ at: capture.firstNonzeroAt, code: 'first_signal' })
  const ready = diagnostics?.mediaReadyAt ?? events.find(event => event.code === 'media_connected')?.at
  const timeline = events
    .filter(event => event.code !== 'peer_audio_rtcp_report')
    .sort((a, b) => Date.parse(a.at) - Date.parse(b.at))
  const recent = timeline.slice(-12)
  const number = (value: number | undefined) => value?.toLocaleString() ?? '—'
  const authenticatedPackets = counters?.rtp_received
  const decodedFrames = counters ? (counters.audio_frames_decoded ?? 0) + (counters.foreign_frames_decoded ?? 0) : undefined
  const failureCounters = ['rtp_payload_type_unexpected', 'srtp_unprotect_failed', 'sframe_decrypt_failed', 'forwarding_envelope_rejected']
  const hasRejections = failureCounters.some(key => (counters?.[key] ?? 0) > 0)
  const audioRecovery = events.some(event => event.code === 'audio_reception_resumed')
  const receptionStall = events.some(event => event.code === 'audio_reception_stalled')
  const silence = call.status === 'no_audio' && capture?.nonzeroSamples === 0
  const explanation = silence
    ? (counters?.audio_frames_without_decoder ?? 0) > 0 && decodedFrames === 0
      ? 'Audio frames arrived for a codec with no decoder.'
      : hasRejections ? 'The media engine rejected incoming packets. The report includes the rejection counters.'
        : authenticatedPackets === 0 && receptionStall && !audioRecovery
          ? 'The audio reception watchdog reported a stall. No authenticated audio packets were counted.'
          : (authenticatedPackets ?? 0) > 0 && decodedFrames === 0
            ? 'Audio packets arrived, but the engine counted no decoded frames.'
            : 'No nonzero audio samples reached the recorder.'
    : null

  return <section className="call-diagnostics" aria-label={tabbed ? undefined : 'Call diagnostics'}>
    {(!tabbed || diagnostics) && <div className="diagnostic-header" data-tabbed={tabbed}>
      {!tabbed && <h2>Call diagnostics</h2>}
      {diagnostics && <a className="secondary-button" href={url + '?download=1'}><Download size={16} aria-hidden="true" />Download report</a>}
    </div>}
    {diagnostics ? <>
      <dl className="diagnostic-metrics">
        <div><dt>Media ready</dt><dd>{ready ? elapsed(ready) : '—'}</dd></div>
        <div><dt>Authenticated audio packets</dt><dd>{number(authenticatedPackets)}</dd></div>
        <div><dt>Decoded frames</dt><dd>{number(decodedFrames)}</dd></div>
        <div><dt>Nonzero samples</dt><dd>{number(capture?.nonzeroSamples)}</dd></div>
      </dl>
      {recent.length > 0 && <ol className="diagnostic-timeline">
        {recent.map((event, index) => <li key={event.at + event.code + index}>
          <time dateTime={event.at} className="tabular">+{elapsed(event.at)}</time>
          <span>{eventLabels[event.code] ?? event.code.replaceAll('_', ' ').replace(/^./, letter => letter.toUpperCase())}</span>
        </li>)}
      </ol>}
      {explanation && <p className="secondary">{explanation}</p>}
    </> : <p className="secondary">{failed ? 'Could not load diagnostics.' : report ? 'Diagnostics are unavailable for this call.' : 'Loading diagnostics…'}</p>}
  </section>
}
