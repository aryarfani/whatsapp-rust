# Call History Waveforms Implementation Plan

**Goal:** Show joined phone numbers and waveform previews in collapsed history rows, with matching seekable audio in the expanded player.

**Architecture:** Derive a fixed-size peak envelope from finalized WAVs, including existing recordings. Load each visible row's envelope once and reuse it in both views. Maintain a cumulative observed roster alongside the live roster in the existing call JSON document.

**Tech stack:** Rust, Axum, React, Playwright.

**Spec:** Approved mockup with Participant numbers and Waveform columns and a waveform seek bar in the expanded player.

- [x] Verify the waveform API covers saved, active and silent calls. Stream PCM through a fixed-size buffer and cap concurrent scans.
- [x] Verify participants remain in history after they leave. Preserve the live roster and use saved rosters where cumulative data is unavailable.
- [x] Render the row previews and the full player from the same peaks and playback time. Preserve keyboard seeking, download and responsive layout.
- [x] Run Rust and browser checks and capture the updated dashboard with fixture data.
