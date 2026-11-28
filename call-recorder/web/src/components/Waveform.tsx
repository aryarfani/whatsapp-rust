import { useMemo } from 'react'

export function Waveform({ peaks, progress, compact = false }: {
  peaks: number[]
  progress: number
  compact?: boolean
}) {
  const bars = useMemo(() => {
    const count = compact ? Math.min(40, peaks.length) : peaks.length
    const maximum = Math.max(1, ...peaks)
    return Array.from({ length: count }, (_, index) => {
      const start = Math.floor(index * peaks.length / count)
      const end = Math.floor((index + 1) * peaks.length / count)
      const peak = Math.max(...peaks.slice(start, end))
      return Math.max(3, 100 * Math.sqrt(peak / maximum))
    })
  }, [peaks, compact])
  const position = Math.max(0, Math.min(1, progress))
  return <span className={'waveform' + (compact ? ' waveform-compact' : '')} aria-hidden="true">
    {bars.map((height, index) => (
      <span key={index} className={'wave-bar' + ((index + 0.5) / bars.length <= position ? ' played' : '')}
        style={{ height: height + '%' }} />
    ))}
    {position > 0 && <span className="wave-playhead" style={{ left: position * 100 + '%' }} />}
  </span>
}
