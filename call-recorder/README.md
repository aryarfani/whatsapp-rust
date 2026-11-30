# Call Recorder

Call Recorder links dedicated WhatsApp accounts to a local dashboard. Each account starts with recording off and can accept calls from its allowlist or from any number when recording is enabled. Call History shows active calls with the incoming peak audio level, the bot's mute status, and phone numbers from the known roster. It plays or downloads a finalized 16 kHz mono WAV when the capture contains a nonzero sample.

Expand a completed call and choose **Download report** under **Call diagnostics** for the diagnostic timeline, sampled media counters, and PCM measurements. The report omits caller and roster identities, packet contents, and audio. Packet times are observations of authenticated packet counters sampled at five-second intervals. An entirely zero PCM capture appears as **No audio captured**. Calls recorded before diagnostics was installed keep their original status and WAV.

History rows list the phone numbers the recorder observed joining and show a waveform preview for each saved WAV. Expand a saved call and click or drag across the player waveform to seek. The player also supports keyboard seeking. Existing calls use their saved roster and waveform previews are generated from their original WAV files.

In **Settings → Transcription**, add an OpenRouter API key and enter a speech-to-text model ID. The default is `openai/whisper-large-v3-turbo`. A saved key takes precedence over `OPENROUTER_API_KEY`. Leave the key field blank when updating only the model. To transcribe, expand a saved call in **Call History** and choose **Transcribe → Generate transcript**. The server sends the WAV to OpenRouter on that click when there is no saved transcript. Recordings up to 25 MB are supported. The result is stored in `metadata.sqlite` and loads automatically the next time you open the call’s **Transcribe** tab.

Choose **Transcribe again** to send the recording to the currently configured model and update its saved transcript. The previous transcript stays visible until the new result is saved and remains available if the request fails.

## Installation

For an Ubuntu VPS, see [Install Call Recorder on an Ubuntu VPS](docs/installation.md).

## Run on Windows

Install Rust through rustup and put a 64-bit MinGW-w64 UCRT toolchain, CMake, and Ninja on PATH. The verified build uses Rust's GNU host with WinLibs. Use Node.js 22 to build the dashboard.

Run from the application directory in PowerShell 7.

```powershell
rustup toolchain install 1.100.0-x86_64-pc-windows-gnu --component rustfmt --component clippy
Set-Location web
npm ci
npm run build
Set-Location ..
$env:CMAKE_GENERATOR = 'Ninja'
$env:CALL_RECORDER_PASSWORD = Read-Host 'Call Recorder password' -MaskInput
cargo +1.100.0-x86_64-pc-windows-gnu run --locked
```

Open [Call Recorder](http://127.0.0.1:3030) and sign in as `recorder`. Use `CALL_RECORDER_PASSWORD` until you change it in **Settings → Dashboard password**. After a change, sign in again with the new password. The saved password takes precedence on subsequent starts and is stored as a salted hash. For remote access, use HTTPS at the public entry point.

Choose **Linked Accounts → Link account** and scan the QR from the phone's **WhatsApp → Linked devices → Link a device**. Under the account's settings, enter an international phone number or an explicit WhatsApp LID such as `12345@lid`. Save the allowlist, or turn on **Allow all numbers** to accept calls from any number. Turn on **Recording bot** to record eligible calls. Both settings apply to subsequent invites. Turning off **Allow all numbers** restores the saved list.

V1 has no unlink or re-pair action for a revoked session associated with an existing account.

Set `CALL_RECORDER_PORT` to change the loopback port and `CALL_RECORDER_DATA_DIR` to change the data directory. The default `./data` contains the metadata database, one SQLite session store per account, and WAV recordings. The metadata database stores transcripts and the OpenRouter key. Keep the directory and its backups private and outside `web/dist`.

## Verify

```powershell
$env:CMAKE_GENERATOR = 'Ninja'
cargo +1.100.0-x86_64-pc-windows-gnu fmt --check
cargo +1.100.0-x86_64-pc-windows-gnu test --locked
cargo +1.100.0-x86_64-pc-windows-gnu clippy --locked --all-targets -- -D warnings
Set-Location web
npm ci
npm run build
npx playwright install chromium
npm run test:e2e
```

The browser test uses synthetic accounts, call events, and a WAV fixture. It writes screenshots to `web/test-results`. The implementation plan records live WhatsApp results separately.
