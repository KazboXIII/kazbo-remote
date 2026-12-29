use super::*;
use input::{Action, Controller, Reply};
use std::{
    net::UdpSocket,
    sync::{
        atomic::AtomicBool,
        mpsc::{self, SyncSender},
    },
};
use str0m::{
    Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig,
    change::{SdpAnswer, SdpOffer},
    media::{MediaKind, MediaTime},
    net::{Protocol, Receive},
};
use video::Frame;

pub fn answer(socket: &UdpSocket, offer: SdpOffer) -> Result<(Rtc, SdpAnswer)> {
    let mut rtc = RtcConfig::new()
        .clear_codecs()
        .enable_h264(true)
        // Request immediate presentation only when the viewer offers this extension.
        .set_extension(5, str0m::rtp::Extension::PlayoutDelay)
        .set_ice_lite(true)
        .build(Instant::now());
    rtc.add_local_candidate(Candidate::host(socket.local_addr()?, "udp")?)
        .ok_or("invalid candidate")?;
    let answer = rtc.sdp_api().accept_offer(offer)?;
    Ok((rtc, answer))
}

pub fn live(rtc: Rtc, socket: UdpSocket, peer: IpAddr, state: Arc<AtomicU8>) -> Result<()> {
    drive(
        rtc,
        socket,
        peer,
        state,
        input::windows,
        |stop, refresh, tx| {
            let idr = refresh.clone();
            video::run(stop, refresh, move |frame| {
                if tx.try_send(frame).is_err() {
                    idr.store(true, SeqCst)
                }
            })
        },
    )
}

