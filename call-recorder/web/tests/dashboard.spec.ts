import { expect, test } from '@playwright/test'
import { readFile } from 'node:fs/promises'

const first = { id: 'a', label: 'Sales bot', phone: '15550100101', connectionState: 'connected', recordingEnabled: false, allowAllNumbers: false, allowedCallers: [] }
const second = { id: 'b', label: 'Support bot', phone: '15550100102', connectionState: 'connected', recordingEnabled: true, allowAllNumbers: false, allowedCallers: [] }
const call = {
  id: 'first', accountId: first.id, caller: '15550100999', kind: 'group', groupName: 'Sales team',
  participants: [first.phone, '15550100999', '15550100998', '15550100997', '15550100996'].map(id => ({ id, name: 'Fixture name' })),
  joinedParticipants: [] as { id: string; name: string }[],
  startedAt: '2026-11-27T08:01:00Z', acceptedAt: new Date().toISOString(),
  firstAudioAt: new Date().toISOString(), muted: true, status: 'recording',
  durationMs: null, recordingDurationMs: null, endedAt: null, endReason: null,
}

function fixtureWave() {
  const samples = 16000 * 3
  const buffer = Buffer.alloc(44 + samples * 2)
  buffer.write('RIFF', 0)
  buffer.writeUInt32LE(buffer.length - 8, 4)
  buffer.write('WAVEfmt ', 8)
  buffer.writeUInt32LE(16, 16)
  buffer.writeUInt16LE(1, 20)
  buffer.writeUInt16LE(1, 22)
  buffer.writeUInt32LE(16000, 24)
  buffer.writeUInt32LE(32000, 28)
  buffer.writeUInt16LE(2, 32)
  buffer.writeUInt16LE(16, 34)
  buffer.write('data', 36)
  buffer.writeUInt32LE(samples * 2, 40)
  for (let i = 0; i < samples; i++) {
    const time = i / 16000
    const syllable = Math.sin(time * 16) ** 2
    const amplitude = (time < 0.9 || time > 1.2 && time < 2 || time > 2.3) ? syllable * 4000 : 0
    buffer.writeInt16LE(Math.round(Math.sin(i * 0.15) * amplitude), 44 + i * 2)
  }
  return buffer
}

