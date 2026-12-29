use super::*;
use serde::Deserialize;
#[cfg(not(test))]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Message {
    Move {
        x: f64,
        y: f64,
        seq: u64,
    },
    Button {
        x: f64,
        y: f64,
        button: u8,
        down: bool,
    },
    Key {
        code: String,
        down: bool,
    },
    Wheel {
        dx: i32,
        dy: i32,
    },
    Release,
    Stop,
    Ping {
        t: f64,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Move(i32, i32),
    Button(u8, bool),
    Key(u16, bool),
    Wheel(i32, i32),
}
pub enum Reply {
    None,
    Pong(f64),
    Stop,
}
pub struct Controller<F: FnMut(Action) -> io::Result<()>> {
    send: F,
    held: Vec<Action>,
    seq: u64,
}
impl<F: FnMut(Action) -> io::Result<()>> Controller<F> {
    pub fn new(send: F) -> Self {
        Self {
            send,
            held: Vec::new(),
            seq: 0,
        }
    }
    fn release(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        for &a in self.held.iter().rev() {
            if let Err(e) = (self.send)(a) {
                result = Err(e)
            }
        }
        result?;
        self.held.clear();
        Ok(())
    }
    fn toggle(&mut self, press: Action, release: Action, down: bool) -> io::Result<()> {
        if down && !self.held.contains(&release) {
            (self.send)(press)?;
            self.held.push(release);
        } else if !down && let Some(i) = self.held.iter().position(|&a| a == release) {
            (self.send)(release)?;
            self.held.remove(i);
        }
        Ok(())
    }
    pub fn handle(&mut self, pointer: bool, data: &[u8]) -> Result<Reply> {
        if data.len() > 512 {
            return Err("oversized input".into());
        }
        let msg: Message = serde_json::from_slice(data)?;
        if pointer != matches!(msg, Message::Move { .. }) {
            return Err("incorrect channel".into());
        }
        let point = |x: f64, y: f64| -> Result<Action> {
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return Err("invalid coordinates".into());
            }
            Ok(Action::Move(
                (x * 65535.).round() as i32,
                (y * 65535.).round() as i32,
            ))
        };
        match msg {
            Message::Move { x, y, seq } => {
                if seq > self.seq {
                    (self.send)(point(x, y)?)?;
                    self.seq = seq
                }
            }
            Message::Button { x, y, button, down } if button < 3 => {
                (self.send)(point(x, y)?)?;
                self.toggle(
                    Action::Button(button, true),
                    Action::Button(button, false),
                    down,
                )?
            }
            Message::Wheel { dx, dy } if dx.unsigned_abs() <= 1200 && dy.unsigned_abs() <= 1200 => {
                (self.send)(Action::Wheel(dx, dy))?
            }
            Message::Key { code, down } => {
                if let Some(k) = scan(&code) {
                    self.toggle(Action::Key(k, true), Action::Key(k, false), down)?
                }
            }
            Message::Release => self.release()?,
            Message::Stop => return Ok(Reply::Stop),
            Message::Ping { t } => return Ok(Reply::Pong(t)),
            _ => return Err("invalid input".into()),
        }
        Ok(Reply::None)
    }
}
impl<F: FnMut(Action) -> io::Result<()>> Drop for Controller<F> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

// Set 1 physical scan codes. Bit 8 denotes the E0 prefix.
fn scan(code: &str) -> Option<u16> {
    if let Some(letter) = code.strip_prefix("Key").filter(|s| s.len() == 1) {
        for (row, start) in [("QWERTYUIOP", 16), ("ASDFGHJKL", 30), ("ZXCVBNM", 44)] {
            if let Some(i) = row.find(letter) {
                return Some(start + i as u16);
            }
        }
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|s| s.len() == 1) {
        return "1234567890".find(digit).map(|i| 2 + i as u16);
    }
    if let Some(f) = code
        .strip_prefix('F')
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|v| (1..=12).contains(v))
    {
        return Some(if f <= 10 { 58 + f } else { 76 + f });
    }
    Some(match code {
        "Escape" => 1,
        "Minus" => 12,
        "Equal" => 13,
        "Backspace" => 14,
        "Tab" => 15,
        "BracketLeft" => 26,
        "BracketRight" => 27,
        "Enter" => 28,
        "ControlLeft" => 29,
        "Semicolon" => 39,
        "Quote" => 40,
        "Backquote" => 41,
        "ShiftLeft" => 42,
        "Backslash" => 43,
        "Comma" => 51,
        "Period" => 52,
        "Slash" => 53,
        "ShiftRight" => 54,
        "AltLeft" => 56,
        "Space" => 57,
        "CapsLock" => 58,
        "ControlRight" => 0x11d,
        "AltRight" => 0x138,
        "MetaLeft" => 0x15b,
        "MetaRight" => 0x15c,
        "Home" => 0x147,
        "ArrowUp" => 0x148,
        "PageUp" => 0x149,
        "ArrowLeft" => 0x14b,
        "ArrowRight" => 0x14d,
        "End" => 0x14f,
        "ArrowDown" => 0x150,
        "PageDown" => 0x151,
        "Insert" => 0x152,
        "Delete" => 0x153,
        _ => return None,
    })
}

#[cfg(test)]
pub fn windows(_: Action) -> io::Result<()> {
    panic!("Real Windows input is disabled in tests")
}

#[cfg(not(test))]
pub fn windows(a: Action) -> io::Result<()> {
    fn submit(input: INPUT) -> io::Result<()> {
        if unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) } == 1 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    let mouse = |dx, dy, mouse_data, flags| {
        submit(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: mouse_data,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        })
    };
    match a {
        Action::Move(x, y) => mouse(x, y, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE),
        Action::Wheel(x, y) => {
            if y != 0 {
                mouse(0, 0, (-y) as u32, MOUSEEVENTF_WHEEL)?
            }
            if x != 0 {
                mouse(0, 0, x as u32, MOUSEEVENTF_HWHEEL)?
            }
            Ok(())
        }
        Action::Button(i, down) => {
            let flags = [
                [MOUSEEVENTF_LEFTUP, MOUSEEVENTF_LEFTDOWN],
                [MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MIDDLEDOWN],
                [MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_RIGHTDOWN],
            ];
            mouse(0, 0, 0, flags[i as usize][down as usize])
        }
        Action::Key(k, down) => {
            let mut flags = KEYEVENTF_SCANCODE;
            if k > 255 {
                flags |= KEYEVENTF_EXTENDEDKEY
            }
            if !down {
                flags |= KEYEVENTF_KEYUP
            }
            submit(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: k & 255,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            })
        }
    }
}
