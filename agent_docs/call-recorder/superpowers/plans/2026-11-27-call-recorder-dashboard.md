# Call Recorder Dashboard Implementation Plan

> **For implementers** — Use the Superpowers executing-plans workflow. Use the checkboxes to track verified work. Update this plan when a contract, scope decision, or verification result changes.

**Goal** — Build a local dashboard for linking WhatsApp bot accounts, controlling automatic recording, and monitoring, playing, and downloading calls.

**Architecture** — A standalone Rust application in `call-recorder/` runs one `whatsapp-rust` client per linked account. Axum serves the REST API, live events, WAV files, and the built frontend on one loopback origin. SQLite stores settings and call history, each WhatsApp session has an isolated SQLite store, and recordings are local WAV files.

**Tech stack** — Rust 1.100.0 for the initial Windows build, Tokio, Axum, SQLite, React, TypeScript, Vite, and CSS custom properties.

**Design reference** — [Call Recorder UI design guidelines](../../call-recorder-design-guidelines.md).

**Status** — Dashboard implemented. Automated Windows checks and fixture-based browser tests ran on 2026-11-27. Live dashboard trials are in progress.

## Global constraints and evidence

- Keep application code under `call-recorder/` in this `whatsapp-rust` checkout. Define it as a standalone Cargo workspace and depend on the parent library through `path = ".."`. The upstream baseline for the live trials was `d602a6992bcb1f20d936632f0adaea8fa03436d5`. The locally instrumented VoIP demo supplied the test evidence.
- Bind to `127.0.0.1:3030` by default. Validate loopback host and same-origin browser writes, disallow cross-origin API access, and keep state files out of the static asset directory. The API serves recordings through validated call IDs.
- Default recording to off on new accounts. Require a caller allowlist match before accepting recording invites unless the account enables Allow all numbers. Allow all numbers defaults to off. Persist account names, allowlists, and switch settings across restarts.
- Allocate one recording slot per linked number. Settings apply to the next invite. Turning recording off allows an active call to finish. Each linked number can operate independently, subject to the live concurrency check below.
- Accept standard group calls and a bot invite into an active one-to-one call using the pinned VoIP APIs. A promoted call is one call record. Where available, retain its participant roster and group label. Deduplicate participant identities at the person level when aliases are known. Leave unknown names and counts null.
- Start recording only after admission. Save one 16 kHz, 16-bit mono mixed WAV for each successful call. Show **Waiting for audio** until the sink writes its first PCM buffer. Retain the admitted call’s outcome when capture fails or ends without audio.
- Confirmed on 2026-11-27 with the instrumented Rust demo. A group-from-start call saved a 41-second mixed WAV. A separate test had A call B one-to-one and add the bot after B answered. The bot accepted in about 2 seconds, stayed through hang-up, and saved an 18-second mixed WAV.
- Live validation remains open for overlapping calls across different numbers and for a second invite to a number already in a call. Per-speaker attribution stays outside v1. Use the dedicated test accounts and speak sample phrases for live verification.

## API and data contracts

- Stable `accountId` and `callId` are application-generated IDs. Persist the upstream call ID separately and deduplicate it within the account. Persist timestamps in UTC and format them in the browser’s local time. Derive active elapsed time from `acceptedAt`. Show a dash until that timestamp is available. Capture `firstAudioAt` separately and use finalized WAV duration for playback.
- `Account` exposes `id`, `label`, `phone`, `connectionState`, `recordingEnabled`, `allowAllNumbers`, and `allowedCallers`. Session credentials stay in the internal account store. An account appears in the linked list after successful pairing. Connection states are `connecting`, `connected`, `reconnecting`, and `disconnected`.
- `Call` exposes `id`, `accountId`, `caller`, `kind` (`direct` or `group`), `groupName`, `participants`, `startedAt`, `acceptedAt`, `firstAudioAt`, `endedAt`, `durationMs`, `recordingDurationMs`, `muted`, `status`, and `endReason`. `acceptedAt` is null until admission succeeds and remains null for a busy invite or failed acceptance. Persist `startedAt` when the invite arrives and use it for history ordering. Keep unknown roster, mute and duration fields nullable.
- Call status values are `joining`, `waiting_for_audio`, `recording`, `saving`, `saved`, `no_audio`, `failed`, and `busy`. Saved, no-audio, failed, and busy are terminal. Recording-off and unauthorized invites have no recording history row.
- API errors return a stable code and a short operator-facing message. Keep raw protocol errors, session credentials, and QR payloads out of normal logs. Only a live pairing attempt can serve its current QR.

