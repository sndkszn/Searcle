//! Everything that talks to Windows directly: screen capture, OCR, tray, hotkey, registry, DPAPI.
use crate::logic::{self, Rect, Word};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

// ---------- screen capture ----------

pub struct Shot {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

/// Captures the monitor the cursor is on.
pub fn capture() -> Option<Shot> {
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
        let r = mi.rcMonitor;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        let mut out = None;
        if let Ok(dib) = dib {
            let old = SelectObject(mem, dib.into());
            if BitBlt(mem, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY).is_ok() {
                let _ = GdiFlush();
                let mut bgra = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
                bgra.chunks_exact_mut(4).for_each(|p| p[3] = 255);
                out = Some(Shot { x: r.left, y: r.top, w: w as u32, h: h as u32, bgra });
            }
            SelectObject(mem, old);
            let _ = DeleteObject(dib.into());
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        out
    }
}

pub fn png_b64(bgra: &[u8], sw: u32, rect: (u32, u32, u32, u32), max: f64) -> Option<String> {
    use base64::Engine;
    // The long side is capped: faster upload, less traffic.
    let k = (max / rect.2.max(rect.3) as f64).min(1.0);
    let (mut px, w, h) = logic::crop_scale(bgra, sw, rect, k);
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().ok()?;
    wr.write_image_data(&px).ok()?;
    wr.finish().ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(out))
}

// ---------- OCR (built into Windows 10/11, offline) ----------

fn run_engine(tag: &str, bmp: &windows::Graphics::Imaging::SoftwareBitmap) -> Option<Vec<Word>> {
    use windows::Globalization::Language;
    use windows::Media::Ocr::OcrEngine;
    let engine = OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(tag)).ok()?).ok()?;
    let res = engine.RecognizeAsync(bmp).ok()?.get().ok()?;
    let mut out = Vec::new();
    for (n, line) in res.Lines().ok()?.into_iter().enumerate() {
        for word in line.Words().ok()? {
            let r = word.BoundingRect().ok()?;
            out.push(Word {
                text: word.Text().ok()?.to_string(),
                x: r.X as f64,
                y: r.Y as f64,
                w: r.Width as f64,
                h: r.Height as f64,
                line: n,
            });
        }
    }
    Some(out)
}

/// Returns words in frame coordinates and a "no Russian OCR" flag.
pub fn ocr(bgra: &[u8], sw: u32, sh: u32, rect: Rect) -> Result<(Vec<Word>, bool), &'static str> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
    }
    let r = logic::clamp_rect(rect, sw, sh).ok_or("no_text")?;
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600) as f64;
    // Small text is recognized noticeably better after upscaling.
    let k = 2.0f64.min(max / r.2.max(r.3) as f64);
    let (px, w, h) = logic::crop_scale(bgra, sw, r, k);
    let bitmap = (|| -> windows::core::Result<SoftwareBitmap> {
        let dw = DataWriter::new()?;
        dw.WriteBytes(&px)?;
        SoftwareBitmap::CreateCopyFromBuffer(&dw.DetachBuffer()?, BitmapPixelFormat::Bgra8, w as i32, h as i32)
    })()
    .map_err(|_| "ocr_failed")?;

    let ru = run_engine("ru", &bitmap);
    let en = run_engine("en-US", &bitmap).or_else(|| run_engine("en-GB", &bitmap));
    let no_ru = ru.is_none();
    if ru.is_none() && en.is_none() {
        return Err("no_ocr");
    }
    let mut words = logic::merge_ocr(ru.unwrap_or_default(), en.unwrap_or_default());
    for wd in &mut words {
        wd.x = wd.x / k + r.0 as f64;
        wd.y = wd.y / k + r.1 as f64;
        wd.w /= k;
        wd.h /= k;
    }
    Ok((words, no_ru))
}

// ---------- DPAPI: the API key is not stored on disk in plain text ----------

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    unsafe {
        let inp = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        if protect {
            CryptProtectData(&inp, PCWSTR::null(), None, None, None, 0, &mut out).ok()?;
        } else {
            CryptUnprotectData(&inp, None, None, None, None, 0, &mut out).ok()?;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Some(v)
    }
}