#[derive(Default)]
struct Capture {
    stop: Arc<AtomicBool>,
    refresh: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<std::result::Result<(), String>>>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

// Wake the transport as soon as an encoded frame becomes available. Never
// block the encoder or grow its two-frame queue under network pressure.
pub struct FrameSender {
    queue: SyncSender<Frame>,
    wake: mio::Waker,
}
impl FrameSender {
    pub fn try_send(&self, frame: Frame) -> std::result::Result<(), mpsc::TrySendError<Frame>> {
        self.queue.try_send(frame)?;
        // A failed notification is bounded by the poll timeout below.
        let _ = self.wake.wake();
        Ok(())
    }
}

pub fn drive(
    mut rtc: Rtc,
    socket: UdpSocket,
    peer: IpAddr,
    state: Arc<AtomicU8>,
    sink: impl FnMut(Action) -> io::Result<()>,
    produce: impl FnOnce(
        Arc<AtomicBool>,
        Arc<AtomicBool>,
        FrameSender,
    ) -> std::result::Result<(), String>
    + Send
    + 'static,
) -> Result<()> {
    let mut capture = Capture::default();
    let seen = std::cell::Cell::new(false);
    let mut sink = sink;
    let mut controls = Controller::new(|action| {
        // A stop may race a button message between its move and its press.
        if matches!(action, Action::Key(_, false) | Action::Button(_, false))
            || (seen.get() && state.load(SeqCst) == ACTIVE)
        {
            sink(action)
        } else {
            Err(io::Error::other("session not ready"))
        }
    });
    // FFmpeg can emit two frames together at startup. One extra slot avoids
    // losing the reference chain while the first picture is being packetized.
    let (queue, rx) = mpsc::sync_channel::<Frame>(2);
    let mut poll = mio::Poll::new()?;
    let mut events = mio::Events::with_capacity(8);
    let tx = FrameSender {
        queue,
        wake: mio::Waker::new(poll.registry(), mio::Token(1))?,
    };
    let mut start = Some((tx, produce));
    let (mut pointer, mut control, mut video) = (None, None, None);
    let mut deadline = Instant::now() + Duration::from_secs(15);
    let mut video_deadline = deadline;
    let mut buf = [0; 65536];
    let local = socket.local_addr()?;
    socket.set_nonblocking(true)?;
    let mut socket = mio::net::UdpSocket::from_std(socket);
    poll.registry()
        .register(&mut socket, mio::Token(0), mio::Interest::READABLE)?;
    while state.load(SeqCst) == ACTIVE
        && rtc.is_alive()
        && Instant::now() < deadline
        && Instant::now() < video_deadline
    {
        match rtc.poll_output()? {
            Output::Transmit(t) => {
                if t.destination.ip() == peer {
                    socket.send_to(&t.contents, t.destination)?;
                }
            }
            Output::Event(event) => match event {
                Event::IceConnectionStateChange(IceConnectionState::Disconnected)
                | Event::ChannelClose(_) => break,
                Event::MediaAdded(m) if m.kind == MediaKind::Video && video.is_none() => {
                    let writer = rtc.writer(m.mid).ok_or("video unavailable")?;
                    let pt = writer
                        .payload_params()
                        .find(|p| {
                            let fmt = p.spec().format;
                            fmt.packetization_mode == Some(1)
                                && fmt.profile_level_id.is_some_and(|v| v >> 16 == 0x42)
                        })
                        .ok_or("H264 baseline packetization mode 1 required")?
                        .pt();
                    video = Some((m.mid, pt));
                }
                Event::MediaAdded(_) => return Err("expected only one video track".into()),
                Event::KeyframeRequest(_) => capture.refresh.store(true, SeqCst),
                Event::ChannelOpen(id, label) => match label.as_str() {
                    "pointer" if pointer.is_none() => pointer = Some(id),
                    "control" if control.is_none() => control = Some(id),
                    _ => return Err("unexpected data channel".into()),
                },
                Event::ChannelData(d) => {
                    if d.binary || (Some(d.id) != pointer && Some(d.id) != control) {
                        break;
                    }
                    if state.load(SeqCst) != ACTIVE {
                        break;
                    }
                    match controls.handle(Some(d.id) == pointer, &d.data)? {
                        Reply::Stop => break,
                        Reply::Pong(t) => {
                            deadline = Instant::now() + Duration::from_secs(5);
                            let pong = serde_json::json!({"type":"pong","t":t}).to_string();
                            if !rtc
                                .channel(d.id)
                                .ok_or("closed channel")?
                                .write(false, pong.as_bytes())?
                            {
                                break;
                            }
                        }
                        Reply::None => {}
                    }
                }
                _ => {}
            },
            Output::Timeout(at) => {
                if pointer.is_some()
                    && control.is_some()
                    && video.is_some()
                    && let Some((tx, produce)) = start.take()
                {
                    deadline = Instant::now() + Duration::from_secs(5);
                    video_deadline = deadline;
                    let (stop, refresh) = (capture.stop.clone(), capture.refresh.clone());
                    capture.worker = Some(thread::spawn(move || produce(stop, refresh, tx)));
                }
                if capture.worker.as_ref().is_some_and(|w| w.is_finished()) {
                    capture
                        .worker
                        .take()
                        .unwrap()
                        .join()
                        .map_err(|_| "encoder panicked")??;
                    break;
                }
                if let Some((mid, pt)) = video
                    && let Ok(frame) = rx.try_recv()
                {
                    rtc.writer(mid)
                        .ok_or("video closed")?
                        .playout_delay(MediaTime::from_micros(0), MediaTime::from_micros(0))
                        .write(
                            pt,
                            Instant::now(),
                            MediaTime::from_micros(frame.timestamp_us),
                            frame.data,
                        )?;
                    seen.set(true);
                    video_deadline = Instant::now() + Duration::from_secs(5);
                    continue;
                }
                let now = Instant::now();
                if now >= at {
                    rtc.handle_input(Input::Timeout(now))?;
                    continue;
                }
                match socket.recv_from(&mut buf) {
                    Ok((n, source)) if source.ip() == peer => {
                        if let Ok(contents) = buf[..n].try_into() {
                            rtc.handle_input(Input::Receive(
                                Instant::now(),
                                Receive {
                                    proto: Protocol::Udp,
                                    source,
                                    destination: local,
                                    contents,
                                },
                            ))?;
                        }
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        // Recheck both sources on every wake. Bound local Stop even
                        // when the peer and capture worker are completely idle.
                        let wait = at
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(5));
                        match poll.poll(&mut events, Some(wait)) {
                            Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                                return Err(e.into());
                            }
                            _ => {}
                        }
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    Ok(())
}
#[test]
#[ignore = "local UDP scheduling microbenchmark; no capture or real input"]
fn synthetic_udp_wake() -> io::Result<()> {
    for polling in [false, true] {
        let listener = UdpSocket::bind("127.0.0.1:0")?;
        let destination = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let mut listener = mio::net::UdpSocket::from_std(listener);
        let mut poll = mio::Poll::new()?;
        let mut events = mio::Events::with_capacity(4);
        if polling {
            poll.registry()
                .register(&mut listener, mio::Token(0), mio::Interest::READABLE)?;
        }
        let source = UdpSocket::bind("127.0.0.1:0")?;
        let (go, ready) = mpsc::sync_channel::<u64>(0);
        let epoch = Instant::now();
        let sender = thread::spawn(move || {
            while let Ok(delay) = ready.recv() {
                thread::sleep(Duration::from_micros(delay));
                source
                    .send_to(
                        &(epoch.elapsed().as_micros() as u64).to_le_bytes(),
                        destination,
                    )
                    .unwrap();
            }
        });
        let mut times = Vec::new();
        for i in 0..160 {
            go.send(200 + i * 73 % 1500).unwrap();
            let mut buf = [0; 8];
            let until = Instant::now() + Duration::from_secs(1);
            loop {
                assert!(Instant::now() < until);
                match listener.recv_from(&mut buf) {
                    Ok((8, _)) => {
                        times.push(epoch.elapsed().as_micros() as u64 - u64::from_le_bytes(buf));
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        if polling {
                            poll.poll(&mut events, Some(Duration::from_millis(5)))?
                        } else {
                            thread::sleep(Duration::from_millis(1))
                        }
                    }
                    unexpected => panic!("{unexpected:?}"),
                }
            }
        }
        drop(go);
        sender.join().unwrap();
        times.sort_unstable();
        eprintln!(
            "UDP local poll={polling} median {} us, p95 {} us",
            times[80], times[151]
        );
    }
    Ok(())
}
