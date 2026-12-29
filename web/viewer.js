"use strict";

const $ = selector => document.querySelector(selector);
const video = $("#screen"), stage = $("#stage"), form = $("#pair");
const state = $("#state"), stopButton = $("#stop"), footer = $("footer");
const code = $("#code"), metrics = $("#metrics");
let current = null;

function status(label, message = "") {
  state.textContent = label;
  $("#notice").textContent = message;
}

function send(session, message) {
  if (session?.control?.readyState !== "open") return;
  try {
    session.control.send(JSON.stringify(message));
  } catch {
    if (current === session) end("Control link lost.");
  }
}

function clearInput() {
  if (current) {
    current.keys.clear();
    current.buttons.clear();
    current.dx = current.dy = 0;
    send(current, {type: "release"});
  }
  $("#hint").textContent = "Click the desktop to control";
}

function release() {
  clearInput();
  video.blur();
}

function end(reason) {
  const session = current;
  if (!session) return;
  current = null;
  session.abort.abort();
  clearTimeout(session.deadline);
  clearInterval(session.timer);
  send(session, {type: "release"});
  send(session, {type: "stop"});
  session.pc?.close();
  video.srcObject = null;
  video.blur();
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  stage.hidden = footer.hidden = true;
  metrics.hidden = true;
  metrics.textContent = "";
  $("#stats").setAttribute("aria-expanded", "false");
  form.hidden = code.disabled = $("#connect").disabled = false;
  stopButton.disabled = true;
  state.classList.remove("live");
  status("Offline", reason);
  code.focus();
}

function resize() {
  if (!video.videoWidth || stage.hidden) return;
  const ratio = $("#scale").value === "fit"
    ? Math.min(stage.clientWidth / video.videoWidth, stage.clientHeight / video.videoHeight)
    : 1 / devicePixelRatio;
  video.style.width = video.videoWidth * ratio + "px";
  video.style.height = video.videoHeight * ratio + "px";
}
new ResizeObserver(resize).observe(stage);
video.onresize = resize;
$("#scale").onchange = resize;
$("#release").onclick = release;
stopButton.onclick = () => end("Session stopped.");
$("#full").onclick = async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await document.documentElement.requestFullscreen();
  } catch {
    $("#hint").textContent = "Fullscreen unavailable";
  }
};
document.onfullscreenchange = () => {
  $("#full").textContent = document.fullscreenElement ? "Exit fullscreen" : "Fullscreen";
};
$("#stats").onclick = event => {
  metrics.hidden = !metrics.hidden;
  event.currentTarget.setAttribute("aria-expanded", String(!metrics.hidden));
};

function gather(pc, signal) {
  if (pc.iceGatheringState === "complete") return Promise.resolve();
  return new Promise((resolve, reject) => {
    const timeout = setTimeout(() => finish(true), 5000);
    function finish(failed) {
      clearTimeout(timeout);
      pc.removeEventListener("icegatheringstatechange", check);
      signal.removeEventListener("abort", cancel);
      if (failed) reject(new Error("ICE incomplete"));
      else resolve();
    }
    const cancel = () => finish(true);
    function check() {
      if (pc.iceGatheringState === "complete") finish(false);
    }
    signal.addEventListener("abort", cancel);
    pc.addEventListener("icegatheringstatechange", check);
    if (signal.aborted) cancel();
  });
}

function ready(session) {
  if (current !== session || session.live || video.readyState < 2 || !video.srcObject ||
      session.control.readyState !== "open" || session.pointer.readyState !== "open") return;
  clearTimeout(session.deadline);
  session.live = true;
  form.hidden = true;
  stage.hidden = footer.hidden = false;
  status("Live");
  state.classList.add("live");
  $("#hint").textContent = "Click the desktop to control";
  resize();
}

