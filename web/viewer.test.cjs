// Run with Node and an existing Playwright installation on NODE_PATH.
// All requests are intercepted. No listener, host, physical input or desktop video.
const { chromium } = require("playwright");
const assert = require("node:assert/strict");
const path = require("node:path");

async function test(browser) {
  const page = await browser.newPage({ viewport:{width:1280,height:800}, serviceWorkers:"block" });
  page.setDefaultTimeout(3500);
  const errors = [], offers = [];
  page.on("pageerror", e => errors.push(e.message));
  let response = 403, candidate = "100.64.0.1";
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== "http://100.64.0.1:8787") return route.abort();
    if (url.pathname === "/pair") {
      offers.push(route.request().postDataJSON());
      return route.fulfill({status:response, json:{type:"answer",sdp:"a=candidate:1 1 UDP 1 "+candidate+" 5000 typ host"}});
    }
    const file = {"/":"index.html","/viewer.js":"viewer.js","/viewer.css":"viewer.css"}[url.pathname];
    return file ? route.fulfill({path:path.join(__dirname,file),headers:{
      "Content-Security-Policy":"default-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'"
    }}) : route.abort();
  });
  await page.addInitScript(() => {
    window.sent = [];
    window.support = [typeof RTCPeerConnection,typeof RTCRtpReceiver];
    const NativePeer = RTCPeerConnection;
    window.RTCPeerConnection = class {
      constructor(config) {
        window.pc = this;
        this.config = config;
        this.iceGatheringState = "complete";
      }
      addTransceiver(kind, options) {
        this.transceiver = [kind, options];
        this.native = new NativePeer({iceServers:[]});
        return this.native.addTransceiver(kind,options);
      }
      createDataChannel(label, options) {
        return this[label] = {options, readyState:"connecting", bufferedAmount:0,
          send(raw) {
            const message = JSON.parse(raw);
            sent.push({label,...message});
            if (message.type === "ping") this.onmessage({data:JSON.stringify({...message,type:"pong"})});
          }};
      }
      async createOffer() {
        // Validate Chrome codec selection without starting ICE or opening a socket.
        const offer = await this.native.createOffer();
        this.native.close();
        this.h264 = /H264\/90000/i.test(offer.sdp);
        return {type:"offer",sdp:"fixture"};
      }
      async setLocalDescription(offer) {this.localDescription = offer;}
      async setRemoteDescription() {
        const canvas = document.createElement("canvas");
        canvas.width = 1920;
        canvas.height = 1080;
        const ctx = canvas.getContext("2d");
        this.paint = setInterval(() => {
          ctx.fillStyle = "#25475e";
          ctx.fillRect(0,0,1920,1080);
          ctx.fillStyle = "white";
          ctx.fillRect(performance.now() % 1800,500,100,100);
        }, 50);
        this.track = canvas.captureStream(20).getVideoTracks()[0];
        this.ontrack({track:this.track,receiver:{}});
        for (const channel of [this.control,this.pointer]) {
          channel.readyState = "open";
          channel.onopen();
        }
      }
      async getStats() {
        const t = performance.now();
        return [{type:"inbound-rtp",kind:"video",id:"fixture",timestamp:t,
          bytesReceived:t*1000, framesDecoded:t*.02, totalDecodeTime:t*.00004, framesDropped:2}];
      }
      close() {clearInterval(this.paint);this.closed = true;}
    };
  });
  await page.goto("http://100.64.0.1:8787/");
  const capture = async name => {
    if (process.env.QA_DIR) await page.screenshot({path:path.join(process.env.QA_DIR,name+".png")});
  };
  await capture("pair");
  assert.deepEqual(await page.evaluate(()=>support),["function","function"]);
  const pair = async () => {
    await page.fill("#code","01234567");
    await page.click("#connect");
  };
  await pair();
  await page.waitForSelector("#notice:text('rejected')");
  assert.equal(await page.inputValue("#code"),"");
  response = 200;
  await pair();
  await page.waitForSelector("#state.live");
  assert(await page.evaluate(()=>pc.h264));
  assert.deepEqual(offers,[{code:"01234567",sdp:"fixture"},{code:"01234567",sdp:"fixture"}]);
  assert.deepEqual(await page.evaluate(()=>[pc.config,pc.transceiver,pc.pointer.options,pc.control.options]),
    [{iceServers:[]},["video",{direction:"recvonly"}],{ordered:false,maxRetransmits:0},{ordered:true}]);
  const messages = () => page.evaluate(()=>sent.filter(m=>m.type!=="ping"));
  const rect = await page.locator("video").boundingBox();
  await page.mouse.click(rect.x+rect.width/2,rect.y+rect.height/2);
  await page.mouse.move(rect.x+rect.width*.75,rect.y+rect.height/2);
  await page.mouse.wheel(0,100);
  await page.keyboard.down("Control");
  await page.keyboard.down("a");
  await page.keyboard.down("a");
  await page.keyboard.up("a");
  await page.mouse.down({button:"right"});
  await page.evaluate(()=>window.dispatchEvent(new Event("blur")));
  const data = await messages();
  assert.equal(data.at(-1).type,"release");
  assert.equal(data.at(-2).button,2);
  assert.deepEqual(data.filter(m=>m.type==="key").map(m=>[m.code,m.down]),
    [["ControlLeft",true],["KeyA",true],["KeyA",false]]);
  assert(data.some(m=>m.type==="wheel" && m.dy===120));
  assert(data.some(m=>m.label==="pointer" && m.seq===1 && Math.abs(m.x-.75)<.002));
  assert(Math.abs(data[0].y-.5)<.002);
  await page.mouse.up({button:"right"});
  await page.keyboard.up("Control");
  await page.click("video");
  await page.keyboard.down("Alt");
  await page.evaluate(()=>pc.track.onmute());
  assert.equal(await page.textContent("#state"),"Paused");
  assert.equal((await messages()).at(-1).type,"release");
  await page.keyboard.up("Alt");
  await page.evaluate(()=>pc.track.onunmute());
  await page.click("video");
  await page.keyboard.press("Control+Alt+Escape");
  assert.equal((await messages()).at(-1).type,"release");
  await page.click("#stats");
  await page.waitForSelector("#metrics:text('20 fps decoded')");
  assert.match(await page.textContent("#metrics"),/ms RTT.*8.00 Mbps.*2.0 ms decode.*2 dropped/);
  await page.click("#full");
  await page.waitForFunction(()=>document.fullscreenElement !== null);
  await page.click("#full");
  await page.waitForFunction(()=>document.fullscreenElement === null);
  await page.selectOption("#scale","native");
  assert.equal((await page.locator("video").boundingBox()).width,1920);
  await page.selectOption("#scale","fit");
  for (const [width,height] of [[1470,956],[390,844],[320,568],[844,390]]) {
    await page.setViewportSize({width,height});
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve()))));
    const bounds = await page.locator("#stop").boundingBox();
    assert(bounds.x + bounds.width <= width && bounds.y >= 0);
    assert(await page.evaluate(()=>document.documentElement.scrollWidth <= innerWidth &&
      document.querySelector("video").clientWidth <= innerWidth));
    if (width===390) await capture("live");
  }
  await page.click("video");
  await page.keyboard.down("Shift");
  await page.evaluate(()=>{pc.connectionState="disconnected";pc.onconnectionstatechange();});
  assert.deepEqual((await messages()).slice(-3).map(m=>m.type),["key","release","stop"]);
  assert(await page.evaluate(()=>pc.closed && !document.querySelector("video").srcObject));
  await pair();
  await page.waitForSelector("#state.live");
  await page.click("#stop");
  assert.equal((await messages()).at(-1).type,"stop");
  candidate = "192.0.2.1";
  await pair();
  await page.waitForSelector("#notice:text('Unexpected host address')");
  assert(await page.evaluate(()=>pc.closed && !pc.track));
  await page.route("**/pair", route => route.abort());
  await pair();
  await page.waitForSelector("#notice:text('Couldn’t connect')");
  assert(await page.evaluate(()=>pc.closed && !pc.track));
  assert.deepEqual(errors,[]);
  console.log("PASS pairing, synthetic playback, channel options, input, releases, stats, fullscreen, scaling, four viewports and stop");
}
(async () => {
  const browser = await chromium.launch({channel:"chrome",headless:true});
  try { await test(browser); } finally { await browser.close(); }
})().catch(error=>{console.error(error);process.exitCode=1;});
