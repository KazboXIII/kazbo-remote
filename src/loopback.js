// Appended to the embedded viewer only in the Rust test binary.
// The PC uses an in-memory input sink. No DOM or OS input is injected.
new MutationObserver(() => console.log("QA", state.textContent, $("#notice").textContent))
  .observe(state, {childList: true});
code.value = "00000000";
const started = performance.now();
video.requestVideoFrameCallback((first) => {
  console.log("QA submit to first presented frame ms", Math.round(first - started));
  const before = video.getVideoPlaybackQuality();
  setTimeout(() => {
    const after = video.getVideoPlaybackQuality();
    console.log("QA first second frames", after.totalVideoFrames - before.totalVideoFrames,
      "drops", after.droppedVideoFrames - before.droppedVideoFrames);
  }, 1000);
});
form.requestSubmit();
const check = setInterval(() => {
  if (!current?.live || current.rtt == null) return;
  const quality = video.getVideoPlaybackQuality();
  const hardware = location.hash === "#nvenc";
  if (video.videoWidth !== (hardware ? 1920 : 320) ||
      quality.totalVideoFrames < (hardware ? 300 : 5)) return;
  clearInterval(check);
  console.log("QA playout negotiated", current.pc.remoteDescription.sdp.includes("rtp-hdrext/playout-delay"));
  console.log("QA decoded", video.videoWidth, video.videoHeight,
    "ping ms", current.rtt, "total", quality.totalVideoFrames,
    "dropped", quality.droppedVideoFrames, "media seconds", video.currentTime);
  current.pointer.send(JSON.stringify({type:"move", seq:1, x:.5, y:.25}));
  send(current, {type:"key", code:"KeyA", down:true});
  send(current, {type:"button", button:0, down:true, x:1, y:1});
  send(current, {type:"wheel", dx:0, dy:120});
  if (location.hash === "#silence") clearInterval(current.timer);
  if (location.hash === "#stop") setTimeout(() => send(current, {type:"stop"}), 200);
}, 25);
