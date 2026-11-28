export type ConnectionState = 'connecting' | 'connected' | 'reconnecting' | 'disconnected'
export type Account = {
  id: string
  label: string
  phone: string
  connectionState: ConnectionState
  recordingEnabled: boolean
  allowAllNumbers: boolean
  allowedCallers: string[]
}
export type Pairing = {
  id: string
  state: 'starting' | 'waiting_for_scan' | 'qr_expired' | 'connected' | 'cancelled' | 'failed'
  expiresAt: string | null
  qrRevision: number
  message: string | null
}
export type CallStatus = 'joining' | 'waiting_for_audio' | 'recording' | 'saving' | 'saved' | 'no_audio' | 'failed' | 'busy'
export type Call = {
  id: string
  accountId: string
  caller: string
  kind: 'direct' | 'group'
  groupName: string | null
  participants: { id: string; name: string | null }[] | null
  participantsComplete?: boolean | null
  joinedParticipants?: { id: string; name: string | null }[]
  startedAt: string
  acceptedAt: string | null
  firstAudioAt: string | null
  endedAt: string | null
  durationMs: number | null
  recordingDurationMs: number | null
  muted: boolean | null
  status: CallStatus
  endReason: string | null
}
export type History = { calls: Call[]; nextCursor: string | null }
export type Change = { event: string; id?: string; accountId?: string }
export type DiagnosticEvent = { at: string; code: string; detail?: Record<string, unknown> }
export type CallReport = {
  startedAt: string
  diagnostics: {
    mediaReadyAt: string | null
    events: DiagnosticEvent[]
    snapshots: { at: string; counters: Record<string, number> }[]
    capture: { nonzeroSamples: number; firstPcmAt: string | null; firstNonzeroAt: string | null } | null
  } | null
}

export async function request<T>(path: string, options?: RequestInit): Promise<T> {
  const headers = new Headers(options?.headers)
  if (options?.body) headers.set('Content-Type', 'application/json')
  const response = await fetch(path, { ...options, headers, cache: 'no-store' })
  if (!response.ok) {
    const body = await response.json().catch(() => null)
    throw new Error(body?.message || 'The dashboard could not reach the local service.')
  }
  return response.status === 204 ? undefined as T : response.json()
}

export function explain(error: unknown) {
  return error instanceof Error ? error.message : 'The request could not be completed.'
}

export function callQuery(account: string, cursor?: string) {
  const params = new URLSearchParams()
  if (account) params.set('accountId', account)
  if (cursor) params.set('cursor', cursor)
  return params.size ? '?' + params.toString() : ''
}

export function displayIdentity(value: string) {
  return /^\d{5,15}$/.test(value) ? '+' + value : value
}

