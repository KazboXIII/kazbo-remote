#[cfg(windows)]
use super::{job, pipeline};
#[cfg(windows)]
use std::{
    io::Write,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[cfg(windows)]
#[test]
#[ignore = "requires Windows FFmpeg with D3D11 and NVENC, synthetic input only"]
fn synthetic_nvenc() {
    let mut cmd = pipeline::command().unwrap();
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
        "testsrc2=s=1920x1080:r=60:duration=4",
        "-vf",
        "format=bgra,hwupload",
    ]);
    pipeline::encode(&mut cmd);
    let stop = Arc::new(AtomicBool::new(false));
    let request = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::sync_channel(128);
    let end = stop.clone();
    let refresh = request.clone();
    let mut count = 0;
    let result = pipeline::stream(
        cmd,
        stop,
        request.clone(),
        move |frame| {
            count += 1;
            tx.try_send((frame, Instant::now())).unwrap();
            if count == 3 {
                refresh.store(true, Ordering::Release);
            }
            if count == 120 {
                end.store(true, Ordering::Release);
            }
        },
        job::attach,
    );
    let done = Instant::now();
    result.unwrap();
    let frames: Vec<_> = rx.into_iter().collect();
    assert_eq!(frames.len(), 120);
    assert!(!request.load(Ordering::Acquire));
    let mut gaps = Vec::new();
    let mut keys = Vec::new();
    for (i, (frame, _)) in frames.iter().enumerate() {
        let types: Vec<_> = frame
            .data
            .windows(5)
            .filter(|n| n[..4] == [0, 0, 0, 1])
            .map(|n| n[4] & 31)
            .collect();
        if types.contains(&5) {
            assert!(types.starts_with(&[7, 8]));
            keys.push(i);
        }
        if i > 0 {
            let gap = frame.timestamp_us - frames[i - 1].0.timestamp_us;
            assert!(if i == 3 {
                gap > 150_000
            } else {
                matches!(gap, 16_000 | 17_000)
            });
            if i >= 16 {
                gaps.push(frames[i].1.duration_since(frames[i - 1].1).as_micros());
            }
        }
    }
    assert!(keys.starts_with(&[0, 3, 15]));
    assert!(keys[1..].windows(2).all(|k| k[1] - k[0] == 12));
    gaps.sort_unstable();
    let stop_time = done.duration_since(frames.last().unwrap().1);
    eprintln!(
        "1080p synthetic: first {} us, recovery {} us, steady gaps p50/p95/max {}/{}/{} us, stop {:?}, IDRs {:?}",
        frames[0].0.timestamp_us,
        frames[3].1.duration_since(frames[2].1).as_micros(),
        gaps[gaps.len() / 2],
        gaps[gaps.len() * 95 / 100],
        gaps.last().unwrap(),
        stop_time,
        keys
    );
    assert!(stop_time < Duration::from_secs(1));
    let mut decoder = pipeline::command()
        .unwrap()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .args(["-xerror", "-f", "h264", "-i", "pipe:0", "-f", "null", "-"])
        .spawn()
        .unwrap();
    let mut input = decoder.stdin.take().unwrap();
    for (frame, _) in frames {
        input.write_all(&frame.data).unwrap();
    }
    drop(input);
    assert!(decoder.wait().unwrap().success());
}

#[cfg(windows)]
#[test]
#[ignore = "synthetic FFmpeg shutdown before first picture"]
fn stop_during_startup() {
    let mut cmd = pipeline::command().unwrap();
    cmd.args(["-f", "lavfi", "-i", "testsrc2=s=640x360:r=60:duration=2"]);
    pipeline::encode(&mut cmd);
    let stop = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    pipeline::stream(
        cmd,
        stop.clone(),
        Arc::new(AtomicBool::new(false)),
        |_| panic!("frame after stop"),
        |child| {
            let job = job::attach(child)?;
            stop.store(true, Ordering::Release);
            Ok(job)
        },
    )
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[cfg(windows)]
#[test]
#[ignore = "synthetic single-frame latency probe, requires NVENC"]
fn synthetic_round_trip() {
    let mut cmd = pipeline::command().unwrap();
    cmd.stdin(Stdio::piped()).args([
        "-init_hw_device",
        "d3d11va=gpu",
        "-filter_hw_device",
        "gpu",
        "-f",
        "rawvideo",
        "-pixel_format",
        "bgra",
        "-video_size",
        "1920x1080",
        "-framerate",
        "60",
        "-probesize",
        "32",
        "-analyzeduration",
        "1",
        "-i",
        "pipe:0",
        "-vf",
        "hwupload",
    ]);
    pipeline::encode(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    let _job = job::attach(&child).unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        super::avc::read(std::io::BufReader::new(output), |_, _, _| {
            tx.try_send(Instant::now()).is_ok()
        })
    });
    let mut pattern = vec![0u8; 1920 * 1080 * 4];
    let mut times = Vec::new();
    for i in 0..65 {
        pattern[i * 1920 * 4..(i + 16) * 1920 * 4].fill(255);
        let t = Instant::now();
        input.write_all(&pattern).unwrap();
        let done = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("encoder buffered a picture");
        if i >= 5 {
            times.push(done.duration_since(t).as_micros());
        }
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    reader.join().unwrap().unwrap();
    times.sort_unstable();
    eprintln!(
        "1080p BGRA pipe write to complete Annex B p50/p95/max {}/{}/{} us",
        times[30], times[57], times[59]
    );
}
