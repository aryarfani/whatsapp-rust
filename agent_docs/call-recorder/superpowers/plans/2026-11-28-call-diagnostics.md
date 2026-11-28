# Call Diagnostics Implementation Plan

**Goal:** Show incoming signal and participant phone numbers during a call, then explain the recording outcome in Call History.

**Architecture:** The native call tracker samples the existing VoIP counters and records typed events. The WAV writer measures received PCM, keeps the live level in memory, and persists its summary with the tracker report in SQLite. The local API exposes the live level and a redacted report separately from call history.

**Tech stack:** Rust, Tokio, SQLite, Axum, React.

**Spec:** The approved Call History mockup shows a live audio meter, always-visible phone numbers, and an expanded report on historical calls.

- [x] Prove that an all-zero WAV currently appears as Saved. Measure PCM in the existing capture loop and require a nonzero sample before publishing.
- [x] Store bounded event and counter history, including final media and capture summaries. Expose reporting and level routes under the existing loopback API.
- [x] Update the live card and expanded history row. Render unresolved phone identities explicitly and keep private identities out of reports.
- [x] Verify WAV publication, diagnostic persistence and redaction, and the dashboard using local fixtures.
- [ ] Verify WhatsApp transport separately with a live test call.
