use super::*;
use std::{
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::COLOR_BTNFACE,
        System::{LibraryLoader::GetModuleHandleW, RemoteDesktop::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

// A process owns exactly one consent window and cannot re-arm after stop.
// Handle stop in the window procedure even inside Windows' modal move loop.
static GATE: OnceLock<Arc<AtomicU8>> = OnceLock::new();
const ALLOW: usize = 101;
const DENY: usize = 102;
const STATUS: i32 = 103;

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let Some(state) = GATE.get() else {
            return DefWindowProcW(hwnd, msg, w, l);
        };
        match msg {
            WM_COMMAND if w == ALLOW && l != 0 && state.load(SeqCst) == REQUEST => {
                EnableWindow(GetDlgItem(hwnd, ALLOW as i32), 0);
                SetDlgItemTextW(
                    hwnd,
                    STATUS,
                    w!("ACTIVE   |   Remote viewing and control allowed"),
                );
                let _ = state.compare_exchange(REQUEST, ACTIVE, SeqCst, SeqCst);
                return 0;
            }
            WM_COMMAND if w == DENY => state.store(STOP, SeqCst),
            WM_HOTKEY | WM_CLOSE | WM_DESTROY | WM_WTSSESSION_CHANGE | WM_QUERYENDSESSION => {
                state.store(STOP, SeqCst)
            }
            WM_SIZE if w == SIZE_MINIMIZED as usize => state.store(STOP, SeqCst),
            WM_SHOWWINDOW if w == 0 => state.store(STOP, SeqCst),
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
pub struct View(HWND);
fn label(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
impl View {
    pub fn new(host: Ipv4Addr, mac: Ipv4Addr, code: &str, state: Arc<AtomicU8>) -> Result<Self> {
        GATE.set(state).map_err(|_| "Consent cannot be reused")?;
        // Win32 copies all text during creation. Handles stay on this UI thread.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(procedure),
                lpszClassName: w!("KazboConsent"),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let root = CreateWindowExW(
                WS_EX_TOPMOST,
                class.lpszClassName,
                w!("Kazbo Remote   |   Ctrl + Alt + F10 to stop"),
                WS_CAPTION | WS_SYSMENU,
                32,
                32,
                510,
                186,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if root.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let child = |class, text, x, y, width, id: usize, style| {
                CreateWindowExW(
                    0,
                    class,
                    text,
                    WS_CHILD | WS_VISIBLE | style,
                    x,
                    y,
                    width,
                    36,
                    root,
                    id as HMENU,
                    instance,
                    null(),
                )
            };
            let peer = child(
                w!("STATIC"),
                label(&format!("PC  http://{host}:8787/       Mac  {mac}")).as_ptr(),
                12,
                10,
                470,
                104,
                0,
            );
            let status = child(
                w!("STATIC"),
                label(&format!(
                    "Pairing code   {code}       Valid for 120 seconds"
                ))
                .as_ptr(),
                12,
                48,
                470,
                STATUS as usize,
                0,
            );
            let allow = child(
                w!("BUTTON"),
                w!("Allow screen and control"),
                12,
                94,
                240,
                ALLOW,
                WS_DISABLED,
            );
            let stop = child(w!("BUTTON"), w!("STOP / Deny"), 268, 94, 200, DENY, 0);
            if [peer, status, allow, stop].iter().any(|p| p.is_null())
                || RegisterHotKey(root, 1, MOD_CONTROL | MOD_ALT, VK_F10 as u32) == 0
                || WTSRegisterSessionNotification(root, NOTIFY_FOR_THIS_SESSION) == 0
            {
                return Err(
                    "Unable to register stop controls, shortcut or session notifications".into(),
                );
            }
            ShowWindow(root, SW_SHOWNORMAL);
            if IsWindowVisible(root) == 0 {
                return Err("Consent window unavailable".into());
            }
            Ok(Self(root))
        }
    }
    pub fn run(self, state: &AtomicU8, done: impl Fn() -> bool) {
        unsafe {
            let mut msg = MSG::default();
            let mut pending = false;
            while !done()
                && state.load(SeqCst) != STOP
                && IsWindowVisible(self.0) != 0
                && IsIconic(self.0) == 0
            {
                if !pending && state.load(SeqCst) == REQUEST {
                    SetDlgItemTextW(
                        self.0,
                        STATUS,
                        w!("Request to view and control this PC. Allow within 30s?"),
                    );
                    EnableWindow(GetDlgItem(self.0, ALLOW as i32), 1);
                    pending = true;
                }
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_QUIT {
                        break;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                } else {
                    thread::sleep(Duration::from_millis(5))
                }
            }
            state.store(STOP, SeqCst);
            if IsWindow(self.0) != 0 {
                WTSUnRegisterSessionNotification(self.0);
                UnregisterHotKey(self.0, 1);
                DestroyWindow(self.0);
            }
        }
    }
}