async function measure(session) {
  if (session.measuring) return;
  session.measuring = true;
  try {
    const reports = await session.pc.getStats();
    if (current !== session) return;
    const parts = [session.rtt == null ? "RTT pending" : session.rtt + " ms RTT"];
    reports.forEach(report => {
      if (report.type !== "inbound-rtp" || report.kind !== "video") return;
      const last = session.previous;
      session.previous = report;
      if (video.videoWidth) parts.push(video.videoWidth + " × " + video.videoHeight);
      if (last && last.id === report.id && report.timestamp > last.timestamp) {
        const seconds = (report.timestamp - last.timestamp) / 1000;
        const frames = report.framesDecoded - last.framesDecoded;
        if (Number.isFinite(frames)) parts.push(Math.round(frames / seconds) + " fps decoded");
        const rate = (report.bytesReceived - last.bytesReceived) * 8 / seconds / 1e6;
        if (Number.isFinite(rate)) parts.push(rate.toFixed(2) + " Mbps");
        const emitted = report.jitterBufferEmittedCount - last.jitterBufferEmittedCount;
        const held = (report.jitterBufferDelay - last.jitterBufferDelay) * 1000 / emitted;
        if (emitted > 0 && Number.isFinite(held)) parts.push(held.toFixed(1) + " ms buffer");
        const lost = report.packetsLost - last.packetsLost;
        if (Number.isFinite(lost)) parts.push(Math.max(0, lost) + " lost this interval");
        const decode = (report.totalDecodeTime - last.totalDecodeTime) * 1000 / frames;
        if (frames > 0 && Number.isFinite(decode)) parts.push(decode.toFixed(1) + " ms decode");
      }
      if (Number.isFinite(report.freezeCount)) parts.push(report.freezeCount + " freezes");
      if (Number.isFinite(report.pliCount)) parts.push(report.pliCount + " refresh requests");
      if (Number.isFinite(report.framesDropped)) parts.push(report.framesDropped + " dropped");
    });
    metrics.textContent = parts.join("  ·  ");
  } catch {
    if (current === session) metrics.textContent = "Statistics unavailable";
  } finally {
    session.measuring = false;
  }
}

function heartbeat(session) {
  // Integer timestamps survive the host's JSON round trip exactly.
  const now = Math.round(performance.now());
  if (now - session.lastReply >= 5000) return end("PC stopped responding.");
  session.pings.push(now);
  send(session, {type: "ping", t: now});
  measure(session);
}

form.onsubmit = async event => {
  event.preventDefault();
  if (current || !form.reportValidity()) return;
  const [first, second] = location.hostname.split(".");
  if (first !== "100" || !(Number(second) >= 64 && Number(second) <= 127) ||
      !/^100\.\d+\.\d+\.\d+$/.test(location.hostname)) {
    return status("Offline", "Open the PC’s Tailscale IPv4 address.");
  }
  const session = current = {
    abort: new AbortController(), keys: new Set(), buttons: new Set(),
    seq: 0, dx: 0, dy: 0, pings: []
  };
  const pin = code.value;
  code.value = "";
  code.disabled = $("#connect").disabled = true;
  stopButton.disabled = false;
  status("Pairing", "Preparing a private connection…");
  try {
    const pc = session.pc = new RTCPeerConnection({iceServers: []});
    const receiver = pc.addTransceiver("video", {direction: "recvonly"});
    const codecs = RTCRtpReceiver.getCapabilities("video")?.codecs || [];
    const h264 = codecs.filter(c => c.mimeType.toLowerCase() === "video/h264" &&
      /packetization-mode=1/.test(c.sdpFmtpLine));
    h264.sort((a,b) => Number(/profile-level-id=42e0/i.test(b.sdpFmtpLine)) -
      Number(/profile-level-id=42e0/i.test(a.sdpFmtpLine)));
    if (h264.length && receiver.setCodecPreferences) receiver.setCodecPreferences(h264);
    const pointer = session.pointer = pc.createDataChannel("pointer", {ordered:false, maxRetransmits:0});
    const control = session.control = pc.createDataChannel("control", {ordered:true});
    const lost = () => { if (current === session) end("Connection closed. Pair again to reconnect."); };
    pc.onconnectionstatechange = () => {
      if (["failed","closed","disconnected"].includes(pc.connectionState)) lost();
    };
    for (const channel of [pointer, control]) channel.onclose = channel.onerror = lost;
    pointer.onopen = () => ready(session);
    control.onopen = () => {
      if (current !== session) return;
      session.lastReply = performance.now();
      session.timer = setInterval(() => heartbeat(session), 1000);
      heartbeat(session);
      ready(session);
    };
    control.onmessage = event => {
      if (current !== session || typeof event.data !== "string" || event.data.length > 512) return;
      try {
        const {type, t} = JSON.parse(event.data);
        const index = session.pings.indexOf(t);
        if (type !== "pong" || index < 0) return;
        session.pings.splice(0, index + 1);
        session.lastReply = performance.now();
        session.rtt = Math.max(0, Math.round(session.lastReply - t));
      } catch { /* Ignore malformed replies. */ }
    };
    pc.ontrack = event => {
      if (current !== session || event.track.kind !== "video") return;
      event.track.onended = lost;
      event.track.onmute = () => {
        if (current === session && session.live) {
          release();
          session.live = false;
          state.classList.remove("live");
          status("Paused");
          $("#hint").textContent = "Video interrupted · Input released";
          session.deadline = setTimeout(lost, 5000);
        }
      };
      event.track.onunmute = () => ready(session);
      if ("jitterBufferTarget" in event.receiver) event.receiver.jitterBufferTarget = 0;
      video.onplaying = () => ready(session);
      video.srcObject = new MediaStream([event.track]);
      video.play().catch(lost);
    };
    await pc.setLocalDescription(await pc.createOffer());
    await gather(pc, session.abort.signal);
    if (current !== session) return;
    status("Waiting", "Choose Allow on the Windows PC within 30 seconds.");
    session.deadline = setTimeout(() => end("Pairing timed out. Request a fresh code."), 40000);
    const response = await fetch("/pair", {
      method: "POST", headers: {"Content-Type":"application/json"},
      body: JSON.stringify({code:pin, sdp:pc.localDescription.sdp}),
      redirect:"error", credentials:"omit", cache:"no-store", signal:session.abort.signal
    });
    if (current !== session) return;
    if (!response.ok) return end(response.status === 408 ? "Approval timed out." : "Pairing rejected. Check the code and PC.");
    const answer = await response.json();
    if (current !== session) return;
    const candidates = answer.sdp.split(/\r?\n/).filter(line => line.startsWith("a=candidate:"));
    if (answer.type !== "answer" || !candidates.length ||
        candidates.some(line => line.split(/\s+/)[4] !== location.hostname)) return end("Unexpected host address.");
    status("Starting", "Waiting for video and controls…");
    await pc.setRemoteDescription(answer);
  } catch {
    if (current === session) end("Couldn’t connect. Check Tailscale and the Windows host.");
  }
};

