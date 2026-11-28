import { Download, Pause, Play } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import type { Call } from '../api'
import { Waveform } from './Waveform'

export function formatDuration(milliseconds: number | null) {
  if (milliseconds === null) return '—'
  const seconds = Math.max(0, Math.floor(milliseconds / 1000))
  return Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0')
}

export function RecordingPlayer({ call, visible, savedPosition, savePosition, peaks }: {
  call: Call
  visible: boolean
  savedPosition: number
  savePosition: (position: number) => void
  peaks: number[] | null
}) {
  const element = useRef<HTMLAudioElement>(null)
  const requestedPosition = useRef(savedPosition)
  const [playing, setPlaying] = useState(false)
  const [duration, setDuration] = useState((call.recordingDurationMs ?? 0) / 1000)
  const [time, setTime] = useState(savedPosition)
  const [error, setError] = useState('')
  const path = '/api/calls/' + call.id + '/audio'

  useEffect(() => {
    if (!visible) element.current?.pause()
  }, [visible])

  async function toggle() {
    const audio = element.current
    if (!audio) return
    if (!audio.paused) {
      audio.pause()
      return
    }
    try {
      if (audio.ended) audio.currentTime = 0
      await audio.play()
    } catch (error) {
      if (!(error instanceof DOMException && error.name === 'AbortError')) {
        setError('The recording could not be played.')
      }
    }
  }

  return (
    <>
      <div className="player">
        <audio ref={element} src={path} preload="metadata"
          onLoadedMetadata={event => {
            const audio = event.currentTarget
            if (Number.isFinite(audio.duration)) {
              setDuration(audio.duration)
              audio.currentTime = Math.min(requestedPosition.current, audio.duration)
            }
          }}
          onTimeUpdate={event => { setTime(event.currentTarget.currentTime); savePosition(event.currentTarget.currentTime) }}
          onPlay={() => setPlaying(true)} onPause={() => setPlaying(false)} onEnded={() => setPlaying(false)}
          onError={() => setError('The recording could not be loaded.')} />
        <button className="play" onClick={() => void toggle()} aria-label={playing ? 'Pause recording' : 'Play recording'} disabled={!!error}>
          {playing ? <Pause size={17} fill="currentColor" aria-hidden="true" /> : <Play size={17} fill="currentColor" aria-hidden="true" />}
        </button>
        <span className="tabular player-time">{formatDuration(time * 1000)}</span>
        <span className={'player-seek' + (peaks ? ' has-waveform' : '')}>
          {peaks && <Waveform peaks={peaks} progress={duration ? time / duration : 0} />}
          <input type="range" aria-label="Seek recording" aria-valuetext={formatDuration(time * 1000)} min={0} max={duration}
            step="any" value={Math.min(duration, time)} disabled={duration <= 0 || !!error}
            onChange={event => {
              const next = Number(event.target.value)
              requestedPosition.current = next
              const audio = element.current
              if (audio && audio.readyState >= HTMLMediaElement.HAVE_METADATA) audio.currentTime = next
              setTime(next)
              savePosition(next)
            }} />
        </span>
        <span className="tabular player-total">{formatDuration(duration * 1000)}</span>
        <a className="secondary-button download" href={path + '?download=1'}><Download size={17} aria-hidden="true" />Download WAV</a>
      </div>
      {error && <p className="inline-error" role="alert">{error}</p>}
    </>
  )
}

