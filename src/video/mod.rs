//! One attended session. The caller owns consent, visible stop and a bounded,
//! nonblocking emit sink. No capture until run() is called after Allow.
mod avc;
#[cfg(windows)]
mod job;
mod pipeline;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub struct Frame {
    pub data: Vec<u8>,
    pub timestamp_us: u64,
}

pub fn run(
    stop: Arc<AtomicBool>,
    request_idr: Arc<AtomicBool>,
    emit: impl FnMut(Frame) + Send + 'static,
) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    #[cfg(all(windows, not(test)))]
    {
        let mut cmd = pipeline::command()?;
        cmd.args([
            // The graph supplies format and cadence. Avoid probing extra frames.
            "-probesize",
            "32",
            "-analyzeduration",
            "1",
            "-f",
            "lavfi",
            "-i",
            "ddagrab=output_idx=0:framerate=60:draw_mouse=1:dup_frames=1:output_fmt=bgra",
        ]);
        pipeline::encode(&mut cmd);
        pipeline::stream(cmd, stop, request_idr, emit, job::attach)
    }
    #[cfg(any(not(windows), test))]
    {
        let _ = (request_idr, emit);
        Err("Desktop capture disabled in this build".into())
    }
}

#[cfg(test)]
mod tests;
