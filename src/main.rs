#![cfg_attr(
    test,
    expect(
        clippy::duplicate_mod,
        reason = "Browser fixtures import private encoder components to exclude the live desktop entry point"
    )
)]
mod consent;
mod input;
mod session;
mod signal;
#[cfg(test)]
mod tests;
mod video;

use rand::Rng;
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const WAIT: u8 = 0;
const REQUEST: u8 = 1;
const ACTIVE: u8 = 2;
const STOP: u8 = 3;

fn addresses(args: &[String]) -> Result<(Ipv4Addr, Ipv4Addr)> {
    let [host, mac] = args else {
        return Err("Usage: kazbo-remote <PC Tailscale IPv4> <Mac Tailscale IPv4>".into());
    };
    let (host, mac) = (host.parse()?, mac.parse()?);
    let tail = |ip: Ipv4Addr| u32::from(ip) >> 22 == u32::from(Ipv4Addr::new(100, 64, 0, 0)) >> 22;
    if !tail(host) || !tail(mac) || host == mac {
        return Err("Two different Tailscale IPv4 addresses required".into());
    }
    Ok((host, mac))
}

fn on_tailscale(host: Ipv4Addr) -> bool {
    use windows_sys::Win32::{
        NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
        Networking::WinSock::*,
    };
    // Aligned backing store for the linked list returned by Windows. Fail closed on overflow.
    let mut buf = vec![0u64; 32768];
    let mut size = (buf.len() * 8) as u32;
    let mut adapter = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    unsafe {
        if GetAdaptersAddresses(AF_INET as u32, 0, std::ptr::null(), adapter, &mut size) != 0 {
            return false;
        }
        while let Some(a) = adapter.as_ref() {
            if a.OperStatus == IfOperStatusUp
                && !a.FriendlyName.is_null()
                && "Tailscale\0"
                    .encode_utf16()
                    .enumerate()
                    .all(|(i, c)| *a.FriendlyName.add(i) == c)
            {
                let mut address = a.FirstUnicastAddress;
                while let Some(u) = address.as_ref() {
                    if let Some(v) = u.Address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref()
                        && v.sin_family == AF_INET
                        && v.sin_addr.S_un.S_addr.to_ne_bytes() == host.octets()
                    {
                        return true;
                    }
                    address = u.Next;
                }
            }
            adapter = a.Next;
        }
    }
    false
}

fn main() -> Result<()> {
    let (host, mac) = addresses(&std::env::args().skip(1).collect::<Vec<_>>())?;
    if !on_tailscale(host) {
        return Err("PC address must belong to the active Tailscale adapter".into());
    }
    let code = format!("{:08}", rand::rng().random_range(0..100_000_000));
    let state = Arc::new(AtomicU8::new(WAIT));
    let view = consent::View::new(host, mac, &code, state.clone())?;
    let server = state.clone();
    let task = thread::spawn(move || signal::serve(host, mac, code, server));
    view.run(&state, || task.is_finished());
    state.store(STOP, SeqCst);
    task.join()
        .map_err(|_| "Host worker stopped unexpectedly")?
}