test('pairs an account, follows concurrent calls, and plays a saved recording after reconnect', async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  const linked = [{ ...first }, { ...second }]
  let attempt = { id: 'pair', state: 'waiting_for_scan', qrRevision: 1, expiresAt: new Date(Date.now() + 60000).toISOString() }
  let active = [call, { ...call, id: 'second', accountId: 'b', groupName: 'Support group', status: 'waiting_for_audio',
    caller: '15550100888', participants: [{ id: '15550100889', name: 'Fixture name' }], participantsComplete: false }]
  let history: typeof call[] = [{ ...call, id: 'silent', groupName: 'Silent test call', status: 'no_audio' }]
  const transcriptionRequests: string[] = []
  let storedTranscript: { text: string } | null = null
  let finishFailedRetranscription = () => {}
  const allowFailedRetranscription = new Promise<void>(resolve => { finishFailedRetranscription = resolve })
  let resumeAudio = () => {}
  const allowAudio = new Promise<void>(resolve => { resumeAudio = resolve })
  await page.addInitScript(() => {
    class FixtureEventSource extends EventTarget {
      onopen: (() => void) | null = null
      onerror: (() => void) | null = null
      constructor() {
        super()
        window.addEventListener('fixture-event', this.forward as EventListener)
        queueMicrotask(() => this.onopen?.())
      }
      forward = (event: CustomEvent) => {
        if (event.detail.type === 'open') this.onopen?.()
        else if (event.detail.type === 'error') this.onerror?.()
        else this.dispatchEvent(new MessageEvent(event.detail.type, { data: JSON.stringify(event.detail) }))
      }
      close() { window.removeEventListener('fixture-event', this.forward as EventListener) }
    }
    Object.defineProperty(window, 'EventSource', { value: FixtureEventSource })
  })
  const emit = (type: string, id?: string, accountId?: string) => page.evaluate(detail =>
    window.dispatchEvent(new CustomEvent('fixture-event', { detail })), { type, id, accountId })
  await page.route('**/api/**', async route => {
    const url = new URL(route.request().url())
    const path = url.pathname
    const account = url.searchParams.get('accountId')
    const method = route.request().method()
    if (path === '/api/accounts') return route.fulfill({ json: linked })
    if (path === '/api/accounts/a' && method === 'PATCH') {
      Object.assign(linked[0], route.request().postDataJSON())
      return route.fulfill({ json: linked[0] })
    }
    if (path === '/api/pairings' && method === 'POST') return route.fulfill({ status: 201, json: attempt })
    if (path === '/api/pairings/pair') return route.fulfill({ json: attempt })
    if (path === '/api/pairings/pair/qr') {
      return route.fulfill({ contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg" width="248" height="248"><path fill="white" d="M0 0h248v248H0z"/><path d="M24 24h70v70H24z M154 24h70v70h-70z M24 154h70v70H24z M130 130h30v30h-30z M180 180h44v44h-44z"/></svg>' })
    }
    if (path === '/api/calls/active') return route.fulfill({ json: active.filter(call => !account || call.accountId === account) })
    if (path === '/api/calls') return route.fulfill({ json: { calls: history.filter(call => !account || call.accountId === account), nextCursor: null } })
    if (path.endsWith('/transcript')) {
      if (method === 'GET') return route.fulfill({ json: storedTranscript })
      expect(method).toBe('POST')
      transcriptionRequests.push(path + url.search)
      if (url.searchParams.has('regenerate')) {
        expect(url.searchParams.get('regenerate')).toBe('true')
        if (transcriptionRequests.length === 3) {
          await allowFailedRetranscription
          return route.fulfill({ status: 502, json: { message: 'Transcription failed. Try again.' } })
        }
        storedTranscript = { text: 'This is the updated demo transcript.' }
        return route.fulfill({ json: storedTranscript })
      }
      if (transcriptionRequests.length === 1) {
        return route.fulfill({ status: 502, json: { message: 'Transcription failed. Try again.' } })
      }
      storedTranscript = { text: 'Thanks for joining the demo call.' }
      return route.fulfill({ json: storedTranscript })
    }
    if (path.endsWith('/waveform')) {
      const wave = fixtureWave().subarray(44)
      const peaks = Array<number>(160).fill(0)
      for (let sample = 0; sample < wave.length / 2; sample++) {
        const bin = Math.floor(sample * peaks.length / (wave.length / 2))
        peaks[bin] = Math.max(peaks[bin], Math.abs(wave.readInt16LE(sample * 2)))
      }
      return route.fulfill({ json: peaks })
    }
    if (path.endsWith('/level')) return route.fulfill({ json: { peakDbfs: path.includes('/first/') ? -24.3 : null } })
    if (path.endsWith('/diagnostics')) {
      const diagnostics = path.includes('/silent/') ? {
        events: [
          { at: call.startedAt, code: 'invite_accepted' },
          { at: '2026-11-27T08:01:01.800Z', code: 'media_connected' },
          { at: '2026-11-27T08:01:04.800Z', code: 'audio_reception_stalled' },
        ],
        snapshots: [{ at: call.startedAt, counters: { rtp_received: 0, audio_frames_decoded: 0 } }],
        capture: { nonzeroSamples: 0 },
      } : {
        events: [
          { at: call.startedAt, code: 'invite_accepted' },
          { at: '2026-11-27T08:01:00.100Z', code: 'media_connected' },
          { at: '2026-11-27T08:01:03.000Z', code: 'recording_finalized' },
        ],
        snapshots: [{ at: call.startedAt, counters: { rtp_received: 48, audio_frames_decoded: 46 } }],
        capture: { nonzeroSamples: 35113 },
      }
      return route.fulfill({
        json: { startedAt: call.startedAt, diagnostics },
        headers: url.searchParams.has('download') ? { 'content-disposition': 'attachment; filename="silent-diagnostics.json"' } : {},
      })
    }
    if (path === '/api/calls/first/audio') {
      await allowAudio
      const wave = fixtureWave()
      const download = url.searchParams.has('download')
      const range = route.request().headers().range?.match(/^bytes=(\d+)-(\d*)$/)
      const start = range ? Number(range[1]) : 0
      const end = range?.[2] ? Math.min(wave.length - 1, Number(range[2])) : wave.length - 1
      return route.fulfill({ status: range ? 206 : 200, body: wave.subarray(start, end + 1), headers: {
        'content-type': 'audio/wav',
        'accept-ranges': 'bytes',
        ...(range ? { 'content-range': `bytes ${start}-${end}/${wave.length}` } : {}),
        ...(download ? { 'content-disposition': 'attachment; filename="first.wav"' } : {}),
      } })
    }
    return route.fulfill({ status: 404, json: { message: 'Missing fixture' } })
  })

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/')
  await page.getByRole('button', { name: 'Link account' }).click()
  await page.getByRole('textbox', { name: 'Account label' }).fill('New recorder')
  await page.getByRole('button', { name: 'Generate QR' }).click()
  await expect(page.getByText('Waiting for scan')).toBeVisible()
  await expect(page.getByRole('img', { name: 'WhatsApp pairing QR code' })).toHaveAttribute('src', /revision=1/)
  attempt = { ...attempt, qrRevision: 2 }
  await emit('pairing.changed', 'pair')
  await expect(page.getByRole('img', { name: 'WhatsApp pairing QR code' })).toHaveAttribute('src', /revision=2/)
  await page.screenshot({ path: info.outputPath('linked-accounts.png') })
  attempt = { ...attempt, state: 'connected' }
  linked.push({ ...first, id: 'c', label: 'New recorder' })
  await emit('pairing.changed', 'pair')
  await emit('accounts.changed')
  await expect(page.getByText('New recorder').filter({ visible: true })).toBeVisible()
  await expect(page.getByText('Waiting for scan')).toHaveCount(0)
  const toggle = page.getByRole('switch', { name: 'Recording bot for Sales bot' })
  await toggle.click()
  await expect(toggle).toBeChecked()
  await page.getByRole('button', { name: 'Settings for Sales bot' }).click()
  const allowlist = page.getByRole('textbox', { name: 'Allowed callers' })
  await allowlist.fill('+15550100999')
  await page.getByRole('button', { name: 'Save allowlist' }).click()
  const allowAll = page.getByRole('switch', { name: 'Allow all numbers' })
  await expect(allowAll).not.toBeChecked()
  await allowAll.click()
  await expect(allowAll).toBeChecked()
  await expect(allowlist).toBeDisabled()
  await page.reload()
  await page.getByRole('button', { name: 'Settings for Sales bot' }).click()
  await expect(allowAll).toBeChecked()
  await allowAll.click()
  await expect(allowAll).not.toBeChecked()
  await expect(allowlist).toBeEnabled()
  await expect(allowlist).toHaveValue('+15550100999')
  await page.getByRole('button', { name: 'Settings for Sales bot' }).click()

  await page.getByRole('link', { name: 'Call History' }).click()
  await expect(page.getByText('Recording now')).toBeVisible()
  await expect(page.getByText('5 participants', { exact: true })).toBeVisible()
  const numbers = page.getByRole('list', { name: 'Participant phone numbers' }).first()
  await expect(numbers.getByRole('listitem')).toHaveCount(5)
  await expect(numbers.getByText('+15550100999', { exact: true })).toBeVisible()
  const partial = page.getByRole('list', { name: 'Participant phone numbers' }).nth(1)
  await expect(partial.getByText('+15550100888', { exact: true })).toBeVisible()
  await expect(partial.getByText('+15550100889', { exact: true })).toBeVisible()
  await expect(page.getByText('-24 dBFS', { exact: true })).toBeVisible()
  await expect(page.getByText('Waiting for audio')).toBeVisible()
  await page.screenshot({ path: info.outputPath('active-calls.png') })
  await page.getByRole('button', { name: 'Details for Silent test call' }).click()
  await expect(page.getByText('No audio captured', { exact: true })).toBeVisible()
  await expect(page.getByText('Authenticated audio packets', { exact: true })).toBeVisible()
  await expect(page.getByText('Audio reception stalled', { exact: true })).toBeVisible()
  const reportDownload = page.waitForEvent('download')
  await page.getByRole('link', { name: 'Download report' }).click()
  expect(JSON.parse(await readFile((await (await reportDownload).path())!, 'utf8')).diagnostics.capture.nonzeroSamples).toBe(0)
  await expect(page.getByRole('link', { name: 'Download WAV' })).toHaveCount(0)
  await page.screenshot({ path: info.outputPath('call-diagnostics.png') })
  await emit('error')
  await expect(page.getByText('Dashboard reconnecting')).toBeVisible()
  active = active.slice(1)
  const saved = { ...call, status: 'saved', durationMs: 3000, recordingDurationMs: 3000,
    participants: call.participants.slice(0, 4), joinedParticipants: call.participants } as unknown as typeof call
  history = [saved, { ...saved, id: 'older-saved', groupName: 'Earlier test call', participants: call.participants.slice(0, 2),
    joinedParticipants: call.participants.slice(0, 2) }, ...history]
  await emit('open')
  await expect(page.getByText('Dashboard reconnecting')).toHaveCount(0)
  await expect(page.getByText('Saved', { exact: true })).toHaveCount(2)

  await page.getByLabel('Filter calls by account').selectOption('a')
  await expect(page.getByText('Waiting for audio')).toHaveCount(0)
  const savedRow = page.getByRole('button', { name: 'Details for Sales team' })
  await expect(savedRow).toHaveAttribute('aria-expanded', 'false')
  await expect(savedRow.locator('.history-numbers').getByText('+15550100996', { exact: true })).toBeVisible()
  await expect(savedRow.locator('.history-numbers > span:visible')).toHaveCount(5)
  await expect(savedRow.locator('.waveform-compact')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Details for Earlier test call' }).locator('.waveform-compact')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Details for Silent test call' }).locator('.history-wave')).toHaveText('—')
  await savedRow.click()
  await expect(page.locator('.player-seek .waveform')).toBeVisible()
  const seek = page.getByRole('slider', { name: 'Seek recording' })
  const seekBounds = (await seek.boundingBox())!
  const middle = { x: seekBounds.width / 2, y: seekBounds.height / 2 }
  await seek.click({ position: middle })
  await expect(savedRow.locator('.wave-playhead')).toHaveAttribute('style', /left:/)
  resumeAudio()
  const audioTime = () => page.locator('audio').evaluate(audio => (audio as HTMLAudioElement).currentTime)
  await expect.poll(audioTime).toBeCloseTo(1.5, 1)
  await page.getByRole('button', { name: 'Play recording' }).click()
  await page.getByRole('button', { name: 'Pause recording' }).click()
  await seek.focus()
  await page.keyboard.press('End')
  await expect.poll(audioTime).toBeGreaterThan(2)
  await seek.click({ position: middle })
  await expect.poll(audioTime).toBeCloseTo(1.5, 1)
  await expect(savedRow.locator('.wave-playhead')).toHaveAttribute('style', /left:/)
  const download = page.waitForEvent('download')
  await page.getByRole('link', { name: 'Download WAV' }).click()
  expect((await readFile((await (await download).path())!)).subarray(0, 4).toString()).toBe('RIFF')
  await page.screenshot({ path: info.outputPath('call-history.png') })
  await page.screenshot({ path: info.outputPath('history-waveforms.png'), fullPage: true })

  const diagnosticsTab = page.getByRole('tab', { name: 'Call diagnostics' })
  const transcribeTab = page.getByRole('tab', { name: 'Transcribe', exact: true })
  await expect(diagnosticsTab).toHaveAttribute('aria-selected', 'true')
  await diagnosticsTab.focus()
  await page.keyboard.press('ArrowRight')
  await expect(transcribeTab).toBeFocused()
  await expect(transcribeTab).toHaveAttribute('aria-selected', 'true')
  const generate = page.getByRole('button', { name: 'Generate transcript' })
  await expect(generate).toBeVisible()
  expect(transcriptionRequests).toEqual([])
  await transcribeTab.click()
  await page.screenshot({ path: info.outputPath('call-transcribe.png') })
  await generate.click()
  await expect(page.getByRole('alert')).toHaveText('Transcription failed. Try again.')
  await generate.click()
  const transcript = page.getByText('Thanks for joining the demo call.')
  await expect(transcript).toBeVisible()
  await diagnosticsTab.click()
  await expect(page.getByRole('link', { name: 'Download report' })).toBeVisible()
  await expect(transcript).toBeHidden()
  await transcribeTab.click()
  await expect(transcript).toBeVisible()
  expect(transcriptionRequests).toEqual(['/api/calls/first/transcript', '/api/calls/first/transcript'])
  await page.screenshot({ path: info.outputPath('call-transcript.png') })

  for (const width of [768, 390]) {
    await page.setViewportSize({ width, height: 850 })
    expect((await page.getByRole('complementary').boundingBox())?.height).toBeLessThan(130)
    await expect(page.getByRole('link', { name: 'Download WAV' })).toBeVisible()
    await expect(transcript).toBeVisible()
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width)
    await page.screenshot({ path: info.outputPath(`call-history-${width}.png`) })
    await page.getByRole('link', { name: 'Linked Accounts' }).click()
    await expect(page.getByRole('button', { name: 'Link account' })).toBeVisible()
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width)
    await page.screenshot({ path: info.outputPath(`linked-accounts-${width}.png`) })
    await page.getByRole('link', { name: 'Call History' }).click()
    await expect(page.getByRole('link', { name: 'Download WAV' })).toBeVisible()
  }
  await page.reload()
  await savedRow.click()
  await transcribeTab.click()
  await expect(transcript).toBeVisible()
  await expect(generate).toHaveCount(0)
  expect(transcriptionRequests).toEqual(['/api/calls/first/transcript', '/api/calls/first/transcript'])
  const transcribeAgain = page.getByRole('button', { name: 'Transcribe again', exact: true })
  await transcribeAgain.click()
  await expect(page.getByRole('button', { name: 'Generating transcript…' })).toBeDisabled()
  await expect(transcript).toBeVisible()
  finishFailedRetranscription()
  await expect(page.getByRole('alert')).toHaveText('Transcription failed. Try again.')
  await expect(transcript).toBeVisible()
  await transcribeAgain.click()
  const replacement = page.getByText('This is the updated demo transcript.')
  await expect(replacement).toBeVisible()
  await expect(transcript).toHaveCount(0)
  await page.reload()
  await savedRow.click()
  await transcribeTab.click()
  await expect(replacement).toBeVisible()
  expect(transcriptionRequests.slice(2)).toEqual([
    '/api/calls/first/transcript?regenerate=true', '/api/calls/first/transcript?regenerate=true',
  ])
})

