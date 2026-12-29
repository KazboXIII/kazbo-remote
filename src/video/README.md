# Windows video worker

Call video::run only after local Allow, visible session UI and channel readiness.
Set stop on every exit and join the worker. The callback must return immediately.
The host owns a two-frame sync_channel and uses try_send. On overflow it drops
the incoming picture and sets request_idr. The worker then suppresses dependent
pictures until the next IDR. There is no second Rust frame queue.

## Requirements

- Windows with DXGI Desktop Duplication and an NVENC-capable display adapter.
  Output index 0, native dimensions, BGRA, cursor included, 60 Hz target.
  Confirm the input mapper targets this same output before a live session.
- Trusted ffmpeg.exe on an absolute PATH entry with ddagrab, h264_nvenc and FLV.
  Tested with the installed 9.0.2 full build. No downloads or software fallback.
- Existing windows-sys 0.61 with Win32_Foundation, Win32_Security,
  Win32_System_JobObjects and Win32_System_Threading. No additional crate.
- FFmpeg has no interactive stdin. Output goes only to a local pipe. An
  anonymous kill-on-close job contains the child after spawn. Failure to
  attach ends the session. An independent stop loop kills and reaps FFmpeg
  even if its stdout reader is blocked. Job assignment is post-spawn, so
  abrupt parent termination during that brief interval is a residual risk.

## Encoding and recovery

D3D11 textures feed NVENC directly. Constrained baseline, 24 Mbps CBR with 400 kbit VBV (36 Mbps with 600 kbit VBV for high-bandwidth), P3 ultra-low-latency preset with spatial AQ strength 6, no B pictures or lookahead. FLV is internal framing only.
Length-prefixed tags avoid a one-frame wait. Each emitted Annex B access
unit carries a monotonic microsecond timestamp based on source timing.
IDRs include SPS and PPS. The CLI cannot force an arbitrary running frame
to IDR. A 12-picture GOP provides a recovery point every 200 ms at 60 fps.
A stalled encoder or repeated drops can extend that interval.

No adaptive bitrate or resizing. Check negotiated H.264 level and link
capacity for native resolution. The synthetic D3D11 scaler probe failed
texture allocation, so the worker does not depend on that filter.

## Synthetic verification

The test build disables desktop capture. Run `cargo test --release --locked -- --include-ignored --test-threads=1 --nocapture` to include generated D3D11 and NVENC patterns and local Chrome loopback. Add `--features high-bandwidth` before the double dash for the higher rate. The loopback reports startup and first-second playback and deliberately interrupts the stream twice to test recovery. These measurements exclude the remote network and real input.
