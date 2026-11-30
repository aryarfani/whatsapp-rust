# Install Call Recorder on an Ubuntu VPS

This guide runs Call Recorder on the VPS and opens the dashboard through an SSH tunnel. The app listens on `127.0.0.1:3030` on the VPS, so keep port 3030 private. These steps follow the repository’s build configuration. The Ubuntu VPS build and live WhatsApp calls still need verification.

## Build on the VPS

Copy or check out the full `whatsapp-rust` repository, including `call-recorder/`. The recorder builds against its parent workspace. If your local recorder changes are uncommitted, transfer that source along with the checkout.

Install [rustup](https://rust-lang.org/tools/install/) and [Node.js 22.12 or newer](https://nodejs.org/en/download/archive/v22). On the VPS, run:

```bash
sudo apt update
sudo apt install -y build-essential cmake ninja-build pkg-config libsqlite3-dev

cd ~/whatsapp-rust/call-recorder
rustup toolchain install 1.100.0
(cd web && npm ci && npm run build)
CMAKE_GENERATOR=Ninja cargo +1.100.0 build --release --locked
```

## Start the recorder

Run these commands in Bash as a non-root user from `~/whatsapp-rust/call-recorder`. The working directory matters because the app loads the frontend from `web/dist`.

```bash
export CALL_RECORDER_PORT=3030
export CALL_RECORDER_DATA_DIR="$HOME/.local/share/call-recorder"
umask 077
read -rsp 'Call Recorder password: ' CALL_RECORDER_PASSWORD
printf '\n'
export CALL_RECORDER_PASSWORD
./target/release/call-recorder
```

The data directory holds linked WhatsApp sessions, call history, WAVs, and dashboard settings. Keep the directory and its backups private because the metadata database holds the OpenRouter key. To migrate an existing installation, stop the old recorder and copy its entire data directory to the VPS before starting.

For unattended operation, run the same binary as a non-root systemd service. Set its working directory to the `call-recorder` directory and use an absolute path for `ExecStart` and `CALL_RECORDER_DATA_DIR`. Provide the initial `CALL_RECORDER_PASSWORD` through a protected service environment file. Once you change the password in Settings, the saved password takes precedence and the environment variable is optional. Ensure the service user can write to the data directory. [systemd execution environment](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)

## Open the dashboard

From your computer, open the SSH tunnel and leave it running. Use the same port on both sides because the app checks the request hostname and port. [OpenSSH port forwarding](https://man.openbsd.org/ssh.1#L)

```bash
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:3030:127.0.0.1:3030 ubuntu@YOUR_VPS_IP
```

Open [Call History](http://127.0.0.1:3030/history) and sign in as `recorder` with the password you set on the VPS. Under **Linked Accounts**, pair the WhatsApp account, configure allowed callers, and enable **Recording bot**.

## Serve a public HTTPS hostname

Terminate TLS in a reverse proxy that forwards the original `Host` to `127.0.0.1:3030`, and set `CALL_RECORDER_PUBLIC_HOST` to that lowercase hostname with no scheme, port or path (for example `recorder.example.com`). The app then also accepts that Host and `https://` same-origin requests. Without the variable only `127.0.0.1` and `localhost` on the app port are accepted.

Turn off proxy buffering for `/api/events`, which is a server-sent event stream, and set a long read timeout. Rate-limit requests at the proxy, because the dashboard is protected only by its password.
