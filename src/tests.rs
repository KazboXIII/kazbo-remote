use super::*;
use input::{Action::*, Controller};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::OnceLock,
};

pub fn fixture(js: &str) -> &'static str {
    static SCRIPT: OnceLock<String> = OnceLock::new();
    SCRIPT.get_or_init(|| {
        let js = js
            .replace(
                "if (first !== \"100\"",
                "if (location.hostname !== '127.0.0.1' && (first !== \"100\"",
            )
            .replace(
                ".test(location.hostname)) {",
                ".test(location.hostname))) {",
            );
        js + "\n" + include_str!("loopback.js")
    })
}

#[test]
fn deny_unsafe_addresses() {
    for args in [
        ["127.0.0.1", "100.64.1.1"],
        ["0.0.0.0", "100.64.1.1"],
        ["100.64.1.1", "100.64.1.1"],
        ["100.64.1.1", "100.128.0.1"],
    ] {
        assert!(addresses(&args.map(String::from)).is_err());
    }
    assert!(addresses(&["100.64.0.1".into(), "100.127.1.1".into()]).is_ok())
}
#[test]
fn input_validation_and_release() {
    let mut out = vec![];
    {
        let mut c = Controller::new(|a| {
            out.push(a);
            Ok(())
        });
        let m = br#"{"type":"move","x":0.5,"y":0.25,"seq":2}"#;
        assert!(c.handle(false, m).is_err());
        c.handle(true, m).unwrap();
        c.handle(true, m).unwrap();
        assert!(
            c.handle(true, br#"{"type":"move","x":2,"y":0,"seq":3}"#)
                .is_err()
        );
        assert!(
            c.handle(false, br#"{"type":"wheel","dx":0,"dy":-2147483648}"#)
                .is_err()
        );
        assert!(c.handle(false, &[0; 513]).is_err());
        for _ in 0..2 {
            c.handle(false, br#"{"type":"key","code":"ControlLeft","down":true}"#)
                .unwrap();
        }
        c.handle(false, br#"{"type":"release"}"#).unwrap();
    }
    assert_eq!(out, [Move(32768, 16384), Key(29, true), Key(29, false)])
}
#[test]
fn reject_cross_origin_and_lock_out_bad_codes() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(AtomicU8::new(WAIT));
    let worker = state.clone();
    let t = thread::spawn(move || {
        signal::listen(
            listener,
            Ipv4Addr::LOCALHOST,
            "00000000".into(),
            worker,
            |_, _, _, _| panic!("unexpected session"),
        )
    });
    for i in 0..6 {
        let mut stream = TcpStream::connect(addr).unwrap();
        let origin = if i == 0 {
            "invalid".into()
        } else {
            addr.to_string()
        };
        let body = r#"{"code":"00000001","sdp":""}"#;
        write!(stream,"POST /pair HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with(if i == 0 {
            "HTTP/1.1 400"
        } else {
            "HTTP/1.1 403"
        }));
    }
    t.join().unwrap().unwrap();
    assert_eq!(state.load(SeqCst), WAIT);
}

#[test]
#[ignore = "isolated headless Chrome and FFmpeg synthetic loopback"]
fn chrome_loopback() -> Result<()> {
    browser("stop")
}

#[test]
#[ignore = "isolated Chrome, synthetic D3D11 upload and NVENC, local stop"]
fn chrome_nvenc() -> Result<()> {
    browser("nvenc")
}

// Exercise the worker's real encoding path without exposing a production
// switch for synthetic pairing. Parser unit tests also run in this namespace.
#[path = "video/avc.rs"]
mod avc;
#[path = "video/job.rs"]
mod job;
#[path = "video/pipeline.rs"]
mod pipeline;
use video::Frame;

#[test]
#[ignore = "isolated Chrome, suppress heartbeat while input held"]
fn chrome_heartbeat_timeout() -> Result<()> {
    browser("silence")
}

fn browser(mode: &'static str) -> Result<()> {
    let hardware = mode == "nvenc";
    let pattern = pipeline::command()?
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
            "-frames:v",
            "1",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-profile:v",
            "baseline",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output()?;
    assert!(pattern.status.success() && !pattern.stdout.is_empty());
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let profile = tempfile::tempdir()?;
    let state = Arc::new(AtomicU8::new(WAIT));
    let worker = state.clone();
    let mut chrome = Command::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .args([
            "--headless=new",
            "--no-first-run",
            "--disable-background-networking",
            "--disable-sync",
            "--no-default-browser-check",
            "--disable-extensions",
            "--enable-logging=stderr",
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ])
        .arg(format!("http://{addr}/#{mode}"))
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    let task = thread::spawn(move || {
        let mut actions = Vec::new();
        let mut local_stop = None;
        let mut first_input = None;
        let stop_local = worker.clone();
        signal::listen(
            listener,
            Ipv4Addr::LOCALHOST,
            "00000000".into(),
            worker,
            |rtc, socket, peer, gate| {
                session::drive(
                    rtc,
                    socket,
                    peer,
                    gate,
                    |a| {
                        actions.push(a);
                        first_input.get_or_insert_with(Instant::now);
                        if hardware
                            && local_stop.is_none()
                            && actions.contains(&Wheel(0, 120))
                            && actions.contains(&Move(32768, 16384))
                        {
                            local_stop = Some(Instant::now());
                            stop_local.store(STOP, SeqCst);
                        }
                        Ok(())
                    },
                    move |stop, refresh, tx| {
                        if hardware {
                            let mut cmd = pipeline::command()?;
                            cmd.args([
                                "-init_hw_device",
                                "d3d11va=gpu",
                                "-filter_hw_device",
                                "gpu",
                                "-probesize",
                                "32",
                                "-analyzeduration",
                                "1",
                                "-readrate",
                                "1",
                                "-readrate_initial_burst",
                                "0.001",
                                "-f",
                                "lavfi",
                                "-i",
                                "testsrc2=s=1920x1080:r=60:duration=12",
                                "-vf",
                                "format=bgra,hwupload",
                            ]);
                            pipeline::encode(&mut cmd);
                            let idr = refresh.clone();
                            let mut count = 0;
                            let mut drops = 0;
                            let mut recovery = None;
                            let mut last_pts = None;
                            let mut forced = 0;
                            return pipeline::stream(
                                cmd,
                                stop,
                                refresh,
                                move |frame| {
                                    count += 1;
                                    let pts = frame.timestamp_us;
                                    if let Some(at) = recovery.take() {
                                        assert!(
                                            frame
                                                .data
                                                .windows(5)
                                                .any(|n| n[..4] == [0, 0, 0, 1] && n[4] & 31 == 5)
                                        );
                                        eprintln!(
                                            "after dropped picture, IDR at +{} us source time",
                                            pts - at
                                        );
                                    } else if let Some(prev) = last_pts
                                        && pts - prev > 34000
                                    {
                                        eprintln!(
                                            "source gap {} us outside forced recovery",
                                            pts - prev
                                        );
                                    }
                                    last_pts = Some(pts);
                                    // Exercise two separate discontinuities even when the receiver keeps up.
                                    let inject = matches!(count, 90 | 210);
                                    if inject || tx.try_send(frame).is_err() {
                                        if inject {
                                            forced += 1;
                                        } else {
                                            drops += 1;
                                        }
                                        recovery = Some(pts);
                                        idr.store(true, SeqCst);
                                        eprintln!(
                                            "callback {count}, {forced} injected losses, {drops} queue drops"
                                        );
                                    }
                                },
                                job::attach,
                            );
                        }
                        let mut i = 0;
                        while !stop.load(SeqCst) {
                            i += 1;
                            let _ = tx.try_send(video::Frame {
                                data: pattern.stdout.clone(),
                                timestamp_us: i * 33333,
                            });
                            thread::sleep(Duration::from_millis(33));
                        }
                        Ok(())
                    },
                )
            },
        )?;
        if mode == "silence" {
            let elapsed = first_input.unwrap().elapsed();
            eprintln!("silent peer stop after first input {elapsed:?}");
            assert!((3.0..6.0).contains(&elapsed.as_secs_f32()));
        }
        if hardware {
            let elapsed = local_stop.expect("local stop not triggered").elapsed();
            eprintln!("local stop through session drop and encoder join {elapsed:?}");
            assert!(elapsed < Duration::from_secs(1));
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(actions)
    });
    while !task.is_finished() && start.elapsed() < Duration::from_secs(22) {
        if state
            .compare_exchange(REQUEST, ACTIVE, SeqCst, SeqCst)
            .is_ok()
        {
            eprintln!("synthetic approval at {:?}", start.elapsed());
        }
        thread::sleep(Duration::from_millis(5))
    }
    let finished = task.is_finished();
    state.store(STOP, SeqCst);
    let _ = chrome.kill();
    let output = chrome.wait_with_output()?;
    for line in String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|s| s.contains("CONSOLE"))
    {
        eprintln!("{line}")
    }
    let out = task.join().unwrap()?;
    assert!(finished, "session failed to stop before watchdog");
    eprintln!(
        "loopback including browser launch and shutdown {:?} {out:?}",
        start.elapsed()
    );
    for a in [
        Move(32768, 16384),
        Key(30, true),
        Move(65535, 65535),
        Button(0, true),
        Wheel(0, 120),
        Button(0, false),
        Key(30, false),
    ] {
        assert!(out.contains(&a), "{a:?}")
    }
    Ok(())
}

#[test]
fn boundary_expiry_and_wrong_peer() -> Result<()> {
    let expiry = Instant::now();
    assert!(!signal::valid("12345678", "12345678", expiry, expiry));
    assert!(signal::valid(
        "12345678",
        "12345678",
        expiry - Duration::from_millis(1),
        expiry
    ));
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let state = Arc::new(AtomicU8::new(WAIT));
    let worker = state.clone();
    let task = thread::spawn(move || {
        signal::listen(
            listener,
            Ipv4Addr::new(127, 0, 0, 2),
            "00000000".into(),
            worker,
            |_, _, _, _| panic!("wrong peer"),
        )
    });
    let mut client = TcpStream::connect(addr)?;
    client.set_read_timeout(Some(Duration::from_secs(1)))?;
    let _ = write!(client, "GET / HTTP/1.1\r\nHost: {addr}\r\n\r\n");
    let received = client.read(&mut [0; 1]);
    state.store(STOP, SeqCst);
    task.join().unwrap()?;
    assert!(
        matches!(received, Ok(0))
            || received.is_err_and(|e| e.kind() == io::ErrorKind::ConnectionReset)
    );
    Ok(())
}

#[test]
fn denial_consumes_offer_and_never_starts_session() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let state = Arc::new(AtomicU8::new(WAIT));
    let worker = state.clone();
    let mut rtc = str0m::RtcConfig::new().build(Instant::now());
    let mut changes = rtc.sdp_api();
    changes.add_channel("control".into());
    let (offer, _) = changes.apply().unwrap();
    let body = serde_json::json!({"sdp":offer.to_sdp_string(),"code":"00000000"}).to_string();
    let task = thread::spawn(move || {
        signal::listen(
            listener,
            Ipv4Addr::LOCALHOST,
            "00000000".into(),
            worker,
            |_, _, _, _| panic!("denied session"),
        )
    });
    let mut client = TcpStream::connect(addr)?;
    write!(
        client,
        "POST /pair HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.load(SeqCst) == WAIT && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2))
    }
    assert_eq!(state.swap(STOP, SeqCst), REQUEST);
    let mut response = String::new();
    client.read_to_string(&mut response)?;
    task.join().unwrap()?;
    assert!(response.starts_with("HTTP/1.1 403"));
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_err());
    Ok(())
}