| Endpoint | Contract |
| --- | --- |
| `GET /api/accounts` | Current account list and connection states |
| `POST /api/pairings` | Start a pairing attempt with a label and return its ID |
| `GET /api/pairings/:id` | Attempt state, QR revision, and expiry timestamp when available |
| `GET /api/pairings/:id/qr` | Current QR image with no-store caching. Return 404 when no current QR exists |
| `DELETE /api/pairings/:id` | Cancel a pending attempt and stop its client |
| `PATCH /api/accounts/:id` | Persist changes to recording enabled, allow all numbers, or caller allowlist |
| `POST /api/accounts/:id/reconnect` | Request one reconnect without duplicating the running client |
| `GET /api/calls/active?accountId=` | Snapshot of joining, waiting-for-audio, recording, and saving calls |
| `GET /api/calls?accountId=&cursor=` | Terminal call history, newest first. Return up to 50 rows and the next cursor |
| `GET /api/calls/:id` | Call details and available participants |
| `GET /api/calls/:id/audio` | Serve a saved WAV with byte ranges. `?download=1` adds attachment disposition |
| `GET /api/events` | SSE messages `accounts.changed`, `pairing.changed`, or `calls.changed`. Use IDs for targeted refresh, and refetch relevant snapshots on stream open or reconnect |

## Review focus

| Case | Expected behavior | Covered in |
| --- | --- | --- |
| QR rotates or pairing is cancelled just before connection | Serve the current QR and retire cancelled attempts without a linked account | Task 2 |
| Duplicate invite or two invites racing for one bot slot | One owner for the slot and one history entry per upstream call | Task 3 |
| Connection succeeds and PCM never arrives | Waiting state ends as No audio without a playable file | Task 4 |
| Process exits while saving or disk write fails | No playable entry until a finalized file exists, with startup reconciliation | Task 4 |
| Browser goes offline during recording or finalization | Reconnect refreshes snapshots and shows the current call state | Task 5 |

Implementation paths below are relative to `call-recorder/` unless another location is given. Use Playwright for `npm run test:e2e` with fake WhatsApp events and fixture audio. Keep real account credentials and live recordings out of automated fixtures.

## Task 1 — Establish the application and persistence

