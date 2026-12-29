# Kazbo Remote v1

One attended session per process. Host serves web/index.html and sibling static files on http://<Windows Tailscale IPv4>:8787/ to the configured Mac Tailscale IPv4 only. HTTP signaling relies on Tailscale tunnel encryption. Relative URLs only, no third-party scripts or assets. No cookies, persistence or URL tokens.

Browser creates RTCPeerConnection({iceServers:[]}), one recvonly video transceiver (prefer H264 packetization-mode=1, constrained baseline), and both data channels below BEFORE createOffer. Set local description, await complete ICE gathering (max 5 seconds), POST /pair same origin application/json {"code":"8 decimal digits as string","sdp":"localDescription.sdp"} once. No trickle. Host code expires in 120s, single use, five failures close. Local Allow within 30s required. Client should wait up to 40s. 200 JSON {"type":"answer","sdp":"..."} for setRemoteDescription. All failures non-200 (403 rejected, 400 invalid, 408 timeout); start over. Host ICE-lite, one UDP candidate on its Tailscale IP, accepts datagrams only from configured peer. DTLS/SRTP, SCTP. Browser initiates ICE checks. No WebRTC relay. Tailscale chooses its own route.

UTF-8 JSON per message. Browser creates "pointer" unordered maxRetransmits:0, sends {"type":"move","x":0.5,"y":0.5,"seq":1} with increasing integer seq starting 1. "control" ordered reliable sends:
- {"type":"button","button":0,"down":true,"x":0.5,"y":0.5} DOM buttons 0/1/2 left/middle/right
- {"type":"wheel","dx":0,"dy":120} signed integers wheel units (120 per notch, positive down/right, max abs 1200)
- {"type":"key","code":"KeyA","down":true} physical KeyboardEvent.code, ignore repeats
- {"type":"release"} on blur/hidden, release all held keys/buttons
- {"type":"ping","t":123.45} every second, host replies {"type":"pong","t":123.45}; host stops after 5s without heartbeat once open
- {"type":"stop"} then close. Host closes connection on local stop.

Coordinates normalized [0,1] relative to actual video excluding bars. Maximum 512 bytes per message. No clipboard, audio, files or commands.

## Rust contract for src/video/mod.rs
Provide pub struct Frame { pub data: Vec<u8>, pub timestamp_us: u64 } one complete Annex B H264 access unit, monotonic microseconds from stream start. Include SPS/PPS on IDR. Constrained baseline, no B frames, periodic IDR. Provide blocking
```
pub fn run(stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
           request_idr: std::sync::Arc<std::sync::atomic::AtomicBool>,
           emit: impl FnMut(Frame) + Send + 'static) -> Result<(), String>
```
Host spawns after Allow + channels ready only. Check stop frequently, swap request_idr false to consume. Host owns a two-frame bounded handoff, drops on overload and requests IDR. Tests must never call real run.
