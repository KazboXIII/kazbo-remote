use super::{Frame, avc};
use std::{
    io::{self, BufReader},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(super) fn command() -> Result<Command, String> {
    // Avoid shell expansion, current-directory search and inherited reports.
    let paths = std::env::var_os("PATH").ok_or("Missing PATH")?;
    let exe = std::env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .map(|p| {
            p.join(if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            })
        })
        .find(|p| p.is_file())
        .ok_or("FFmpeg missing from PATH")?;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.env_remove("FFREPORT")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-nostats"]);
    Ok(cmd)
}

pub(super) fn encode(cmd: &mut Command) {
    // One frame of VBV at 60 Hz in either bandwidth mode.
    let (rate, vbv) = if cfg!(feature = "high-bandwidth") {
        ("36M", "600k")
    } else {
        ("24M", "400k")
    };
    cmd.args([
        "-an",
        "-c:v",
        "h264_nvenc",
        "-preset",
        "p3",
        "-spatial-aq",
        "1",
        "-aq-strength",
        "6",
        "-tune",
        "ull",
        "-profile:v",
        "baseline",
        "-bf",
        "0",
        "-rc-lookahead",
        "0",
        "-delay",
        "0",
        "-zerolatency",
        "1",
        "-rc",
        "cbr",
        "-b:v",
        rate,
        "-bufsize",
        vbv,
        // Give periodic refresh frames more room for stationary detail.
        // Keep the one-frame VBV and the same recovery interval.
        "-ldkfs",
        "2",
        "-g",
        "12",
        "-fps_mode",
        "passthrough",
        "-flush_packets",
        "1",
        "-flvflags",
        "no_duration_filesize+no_metadata",
        "-f",
        "flv",
        "pipe:1",
    ]);
}

struct Encoder(Child);
impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn stream<J>(
    mut cmd: Command,
    stop: Arc<AtomicBool>,
    request: Arc<AtomicBool>,
    mut emit: impl FnMut(Frame) + Send + 'static,
    attach: impl FnOnce(&Child) -> io::Result<J>,
) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let start = Instant::now();
    let mut encoder = Encoder(cmd.spawn().map_err(|e| format!("Start FFmpeg: {e}"))?);
    let _job = attach(&encoder.0).map_err(|e| format!("Contain FFmpeg: {e}"))?;
    let pipe = encoder.0.stdout.take().ok_or("Missing video pipe")?;
    let cancelled = stop.clone();
    let reader = thread::Builder::new()
        .name("avc-reader".into())
        .spawn(move || {
            let mut need_key = true;
            // Preserve the source cadence despite pipe and scheduler jitter.
            let mut previous_pts = None;
            let mut timestamp_us = 0;
            avc::read(BufReader::new(pipe), |data, idr, pts_ms| {
                timestamp_us += match previous_pts.replace(pts_ms) {
                    None => start.elapsed().as_micros() as u64,
                    Some(prev) => match pts_ms.wrapping_sub(prev) {
                        1..=10_000 => u64::from(pts_ms.wrapping_sub(prev)) * 1000,
                        _ => 16_667,
                    },
                };
                if cancelled.load(Ordering::Acquire) {
                    return false;
                }
                // Never send references across a dropped picture. NVENC CLI
                // cannot accept a dynamic force-IDR, so use a short closed GOP.
                need_key |= request.swap(false, Ordering::AcqRel);
                if need_key && !idr {
                    return true;
                }
                need_key = false;

                emit(Frame { data, timestamp_us });
                true
            })
        })
        .map_err(|e| e.to_string())?;
    // Independent of blocking reads, including before the first frame.
    while !stop.load(Ordering::Acquire) && !reader.is_finished() {
        thread::sleep(Duration::from_millis(3));
    }
    drop(encoder);
    let result = reader.join().map_err(|_| "Video callback panicked")?;
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    result.map_err(|e| format!("Video stream failed (check FFmpeg, DXGI and NVENC): {e}"))?;
    Err("FFmpeg ended unexpectedly".into())
}