**Files** — Create `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `src/main.rs`, `src/lib.rs`, `src/config.rs`, `src/db.rs`, `src/domain.rs`, `migrations/001_initial.sql`, `tests/persistence.rs`, and `README.md`.

- [x] Define the typed account and call models from the API contracts. Write a persistence test that opens a fresh database, saves an account and call, reopens the database, and verifies defaults, unique upstream call IDs per account, and stored UTC timestamps.
- [x] Run `cargo test --test persistence` from `call-recorder/` and confirm the missing persistence behavior fails.
- [x] Implement database boot, migrations and repository operations. Align the app’s SQLite driver dependencies with the pinned Rust library’s SQLite build so a single compatible native SQLite dependency is linked.
- [x] Wire the loopback service and configurable data directory. Store app metadata, isolated account sessions, and recordings under that directory. Document the native Windows build prerequisites and the MinGW approach used in the test.
- [x] Rerun `cargo test --test persistence`. Build and launch the service and verify its default bind address is loopback.

## Task 2 — Pair and manage linked accounts

**Files** — Create `src/accounts.rs`, `src/whatsapp.rs`, `src/api/mod.rs`, `src/api/accounts.rs`, and `tests/accounts_api.rs`. Wire these modules from `src/lib.rs` and `src/main.rs`.

- [x] Test the pairing lifecycle with a fake WhatsApp client that emits QR revisions, expiry, and connection events. Include successful linking with recording off, late connection after cancellation, reconnect deduplication, and failed setting updates.
- [x] Run `cargo test --test accounts_api` and confirm these cases fail before the implementation.
- [x] Implement account supervision and pairings using the pinned Bot QR and connected callbacks. Create a temporary isolated session store during pairing, promote it to the stable account on success, and keep the generated QR in memory. Limit simultaneous pairing attempts to one in v1 and return a clear conflict when another is pending.
- [x] Implement the account and pairing API routes. Verify the current QR expires or rotates, new accounts stay disabled, existing settings survive restart, and rejected cross-origin mutations leave account state intact.
- [x] Rerun `cargo test --test accounts_api`. Verify fake pairing end to end before using a real test account.

## Task 3 — Admit invites and track active calls

**Files** — Create `src/calls.rs`, `src/api/calls.rs`, and `tests/call_lifecycle.rs`. Extend the existing WhatsApp adapter and API router.

- [x] Test off and unauthorized invites, phone and LID allowlist matching, repeated offers, duplicate end events, a second invite to the same account, and simultaneous invites to two accounts. Test group promotion, a roster update, and toggle-off during an active call.
- [x] Run `cargo test --test call_lifecycle` and confirm the missing behavior fails.
- [x] Implement atomic per-account admission keyed by account plus upstream call ID. Use the typed VoIP acceptance API, a silent source, and mute signaling. Record whether signaling confirmed mute. Attach roster and media lifecycle events to the existing call record. Handle duplicate delivery idempotently.
- [x] Preserve the first recording if an eligible second invite arrives. Record the second as busy and route the pinned reject API through that invitation. Verify real second-invite delivery in Task 6. Release the slot on every terminal path after finalization or admission failure.
- [x] Implement active, detail, and paginated history reads. Rerun `cargo test --test call_lifecycle` and verify both accounts can have independent active rows in the simulated case.

## Task 4 — Finalize, recover, and serve recordings

**Files** — Create `src/recording.rs`, `src/api/audio.rs`, and `tests/recording_api.rs`. Connect the sink to `src/whatsapp.rs` and transitions to `src/calls.rs`.

- [x] Test PCM streaming, explicit zero-frame completion, first-buffer timestamp, publication failure, duplicate finalization, interrupted saving, valid and invalid byte ranges, download headers, and unknown or unsaved call IDs.
- [x] Run `cargo test --test recording_api` and confirm the missing behavior fails.
- [x] Stream PCM to a temporary WAV on the same volume as its final path. Close the writer and finalize the WAV header, rename into place, then mark the call saved. On startup, reconcile interrupted calls and validate any finalized file left between rename and the database update. Mark incomplete files as failed and keep them unavailable through the audio API.
- [x] Serve a finalized WAV by validated call ID with `audio/wav`, range support, and a safe filename. Return an unavailable result for calls with no finalized audio.
- [x] Rerun `cargo test --test recording_api`. Verify a generated fixture opens, seeks, and downloads correctly in the browser.

## Task 5 — Build the dashboard and live updates

**Files** — Create `src/api/events.rs`, `tests/events_api.rs`, `web/package.json`, `web/package-lock.json`, `web/tsconfig.json`, `web/vite.config.ts`, `web/index.html`, `web/src/main.tsx`, `web/src/App.tsx`, `web/src/api.ts`, `web/src/styles.css`, `web/src/pages/LinkedAccounts.tsx`, `web/src/pages/CallHistory.tsx`, `web/src/components/RecordingPlayer.tsx`, and `web/tests/dashboard.spec.ts`. Update the Rust router and build documentation.

- [x] Add tests for SSE reconnect invalidation and a browser scenario covering pairing, toggles, two active-call rows, a group’s participant count, hang-up, account filter, seek, and WAV download. Include a reconnect while a call transitions from recording to saved.
- [x] Run `cargo test --test events_api` and the browser test against the incomplete UI. Confirm the expected missing behavior.
- [x] Publish state changes after each successful write or call transition. Refetch snapshots when the browser establishes or reopens the event connection. Keep elapsed timers client-side.
- [x] Build the two routes, shared sidebar, account pairing panel, active call list, and playback controls against the design guidelines. Serve frontend assets and browser route fallbacks from Axum. Keep API errors explicit on API routes.
- [x] Verify `cargo test --test events_api`, `npm run build`, and `npm run test:e2e` pass. Review the routes and states at the widths listed in the design guide.

## Task 6 — Verify live behavior and record results

**Files** — Update this plan, the dashboard README, and the design guide if the verified behavior changes a UI state or label.

- [x] Run `cargo fmt --check`, `cargo test --locked`, `npm ci`, `npm run build`, and `npm run test:e2e` in their respective app directories.
- [ ] Link a dedicated WhatsApp account in the dashboard and verify pairing survives a restart. Check that an enabled account records an allowlisted caller and a disabled one stays connected without recording. Use a separate number to verify allowlist rejection.
- [ ] Run a group-from-start call and a separate A-to-B call with a genuine mid-call addition of the bot. In each test verify the live state appears, the final WAV contains speech, and play, seek and download work.
- [ ] Invite two different linked bot numbers to separate calls with overlapping speech. Verify both dashboard rows coexist and both files contain their intended audio from the overlap. Check that an overlapping invite to the same bot leaves the first recording running. Record whether WhatsApp delivered the second invitation at all.
- [x] Check abrupt process exit during a fixture recording and subsequent dashboard recovery. Capture screenshots of the verified dashboard with fixture data and compare them with the design guide.
- [x] Record evidence below with date, build revision, setup, outcome, and artifact location. Use anonymized references in shared docs. Mark unavailable live validations as open and keep the corresponding support claim qualified.

## Decision and verification log

| Date | Decision or result | Status |
| --- | --- | --- |
| 2026-11-27 | Group-from-start and mid-call bot invite both recorded with the instrumented Rust demo | Verified in the demo |
| 2026-11-27 | Local-only service, two sidebar routes, mixed WAV per call, one active recording slot per linked number | Proposed v1 |
| 2026-11-27 | Overlap across bot numbers, same-number invite delivery while busy, and dashboard acceptance tests | Open |
| 2026-11-27 | Windows GNU Rust 1.100.0 and WinLibs with Ninja. The service listened only on 127.0.0.1:3030. Chrome loaded the built frontend and the event stream. Cross-origin API requests returned 403. | Verified against the application working tree over upstream d602a699 |
| 2026-11-27 | Playwright fixture run covered QR rotation, the recording switch, two simultaneous active rows, roster count, reconnect after hang-up, account filtering, keyboard seek and WAV download. Screenshots for both routes at 1440, 768, and 390 px are in call-recorder/web/test-results. | Verified with synthetic events and audio |
| 2026-11-27 | WhatsApp supplied a real pairing QR that the dashboard rendered in Chrome. The QR and session data are excluded from shared artifacts. | Live QR verified |
| 2026-11-27 | A dedicated fixture process was killed after it wrote PCM. On reopening the same metadata store, startup reconciliation recovered its row as interrupted, left the unknown duration null, and returned 404 for audio. | Verified by the recording API integration test |
| 2026-11-27 | The existing linked account reconnected after restarting the Windows dashboard with the new per-account Allow all numbers setting. The account loaded with Allow all numbers off. | Live session restart verified. Caller mode changes verified in Rust and Playwright fixtures. |

Update this log when real tests change what we can claim. Update the design guide when a user-visible state or shared design rule changes.
