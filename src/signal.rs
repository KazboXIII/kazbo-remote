use super::*;
use serde::Deserialize;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream, UdpSocket},
};
use str0m::change::SdpOffer;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    code: String,
    sdp: String,
}
enum Request {
    Asset(&'static str, &'static str),
    Pair(Pair),
}
fn read(stream: &mut TcpStream, addr: &str) -> Option<Request> {
    let end = Instant::now() + Duration::from_secs(3);
    let mut data = vec![0; 65536];
    let mut used = 0;
    loop {
        stream
            .set_read_timeout(Some(end.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(&mut data[used..]).ok()?;
        if n == 0 {
            return None;
        }
        used += n;
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut req = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(start) = req.parse(&data[..used]).ok()? else {
            continue;
        };
        let header = |key: &str| {
            let mut h = req
                .headers
                .iter()
                .filter(|h| h.name.eq_ignore_ascii_case(key));
            let v = std::str::from_utf8(h.next()?.value).ok()?;
            h.next().is_none().then_some(v)
        };
        if header("host")? != addr
            || req
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("transfer-encoding"))
        {
            return None;
        }
        match (req.method?, req.path?) {
            ("GET", "/") => {
                return Some(Request::Asset(
                    "text/html",
                    include_str!("../web/index.html"),
                ));
            }
            ("GET", "/viewer.js") => return Some(Request::Asset("text/javascript", viewer())),
            ("GET", "/viewer.css") => {
                return Some(Request::Asset(
                    "text/css",
                    include_str!("../web/viewer.css"),
                ));
            }
            ("POST", "/pair")
                if header("origin")? == format!("http://{addr}")
                    && header("content-type")?.split(';').next()? == "application/json" =>
            {
                let len = header("content-length")?.parse::<usize>().ok()?;
                if len > 49152 {
                    return None;
                }
                if used < start + len {
                    continue;
                }
                return serde_json::from_slice(&data[start..start + len])
                    .ok()
                    .map(Request::Pair);
            }
            _ => return None,
        }
    }
}
fn reply(stream: &mut TcpStream, status: u16, mime: &str, body: &str) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'\r\nConnection: close\r\n\r\n{body}",
        if status == 200 { "OK" } else { "Rejected" },
        body.len()
    )
}
pub fn serve(host: Ipv4Addr, mac: Ipv4Addr, code: String, state: Arc<AtomicU8>) -> Result<()> {
    let listener = TcpListener::bind((host, 8787))?;
    listen(listener, mac, code, state, session::live)
}
pub(crate) fn listen(
    listener: TcpListener,
    mac: Ipv4Addr,
    code: String,
    state: Arc<AtomicU8>,
    run: impl FnOnce(str0m::Rtc, UdpSocket, IpAddr, Arc<AtomicU8>) -> Result<()>,
) -> Result<()> {
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let expires = Instant::now() + Duration::from_secs(120);
    let mut remaining = 5;
    while state.load(SeqCst) == WAIT && Instant::now() < expires && remaining > 0 {
        let (mut client, peer) = match listener.accept() {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if peer.ip() != mac {
            continue;
        }
        client.set_nonblocking(false)?;

        match read(&mut client, &addr.to_string()) {
            Some(Request::Asset(m, b)) => {
                let _ = reply(&mut client, 200, m, b);
            }
            Some(Request::Pair(p)) => {
                if !valid(&p.code, &code, Instant::now(), expires) {
                    remaining -= 1;
                    let _ = reply(&mut client, 403, "application/json", "{}");
                    continue;
                }
                drop(listener);
                let Ok(offer) = SdpOffer::from_sdp_string(&p.sdp) else {
                    return Ok(reply(&mut client, 400, "application/json", "{}")?);
                };
                if state
                    .compare_exchange(WAIT, REQUEST, SeqCst, SeqCst)
                    .is_err()
                {
                    return Ok(());
                }
                let deadline = Instant::now() + Duration::from_secs(30);
                while state.load(SeqCst) == REQUEST && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5))
                }
                if state.load(SeqCst) != ACTIVE || Instant::now() >= deadline {
                    return Ok(reply(
                        &mut client,
                        if Instant::now() >= deadline { 408 } else { 403 },
                        "application/json",
                        "{}",
                    )?);
                }
                let socket = UdpSocket::bind((addr.ip(), 0))?;
                let Ok((rtc, answer)) = session::answer(&socket, offer) else {
                    return Ok(reply(&mut client, 400, "application/json", "{}")?);
                };
                reply(
                    &mut client,
                    200,
                    "application/json",
                    &serde_json::to_string(&answer)?,
                )?;
                drop(client);
                return run(rtc, socket, mac.into(), state);
            }
            None => {
                let _ = reply(&mut client, 400, "application/json", "{}");
            }
        }
    }
    Ok(())
}

pub(crate) fn valid(input: &str, code: &str, now: Instant, expires: Instant) -> bool {
    input == code && now < expires
}

fn viewer() -> &'static str {
    let js = include_str!("../web/viewer.js");
    #[cfg(not(test))]
    {
        js
    }
    #[cfg(test)]
    {
        crate::tests::fixture(js)
    }
}