pub fn protect(s: &str) -> String {
    use base64::Engine;
    dpapi(s.as_bytes(), true)
        .map(|v| base64::engine::general_purpose::STANDARD.encode(v))
        .unwrap_or_default()
}

pub fn unprotect(s: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .ok()
        .and_then(|v| dpapi(&v, false))
        .and_then(|v| String::from_utf8(v).ok())
        .unwrap_or_default()
}

// ---------- registry and language ----------

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Searcle"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn set_autostart(on: bool) {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE, &mut k).is_err() {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let v = wide(&format!("\"{}\" --background", exe.display()));
                let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
                let _ = RegSetValueExW(k, w!("Searcle"), None, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(k, w!("Searcle"));
        }
        let _ = RegCloseKey(k);
    }
}

/// The language chosen in the installer, otherwise the Windows UI language.
pub fn default_lang() -> String {
    unsafe {
        let mut buf = [0u16; 8];
        let mut size = 16u32;
        let ok = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Searcle"),
            w!("Language"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .is_ok();
        if ok {
            let s = String::from_utf16_lossy(&buf);
            let s = s.trim_end_matches('\0');
            if s == "ru" || s == "en" {
                return s.into();
            }
        }
        let id = windows::Win32::Globalization::GetUserDefaultUILanguage();
        if id & 0x3ff == 0x19 { "ru".into() } else { "en".into() }
    }
}

pub fn set_clipboard(text: &str) {
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let v = wide(text);
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, v.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len());
                let _ = GlobalUnlock(h);
                // 13 = CF_UNICODETEXT
                let _ = SetClipboardData(13, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn message_box(title: &str, text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONWARNING);
    }
}

// ---------- overlay window ----------

pub fn disable_transitions(hwnd: isize) {
    unsafe {
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(
            HWND(hwnd as *mut _),
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &on as *const _ as *const _,
            4,
        );
    }
}

/// Puts the window on top, covering the monitor. Visibility is controlled by tao
/// (`set_visible`), otherwise it considers the window hidden and cannot hide it.
pub fn place(hwnd: isize, x: i32, y: i32, w: u32, h: u32) {
    unsafe {
        let hwnd = HWND(hwnd as *mut _);
        // Twice: the first call may move the window to a monitor with a different DPI.
        for _ in 0..2 {
            // 1 px shorter than the monitor: otherwise Windows switches to fullscreen output mode,
            // in which the cursor "freezes" on some GPUs.
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w as i32, h as i32 - 1, SWP_NOACTIVATE);
        }
    }
}

pub fn activate(hwnd: isize) {
    unsafe {
        let _ = SetForegroundWindow(HWND(hwnd as *mut _));
    }
}

pub fn is_foreground(hwnd: isize) -> bool {
    unsafe {
        let f = GetForegroundWindow();
        f.0 as isize == hwnd || GetAncestor(f, GA_ROOTOWNER).0 as isize == hwnd
    }
}

// ---------- tray, hotkey, single instance ----------

#[derive(Debug, Clone, Copy)]
pub enum Signal {
    Capture,
    Settings,
    Quit,
    /// Index of the hotkey in HOTKEYS that was registered (or None).
    Hotkey(Option<usize>),
}

const CLASS: PCWSTR = w!("SearcleHiddenWindow");
const WM_TRAY: u32 = WM_APP + 1;
const WM_SET_HOTKEY: u32 = WM_APP + 2;
pub const WM_REMOTE_CAPTURE: u32 = WM_APP + 3;
pub const WM_REMOTE_QUIT: u32 = WM_APP + 4;

struct Host {
    send: Box<dyn Fn(Signal) + Send + Sync>,
    ru: std::sync::atomic::AtomicBool,
}
static HOST: OnceLock<Host> = OnceLock::new();
static HOST_HWND: AtomicU32 = AtomicU32::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Returns false if a copy is already running (a command is sent to it).
pub fn single_instance(quit: bool) -> bool {
    unsafe {
        let _ = CreateMutexW(None, true, w!("Local\\SearcleSingleInstance"));
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return !quit;
        }
        if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
            let msg = if quit { WM_REMOTE_QUIT } else { WM_REMOTE_CAPTURE };
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0));
        }
        false
    }
}

