# Kazbo Remote

An experimental Windows desktop host with a Chromium viewer. It streams the primary display over WebRTC through an existing Tailscale connection. The Windows user approves each session and can stop it at any time. Each launch permits one request from one configured Tailscale IPv4 address. Nobody can reconnect after the host exits without another launch and local approval.

## Build and synthetic verification

Use Windows x64 with Rust MSVC, the Windows SDK and the existing FFmpeg installation. The locked build embeds the three viewer files. Rebuild after any viewer changes.

```powershell
cargo build --locked -j 1
cargo fmt --check
cargo clippy --locked -j 1 --all-targets -- -D warnings
cargo test --locked -j 1
cargo test --locked -j 1 -- --include-ignored --test-threads=1 --nocapture
```

The last command includes isolated headless Chrome, synthetic FFmpeg patterns and GPU tests. It expects Chrome in Program Files and FFmpeg with libx264, D3D11 and NVENC on an absolute PATH entry. It does not invoke desktop acquisition or Windows input. Chrome tests use a temporary profile, an ephemeral loopback port and test-only viewer instrumentation. The native consent action is simulated. See the [wire contract](PROTOCOL.md).

## Performance builds

Build from a Windows x64 shell with Rust 2024 support and the MSVC toolchain. Install FFmpeg separately with the ddagrab filter and h264_nvenc encoder. Both builds require a supported NVIDIA GPU. Use separate output directories to keep both available.

```powershell
cargo build --release --locked --target-dir target/standard
cargo build --release --locked --features high-bandwidth --target-dir target/detail
```

Start with the standard build at 24 Mbps. The detail build targets 36 Mbps and can improve text clarity if the connection has enough spare capacity. Both target 60 fps, keep one frame of encoder buffer, pass D3D11 textures directly to NVENC and request immediate playout when supported. Open Stats in the viewer to check buffer delay, decode time, loss and freezes. Switch back to standard if the higher rate adds stutter. Stop before changing builds.

## Attended use after approval for a live trial

1. Check the two existing Tailscale IPv4 addresses and verify the Mac identity. The PC address must be assigned to the active adapter named Tailscale. Check that DXGI output 0 is the primary Windows display. This build assumes they match.
2. From the project directory on Windows, run `target\standard\release\kazbo-remote.exe <PC-IPv4> <Mac-IPv4>` with the actual addresses in that order and no angle brackets. Run as the signed-in user. Keep the topmost session window visible.
3. On that Mac, open the HTTP address shown by Windows in Chrome. Enter the eight digits within two minutes. After five wrong codes the host exits. A valid code closes the listener immediately and consumes the attempt.
4. Confirm the displayed Mac address on Windows and click **Allow screen and control** within 30 seconds. **STOP / Deny**, closing the window or **Ctrl + Alt + F10** ends access. Windows session changes also stop the host. The program fails closed if registration of the shortcut or session notifications fails.
5. Click the desktop in Chrome to control it. **Control + Option + Escape** releases input while leaving video open. **Stop** ends the session. Browser and macOS shortcuts can intercept keys. The host tracks pressed keys and buttons for release on disconnect.

## Boundaries and limitations

- Existing Tailscale connectivity is required. TCP 8787 serves the viewer and signaling on the selected adapter. WebRTC uses one ephemeral UDP port on that address. The host filters TCP peers and both directions of UDP by the configured Mac IP. No STUN or TURN service, port forwarding, firewall changes or background startup. Existing Tailscale routing may relay packets.
- Signaling uses HTTP inside the Tailscale tunnel. The app relies on that tunnel and the manually verified IP assignment for device identity. No independent TLS certificate or persistent device enrollment. Never expose the address through a proxy. If existing network policy blocks traffic, stop the trial.
- WebRTC uses DTLS/SRTP and SCTP. The host waits for a video track and both channels before starting the encoder. A missing heartbeat or stalled video ends the active session after five seconds. No audio, clipboard, file transfer, credentials, elevation or unattended mode.
- Native-size output 0 with cursor, 60 fps target, fixed 24 or 36 Mbps H.264 constrained baseline. Two pending encoded frames maximum at the Rust handoff. On overflow the worker discards dependent frames until a new keyframe. No dynamic bitrate, scaling, monitor selection or software fallback. See [video details](src/video/README.md) for the encoding path.
- Use a trusted FFmpeg executable. The host starts it only after consent and channel readiness and contains it in a kill-on-close Windows job. Assignment occurs immediately after spawn, leaving a short crash window. Use the visible stop controls for clean shutdown.
- Verify display alignment, stop controls, lock behavior, keyboard mapping, actual Tailscale routing and Mac decode performance before relying on it.

## License

[MIT](LICENSE). FFmpeg and GPU drivers are separate dependencies and are not distributed here.