function active() {
  return current?.live && document.activeElement === video && !document.hidden;
}

function position(event) {
  const rect = video.getBoundingClientRect();
  const clamp = value => Math.min(1, Math.max(0, value));
  return {x:clamp((event.clientX - rect.left) / rect.width),
          y:clamp((event.clientY - rect.top) / rect.height)};
}

video.onfocus = () => { $("#hint").textContent = "Controlling PC · Ctrl + Option + Esc to release"; };
video.onblur = () => {
  if (current && (current.keys.size || current.buttons.size || current.dx || current.dy)) clearInput();
  $("#hint").textContent = "Click the desktop to control";
};
window.addEventListener("blur", release);
window.addEventListener("pagehide", () => end("Session closed."));
document.addEventListener("visibilitychange", () => { if (document.hidden) release(); });
video.oncontextmenu = video.ondragstart = event => event.preventDefault();
video.onpointercancel = release;
video.onlostpointercapture = () => { if (current?.buttons.size) release(); };

video.onpointerdown = event => {
  if (!current?.live || event.button > 2) return;
  event.preventDefault();
  video.focus({preventScroll:true});
  video.setPointerCapture(event.pointerId);
  current.buttons.add(event.button);
  send(current, {type:"button", button:event.button, down:true, ...position(event)});
};
video.onpointerup = event => {
  if (!active() || !current.buttons.delete(event.button)) return;
  send(current, {type:"button", button:event.button, down:false, ...position(event)});
};
video.onpointermove = event => {
  if (!active() || current.pointer.bufferedAmount > 4096) return;
  try {
    current.pointer.send(JSON.stringify({type:"move", ...position(event), seq:++current.seq}));
  } catch { end("Pointer link lost."); }
};

video.addEventListener("wheel", event => {
  if (!active()) return;
  event.preventDefault();
  const unit = [1.2, 40, 120][event.deltaMode] ?? 1;
  const limit = value => Math.trunc(Math.min(1200, Math.max(-1200, value)));
  current.dx += event.deltaX * unit;
  current.dy += event.deltaY * unit;
  const dx = limit(current.dx), dy = limit(current.dy);
  current.dx %= 1;
  current.dy %= 1;
  if (dx || dy) send(current, {type:"wheel", dx, dy});
}, {passive:false});

video.onkeydown = video.onkeyup = event => {
  if (!active()) return;
  event.preventDefault();
  if (event.code === "Escape" && event.ctrlKey && event.altKey) return release();
  if (event.repeat || !event.code || event.code === "Unidentified") return;
  const down = event.type === "keydown";
  if (current.keys.has(event.code) === down) return;
  if (down) current.keys.add(event.code);
  else current.keys.delete(event.code);
  send(current, {type:"key", code:event.code, down});
  // macOS can suppress keyup for other keys while Command is held.
  if (!down && event.code.startsWith("Meta") && current?.keys.size) {
    current.keys.clear();
    current.buttons.clear();
    send(current, {type:"release"});
  }
};