fn register(hwnd: HWND, wanted: usize) -> Option<usize> {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), 1);
        let mods = [MOD_ALT, MOD_SHIFT, MOD_CONTROL | MOD_SHIFT];
        // If the chosen combination is taken by another program, try the others.
        std::iter::once(wanted)
            .chain((0..3).filter(|&i| i != wanted))
            .find(|&i| RegisterHotKey(Some(hwnd), 1, mods[i] | MOD_NOREPEAT, VK_SPACE.0 as u32).is_ok())
    }
}

fn tray(hwnd: HWND, add: bool) {
    unsafe {
        let mut n = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            ..Default::default()
        };
        if let Ok(m) = GetModuleHandleW(None) {
            n.hIcon = LoadIconW(Some(HINSTANCE(m.0)), PCWSTR(1 as *const u16)).unwrap_or_default();
        }
        for (d, s) in n.szTip.iter_mut().zip("Searcle".encode_utf16()) {
            *d = s;
        }
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &n);
    }
}

fn menu(hwnd: HWND) {
    let Some(host) = HOST.get() else { return };
    let ru = host.ru.load(Ordering::Relaxed);
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let items = if ru {
            ["Обвести экран", "Настройки", "Выход"]
        } else {
            ["Circle the screen", "Settings", "Exit"]
        };
        for (i, t) in items.iter().enumerate() {
            let _ = AppendMenuW(m, MF_STRING, i + 1, &HSTRING::from(*t));
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(m);
        match cmd.0 {
            1 => {
                // Let the menu disappear before capturing the screen.
                std::thread::sleep(std::time::Duration::from_millis(180));
                (host.send)(Signal::Capture)
            }
            2 => (host.send)(Signal::Settings),
            3 => (host.send)(Signal::Quit),
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(host) = HOST.get() else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_HOTKEY | WM_REMOTE_CAPTURE => (host.send)(Signal::Capture),
        WM_REMOTE_QUIT => (host.send)(Signal::Quit),
        WM_SET_HOTKEY => (host.send)(Signal::Hotkey(register(hwnd, wp.0))),
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => (host.send)(Signal::Capture),
            WM_RBUTTONUP => menu(hwnd),
            _ => {}
        },
        // Explorer restarted: add the icon again.
        m if m == TASKBAR_CREATED.load(Ordering::Relaxed) => tray(hwnd, true),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Starts a thread with a hidden window: tray icon and global hotkey.
pub fn start_host(hotkey: usize, ru: bool, send: impl Fn(Signal) + Send + Sync + 'static) {
    let _ = HOST.set(Host { send: Box::new(send), ru: ru.into() });
    std::thread::spawn(move || unsafe {
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        let inst = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("Searcle"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(inst),
            None,
        ) else {
            return;
        };
        HOST_HWND.store(hwnd.0 as usize as u32, Ordering::SeqCst);
        tray(hwnd, true);
        if let Some(h) = HOST.get() {
            (h.send)(Signal::Hotkey(register(hwnd, hotkey)));
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
}

fn host_hwnd() -> HWND {
    HWND(HOST_HWND.load(Ordering::SeqCst) as usize as *mut _)
}

pub fn change_hotkey(index: usize) {
    unsafe {
        let _ = PostMessageW(Some(host_hwnd()), WM_SET_HOTKEY, WPARAM(index), LPARAM(0));
    }
}

pub fn set_tray_lang(ru: bool) {
    if let Some(h) = HOST.get() {
        h.ru.store(ru, Ordering::Relaxed);
    }
}

pub fn remove_tray() {
    tray(host_hwnd(), false);
}

/// Without DirectComposition sibling views paint over each other unless each one is clipped.
pub fn clip_siblings(parent: isize) {
    unsafe {
        let mut child = GetWindow(HWND(parent as *mut _), GW_CHILD);
        while let Ok(h) = child {
            let style = GetWindowLongPtrW(h, GWL_STYLE);
            SetWindowLongPtrW(h, GWL_STYLE, style | WS_CLIPSIBLINGS.0 as isize);
            child = GetWindow(h, GW_HWNDNEXT);
        }
    }
}
