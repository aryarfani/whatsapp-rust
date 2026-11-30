# Call Recorder UI Design Guidelines

Last updated 2026-11-27. These guidelines govern the local WhatsApp Call Recorder dashboard. Update them alongside any change to shared components, status labels, or page behavior. The [implementation plan](superpowers/plans/2026-11-27-call-recorder-dashboard.md) owns the technical contracts and rollout checks.

## Visual direction

Use a low-glare dark interface with cool charcoal surfaces, crisp borders, and a restrained indigo accent. Keep operator actions close to the account or call they affect. Use the mockups for visual hierarchy and spacing. Use the written guidelines for interaction, live states, and responsive behavior.

- [Linked Accounts and Call History mockup](images/call-recorder-pages.png)
- [Call History with an active call mockup](images/call-recorder-active-call.png)

## Foundations

| Token | Initial value | Use |
| --- | --- | --- |
| Canvas | `#0B0F18` | Page background |
| Sidebar | `#101521` | Persistent navigation |
| Surface | `#151B27` | Tables, account lists, pairing panel |
| Border | `#2C3547` | Panel and row separation |
| Control border | `#66758C` | Inputs and controls that need a visible outline |
| Text | `#EFF2F8` | Headings and body |
| Muted text | `#ACB7CA` | Labels, timestamps, and secondary text |
| Primary fill | `#444CDF` | Primary action with light text |
| Accent | `#A8AEFF` | Selected navigation, focus ring, and waveform progress |
| Success | `#83E6A0` | Connected and saved |
| Attention | `#FFBF73` | Waiting for audio and missed operational opportunities |
| Live and error | `#FDA4AF` | Recording and failed states, paired with specific labels |

- Use **Geist** for the interface with a sans-serif fallback. Use 28–32 px page titles, 18–20 px section headings, 14 px body and table text, and 12–13 px supporting text. Use tabular figures for timers and durations.
- Use a 4, 8, 12, 16, 24, 32 px spacing scale. Start with a 224 px sidebar, 32 px desktop page gutters, 10–12 px panel radii, and 46–52 px table rows.
- Use one line-icon family and consistent 16–20 px icon sizing. Give icon-only controls an accessible name and a visible keyboard focus state. Pair status colors with readable text.
- Keep motion brief and functional. Honor reduced-motion preferences. Display live status with a steady dot and a readable label.

## Navigation and layout

The shared desktop sidebar contains **Linked Accounts**, **Call History**, and **Settings**. Highlight the current route visually and expose it with `aria-current="page"`. At narrow widths, move these entries into a labeled top navigation. Stack account rows, active-call rows, and playback controls as space narrows. Preserve every core action at 390 px and avoid document-level horizontal scrolling.

### Linked Accounts

Show each account’s name, number, connection state, and **Recording bot** switch. An account can be connected with recording off. A newly linked account starts with its switch off. Turning it off during a call lets that call finish and keeps the account connected.

Use **Link account** to open a closable pairing panel. Show the QR code with the path **WhatsApp → Linked devices → Link a device**. Show **Waiting for scan**, **QR expired**, or the specific connection error as appropriate. Replace the QR when it rotates and close the panel after connection. Put the **Allow all numbers** switch, caller allowlist, and **Retry connection** with the relevant account. Disable allowlist editing while all numbers are allowed and preserve the saved list for when the switch is turned off. Report a failed toggle save next to its control and restore the last confirmed value.

### Call History

Place **Active calls** above completed history when matching calls exist. Use one compact row per call with account, caller or group label, participant count where known, elapsed time, and status. Maintain the same row layout with one or several calls. Show **Bot muted** only when confirmed. Keep the live timer out of screen-reader live announcements.

Apply **All accounts** or the selected account filter to active and completed calls. For an identified group, show its available display name. Fall back to **Group call**. Count unique people in the roster, including the bot, and explain the count in accessible text. Omit the count until known. Use a detail view or expandable row for the available roster.

Show completed rows with started time, account, caller or group, duration, and outcome. Show one mixed WAV for a saved call. An expanded saved row provides **Play recording**, a keyboard-operable seek control with elapsed and total times, and **Download WAV**. Use the real recording for any waveform and a plain seek control while waveform data is unavailable. Keep playback paused on open. Apply the account filter to the list without discarding playback state unnecessarily.

Place **Call diagnostics** and **Transcribe** tabs below the player on saved calls. Open to diagnostics initially and keep the player visible while switching tabs. In **Transcribe**, show a compact **Call transcript** card with **Generate transcript** and the OpenRouter disclosure. Send the audio only on explicit button activation, show progress while it runs, and display the returned transcript or retryable error in the same panel. Calls without a saved WAV show diagnostics directly.

### Settings

Show **Transcription** and **Dashboard password** as separate forms. Align labels and help text on the left and controls on the right. Stack labels above controls on narrow screens. Show the configured key status beside an empty replacement field. Leave a saved key in place when only the model changes. Require the current password and confirmation of the new password, then prompt the operator to sign in again after a successful change.

## Status labels

| Label | Display when |
| --- | --- |
| Joining | An eligible invite is being accepted or media is being established |
| Waiting for audio | Media is connected and no PCM has been written |
| Recording now | At least one PCM buffer has been written |
| Saving | The session ended and the WAV is being finalized |
| Saved | A completed WAV passed finalization and is available |
| No audio | The session ended before any PCM was written |
| Failed | Admission, media, or file finalization failed |
| Bot busy | An otherwise eligible invite arrived while that bot account had a recording slot occupied |
| Reconnecting | The dashboard event connection or the affected WhatsApp connection has dropped. Identify which in the adjacent text |

## Check before merging a UI change

- Review both routes at 1440 px, 768 px, and 390 px, including keyboard navigation and visible focus.
- Check QR loading, rotation, expiration, cancellation, and success. Check account toggle pending, saved, and failed states.
- Inspect zero, one, and multiple active calls. Include a named group, an unnamed group, a changing roster, and no available roster.
- Exercise empty history, a saved file, an audio error, and unavailable playback on **No audio** and **Bot busy** rows.
- Update this guide when a shared token, component, status label, or interaction changes. Update the reference images when their visual direction changes materially.
