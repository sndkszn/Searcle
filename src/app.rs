//! The overlay window, two WebView2 views (UI and built-in search panel) and messaging between them.
use crate::logic::{self, Entry, Rect, Settings, HOTKEYS};
use crate::{net, win};
use base64::Engine;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::WindowBuilder;
use wry::http::Response;
use wry::{MemoryUsageLevel, NewWindowResponse, PageLoadEvent, Theme, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const UI: &str = include_str!("../ui/index.html");


enum Msg {
    Signal(win::Signal),
    Ipc(Value),
    Js(String),
    BrowserEsc,
    Navigate(String),
    PageLoaded(String),
    LensRejected,
    /// Show the page even if the image upload never reported that it finished.
    Reveal(u64),
}

#[derive(Default)]
struct Frame {
    shot: Option<Arc<win::Shot>>,
    /// The image for search by picture (base64 PNG).
    image: String,
    /// Waiting for the search page to load; true means Yandex.
    upload: Option<bool>,
}

fn data_dir(var: &str) -> PathBuf {
    let p = std::env::var_os(var).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Searcle");
    let _ = std::fs::create_dir_all(&p);
    p
}

/// The app used to be called Obvodka: take over its settings, key and history.
fn migrate() {
    let Some(base) = std::env::var_os("APPDATA").map(PathBuf::from) else { return };
    let (old, new) = (base.join("Obvodka"), base.join("Searcle"));
    if old.is_dir() && !new.join("settings.json").exists() && !new.join("history.json").exists() {
        let _ = std::fs::remove_dir(&new);
        let _ = std::fs::rename(old, new);
    }
}

fn load_settings() -> Settings {
    let mut s: Settings = std::fs::read(data_dir("APPDATA").join("settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if s.ui_lang != "ru" && s.ui_lang != "en" {
        s.ui_lang = win::default_lang();
    }
    s
}

fn save_settings(s: &Settings) {
    if let Ok(b) = serde_json::to_vec_pretty(s) {
        let _ = std::fs::write(data_dir("APPDATA").join("settings.json"), b);
    }
}

fn history_path() -> PathBuf {
    data_dir("APPDATA").join("history.json")
}

fn image_path(id: u64) -> PathBuf {
    let dir = data_dir("APPDATA").join("history");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{id}.png"))
}

fn load_history() -> Vec<Entry> {
    std::fs::read(history_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_history(list: &[Entry]) {
    if let Ok(b) = serde_json::to_vec(list) {
        let _ = std::fs::write(history_path(), b);
    }
}

fn remember(list: &mut Vec<Entry>, kind: &str, q: &str, engine: &str, thumb: String) -> u64 {
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let e = Entry { id, kind: kind.into(), q: q.into(), engine: engine.into(), thumb };
    for old in logic::history_push(list, e) {
        let _ = std::fs::remove_file(image_path(old));
    }
    save_history(list);
    id
}

fn public_settings(s: &Settings, active: Option<usize>) -> Value {
    json!({
        "ui_lang": s.ui_lang, "theme": s.theme, "hotkey": s.hotkey, "engine": s.engine, "target": s.target, "source": s.source, "cursor_fix": s.cursor_fix,
        "model": s.model, "urban": s.urban, "draw_cursor": s.draw_cursor, "auto_image": s.auto_image, "has_key": !s.key_enc.is_empty(),
        "autostart": win::autostart(),
        "active_hotkey": active.map(|i| HOTKEYS[i]),
    })
}

fn web_theme(s: &Settings) -> Theme {
    if logic::is_light_theme(&s.theme) { Theme::Light } else { Theme::Dark }
}

fn respond(mime: &str, body: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(body))
        .expect("static headers")
}

const UPLOAD_GOOGLE: &str = include_str!("../ui/upload_google.js");
const UPLOAD_YANDEX: &str = include_str!("../ui/upload_yandex.js");

/// The image is sent from the search engine's own page: it rejects requests from other origins (403).
/// Custom arguments replace wry's defaults, so the first repeats them.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
--autoplay-policy=no-user-gesture-required";
/// Optional cursor fix: no DirectComposition, so the GPU keeps pages off a separate overlay plane.
const CURSOR_FIX_ARG: &str = " --disable-direct-composition";

fn upload_start(yandex: bool) -> String {
    if yandex {
        "https://yandex.ru/robots.txt".into()
    } else {
        "https://www.google.com/robots.txt".into()
    }
}

/// While the image uploads, the page sits beyond the window edge: it counts as visible
/// and can finish its layout without the user seeing it.
fn browser_bounds(r: Rect, offscreen: bool) -> wry::Rect {
    wry::Rect {
        position: LogicalPosition::new(if offscreen { r.x + 20000.0 } else { r.x }, r.y).into(),
        size: LogicalSize::new(r.w, r.h).into(),
    }
}

fn rect_of(v: &Value) -> Option<Rect> {
    serde_json::from_value(v.clone()).ok()
}

fn js(proxy: &EventLoopProxy<Msg>, call: &str, data: Value) {
    let _ = proxy.send_event(Msg::Js(format!("window.app&&app.{call}({data})")));
}

pub fn run() {
    let quit = std::env::args().any(|a| a == "--quit");
    if !win::single_instance(quit) {
        return;
    }
    let background = std::env::args().any(|a| a == "--background");

    migrate();
    let mut settings = load_settings();
    let event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Searcle")
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_undecorated_shadow(false)
        .with_inner_size(PhysicalSize::new(800u32, 600u32))
        .build(&event_loop)
        .expect("window");
    let hwnd = window.hwnd();
    win::disable_transitions(hwnd);

    let frame = Arc::new(Mutex::new(Frame::default()));
    let mut ctx = WebContext::new(Some(data_dir("LOCALAPPDATA").join("WebView2")));

    let full = |s: PhysicalSize<u32>| wry::Rect {
        position: PhysicalPosition::new(0, 0).into(),
        size: s.into(),
    };

    let (f2, p2) = (frame.clone(), proxy.clone());
    // Both views share one WebView2 environment, so the arguments are fixed until restart.
    let cursor_fix = settings.cursor_fix;
    let browser_args = format!("{BROWSER_ARGS}{}", if cursor_fix { CURSOR_FIX_ARG } else { "" });
    let ui = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_additional_browser_args(&browser_args)
        .with_bounds(full(window.inner_size()))
        .with_custom_protocol("app".into(), move |_, req| match req.uri().path() {
            "/" => respond("text/html; charset=utf-8", UI.as_bytes().to_vec()),
            "/shot" => {
                let shot = f2.lock().ok().and_then(|f| f.shot.clone());
                match shot {
                    Some(s) => respond("image/bmp", logic::bmp(&s.bgra, s.w, s.h)),
                    None => respond("text/plain", Vec::new()),
                }
            }
            _ => respond("text/plain", Vec::new()),
        })
        .with_url("http://app.localhost/")
        .with_navigation_handler(|u| u.starts_with("http://app.localhost/"))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false)
        .with_ipc_handler(move |r| {
            if let Ok(v) = serde_json::from_str(r.body()) {
                let _ = p2.send_event(Msg::Ipc(v));
            }
        })
        .build_as_child(&window);

    let ui = match ui {
        Ok(v) => v,
        Err(e) => {
            win::message_box(
                "Searcle",
                &format!("Could not start the WebView2 Runtime. Install Microsoft Edge WebView2 Runtime and run the app again.\n\n{e}"),
            );
            return;
        }
    };

    let start_index = HOTKEYS.iter().position(|h| *h == settings.hotkey).unwrap_or(0);
    let p3 = proxy.clone();
    win::start_host(start_index, settings.ui_lang == "ru", move |s| {
        let _ = p3.send_event(Msg::Signal(s));
    });

    let mut browser: Option<WebView> = None;
    // While the image is uploading, the helper page stays hidden.
    let mut uploading = false;
    let mut upload_seq: u64 = 0;
    let mut browser_wanted = false;
    let mut slot: Option<Rect> = None;
    let mut history = load_history();
    // Words to add to the image once it has loaded.
    let mut refine: Option<String> = None;
    let mut seq: u64 = 0;
    let mut visible = false;
    let mut pending: Option<Instant> = None;
    let mut page_ready = false;
    let mut active_hotkey: Option<usize> = None;
    let mut show_on_boot = !background;

    event_loop.run(move |event, _, flow| {
        *flow = match pending {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        };

        macro_rules! hide {
            () => {{
                visible = false;
                pending = None;
                uploading = false;
                browser_wanted = false;
                refine = None;
                window.set_visible(false);
                if let Some(b) = &browser {
                    let _ = b.set_visible(false);
                    let _ = b.load_url("about:blank");
                }
                let _ = ui.evaluate_script("window.app&&app.reset()");
                // While the overlay is closed, the pages draw nothing and release memory.
                let _ = ui.set_visible(false);
                let _ = ui.set_memory_usage_level(MemoryUsageLevel::Low);
                if let Some(b) = &browser {
                    let _ = b.set_memory_usage_level(MemoryUsageLevel::Low);
                }
                if let Ok(mut f) = frame.lock() {
                    *f = Frame::default();
                }
            }};
        }
        macro_rules! show {
            () => {{
                pending = None;
                let shot = frame.lock().ok().and_then(|f| f.shot.clone());
                if let Some(s) = shot {
                    visible = true;
                    win::place(window.hwnd(), s.x, s.y, s.w, s.h);
                    window.set_visible(true);
                    win::place(window.hwnd(), s.x, s.y, s.w, s.h);
                    win::activate(window.hwnd());
                    let _ = ui.set_bounds(full(PhysicalSize::new(s.w, s.h)));
                    let _ = ui.focus();
                    let _ = ui.evaluate_script("window.app&&app.shown()");
                }
            }};
        }
        macro_rules! begin {
            ($open_settings:expr) => {{
                if page_ready {
                    if visible {
                        hide!();
                    }
                    if let Some(shot) = win::capture() {
                        let _ = ui.set_memory_usage_level(MemoryUsageLevel::Normal);
                        let _ = ui.set_visible(true);
                        if let Some(b) = &browser {
                            let _ = b.set_memory_usage_level(MemoryUsageLevel::Normal);
                        }
                        seq += 1;
                        window.set_outer_position(PhysicalPosition::new(shot.x, shot.y));
                        window.set_inner_size(PhysicalSize::new(shot.w, shot.h - 1));
                        let _ = ui.set_bounds(full(PhysicalSize::new(shot.w, shot.h)));
                        if let Ok(mut f) = frame.lock() {
                            f.shot = Some(Arc::new(shot));
                        }
                        let _ = ui.evaluate_script(&format!(
                            "app.start({})",
                            json!({"seq": seq, "url": format!("http://app.localhost/shot?n={seq}"), "settings": $open_settings})
                        ));
                        // Safety net: show the window even if the page did not respond.
                        pending = Some(Instant::now() + Duration::from_millis(1200));
                        *flow = ControlFlow::WaitUntil(pending.unwrap());
                    }
                }
            }};
        }
        macro_rules! start_upload {
            () => {{
                uploading = true;
                upload_seq += 1;
                let (n, p) = (upload_seq, proxy.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(9));
                    let _ = p.send_event(Msg::Reveal(n));
                });
                if let (Some(b), Some(r)) = (&browser, slot) {
                    let _ = b.set_bounds(browser_bounds(r, true));
                }
            }};
        }
        macro_rules! reveal {
            () => {{
                uploading = false;
                let _ = ui.evaluate_script("window.app&&app.pageShown()");
                if browser_wanted {
                    if let (Some(b), Some(r)) = (&browser, slot) {
                        let _ = b.set_bounds(browser_bounds(r, false));
                        let _ = b.set_visible(true);
                    }
                }
            }};
        }
        macro_rules! ensure_browser {
            ($bounds:expr) => {{
                if browser.is_none() {
                    let p4 = proxy.clone();
                    let p5 = proxy.clone();
                    let p6 = proxy.clone();
                    browser = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_additional_browser_args(&browser_args)
                        .with_bounds($bounds)
                        .with_visible(false)
                        .with_on_page_load_handler(move |event, url| {
                            if matches!(event, PageLoadEvent::Finished) {
                                let _ = p6.send_event(Msg::PageLoaded(url));
                            }
                        })
                        // Web addresses only: no external apps or files.
                        .with_navigation_handler(|u| {
                            u.starts_with("https://") || u.starts_with("http://") || u == "about:blank"
                        })
                        // "Open in new tab" links open in this same panel, not in a browser.
                        .with_new_window_req_handler(move |u, _| {
                            let _ = p4.send_event(Msg::Navigate(u));
                            NewWindowResponse::Deny
                        })
                        .with_download_started_handler(|_, _| false)
                        .with_initialization_script(
                            "addEventListener('keydown',e=>{if(e.key==='Escape')window.ipc.postMessage('esc')},true);\
                             addEventListener('DOMContentLoaded',()=>{if(location.host==='lens.google.com'&&\
                             /^\\s*403\\./m.test(document.body.innerText.slice(0,200)))window.ipc.postMessage('lens403')})",
                        )
                        // Pages from the internet get only a few harmless commands.
                        .with_ipc_handler(move |r| {
                            let msg = match r.body().as_str() {
                                "esc" => Msg::BrowserEsc,
                                "lens403" => Msg::LensRejected,
                                "uploadfail" => Msg::Reveal(u64::MAX),
                                _ => return,
                            };
                            let _ = p5.send_event(msg);
                        })
                        .build_as_child(&window)
                        .ok();
                    if cursor_fix {
                        win::clip_siblings(window.hwnd());
                    }
                }
            }};
        }
        macro_rules! show_browser {
            ($url:expr, $r:expr) => {{
                let r: Rect = $r;
                slot = Some(r);
                let bounds = browser_bounds(r, uploading);
                ensure_browser!(bounds);
                if let Some(b) = &browser {
                    let _ = b.set_theme(web_theme(&settings));
                    let _ = b.set_bounds(bounds);
                    if let Some(u) = $url {
                        let u: String = u;
                        let _ = b.load_url(&u);
                    }
                    browser_wanted = true;
                    let _ = b.set_visible(true);
                }
            }};
        }

        match event {
            Event::NewEvents(tao::event::StartCause::ResumeTimeReached { .. }) => {
                if pending.is_some_and(|t| Instant::now() >= t) {
                    show!();
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => hide!(),
            Event::WindowEvent { event: WindowEvent::Focused(false), .. } => {
                if visible && !win::is_foreground(window.hwnd()) {
                    hide!();
                }
            }
            Event::WindowEvent { event: WindowEvent::Resized(s), .. } => {
                let shot = frame.lock().ok().and_then(|f| f.shot.as_ref().map(|x| PhysicalSize::new(x.w, x.h)));
                let _ = ui.set_bounds(full(shot.unwrap_or(s)));
            }
            Event::UserEvent(Msg::Js(code)) => {
                let _ = ui.evaluate_script(&code);
            }
            Event::UserEvent(Msg::BrowserEsc) => hide!(),
            Event::UserEvent(Msg::Navigate(u)) => {
                if let Some(b) = &browser {
                    if u.starts_with("https://") || u.starts_with("http://") {
                        let _ = b.load_url(&u);
                    }
                }
            }
            Event::UserEvent(Msg::PageLoaded(url)) => {
                if let Some(b) = &browser {
                    let _ = b.evaluate_script(&logic::corner_script(&settings.theme));
                }
                if !uploading {
                    let _ = ui.evaluate_script("window.app&&app.pageShown()");
                }
                if url.contains("/robots.txt") {
                    let job = frame.lock().ok().and_then(|mut f| f.upload.take().map(|y| (y, f.image.clone())));
                    if let (Some((yandex, png)), Some(b)) = (job, &browser) {
                        let script = if yandex { UPLOAD_YANDEX } else { UPLOAD_GOOGLE };
                        let _ = b.evaluate_script(&script.replace("__PNG__", &png));
                    }
                } else if uploading && url.starts_with("https://") && !url.contains("/v3/upload") {
                    // The /v3/upload address stays only on the rejection page, so it is not shown.
                    let next = refine.take().and_then(|q| logic::refine_url(&url, &q));
                    match (next, &browser) {
                        (Some(u), Some(b)) => {
                            let _ = b.load_url(&u);
                        }
                        _ => {
                            // Let the page finish drawing the image before showing it.
                            let (n, p) = (upload_seq, proxy.clone());
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(450));
                                let _ = p.send_event(Msg::Reveal(n));
                            });
                        }
                    }
                }
            }
            Event::UserEvent(Msg::LensRejected) => {
                let have = frame.lock().ok().is_some_and(|mut f| {
                    let have = !f.image.is_empty();
                    if have {
                        f.upload = Some(true);
                    }
                    have
                });
                if have {
                    start_upload!();
                    if let Some(b) = &browser {
                        let _ = b.load_url(&upload_start(true));
                        let _ = ui.evaluate_script("window.app&&app.lensFallback()");
                    }
                }
            }
            Event::UserEvent(Msg::Reveal(n)) => {
                if uploading && (n == upload_seq || n == u64::MAX) {
                    reveal!();
                }
            }
            Event::UserEvent(Msg::Signal(signal)) => match signal {
                win::Signal::Capture => {
                    if visible {
                        hide!();
                    } else {
                        begin!(false);
                    }
                }
                win::Signal::Settings => begin!(true),
                win::Signal::Quit => {
                    win::remove_tray();
                    *flow = ControlFlow::Exit;
                }
                win::Signal::Hotkey(i) => {
                    active_hotkey = i;
                    let _ = ui.evaluate_script(&format!("window.app&&app.settings({})", public_settings(&settings, i)));
                }
            },
            Event::UserEvent(Msg::Ipc(m)) => {
                let id = m["id"].as_u64().unwrap_or(0);
                match m["t"].as_str().unwrap_or("") {
                    "boot" => {
                        page_ready = true;
                        ensure_browser!(wry::Rect {
                            position: LogicalPosition::new(0, 0).into(),
                            size: LogicalSize::new(1, 1).into(),
                        });
                        let _ = ui.evaluate_script(&format!("app.settings({})", public_settings(&settings, active_hotkey)));
                        // A manual launch (not from autostart) opens settings right away.
                        if show_on_boot {
                            show_on_boot = false;
                            begin!(true);
                        } else {
                            let _ = ui.set_visible(false);
                        }
                    }
                    "ready" => {
                        if pending.is_some() && m["seq"].as_u64() == Some(seq) {
                            show!();
                        }
                    }
                    "close" => hide!(),
                    "ocr" => {
                        let shot = frame.lock().ok().and_then(|f| f.shot.clone());
                        if let (Some(s), Some(r)) = (shot, rect_of(&m["rect"])) {
                            let p = proxy.clone();
                            std::thread::spawn(move || {
                                let out = match win::ocr(&s.bgra, s.w, s.h, r) {
                                    Ok((words, no_ru)) => json!({"id": id, "words": words, "no_ru": no_ru}),
                                    Err(e) => json!({"id": id, "words": [], "error": e}),
                                };
                                js(&p, "ocr", out);
                            });
                        }
                    }
                    "translate" => {
                        let text = m["text"].as_str().unwrap_or("").chars().take(5000).collect::<String>();
                        let image = rect_of(&m["image"]).and_then(|r| {
                            let s = frame.lock().ok()?.shot.clone()?;
                            let r = logic::clamp_rect(r, s.w, s.h)?;
                            win::png_b64(&s.bgra, s.w, r, 1600.0)
                        });
                        let job = net::Job {
                            text,
                            context: m["context"].as_str().unwrap_or("").chars().take(1500).collect(),
                            source: settings.source.clone(),
                            target: m["target"].as_str().unwrap_or("auto").into(),
                            ui: settings.ui_lang.clone(),
                            key: if settings.key_enc.is_empty() { String::new() } else { win::unprotect(&settings.key_enc) },
                            model: settings.model.clone(),
                            urban: settings.urban,
                            image_png_b64: image,
                        };
                        let p = proxy.clone();
                        std::thread::spawn(move || {
                            let out = match net::translate(job) {
                                Ok(t) => json!({"id": id, "result": t}),
                                Err(e) => json!({"id": id, "error": e}),
                            };
                            js(&p, "translated", out);
                        });
                    }
                    "blocks" => {
                        let items: Vec<String> = m["items"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .take(400)
                                    .map(|s| s.as_str().unwrap_or("").replace('\n', " ").chars().take(1500).collect())
                                    .collect()
                            })
                            .unwrap_or_default();
                        let target = m["target"].as_str().unwrap_or("ru").to_string();
                        let key = if settings.key_enc.is_empty() { String::new() } else { win::unprotect(&settings.key_enc) };
                        let model = settings.model.clone();
                        let source = settings.source.clone();
                        let p = proxy.clone();
                        std::thread::spawn(move || {
                            let out = match net::translate_blocks(&items, &source, &target, &key, &model) {
                                Ok(b) => json!({"id": id, "items": b.items, "engine": b.engine, "warning": b.warning}),
                                Err(e) => json!({"id": id, "error": e}),
                            };
                            js(&p, "blocksDone", out);
                        });
                    }
                    "testKey" => {
                        let typed = m["key"].as_str().unwrap_or("").trim().to_string();
                        let key = if !typed.is_empty() {
                            typed
                        } else if settings.key_enc.is_empty() {
                            String::new()
                        } else {
                            win::unprotect(&settings.key_enc)
                        };
                        let model = m["model"].as_str().unwrap_or("").trim().to_string();
                        let p = proxy.clone();
                        std::thread::spawn(move || {
                            let items = ["no cap, this is fire".to_string()];
                            let out = match net::translate_blocks(&items, "en", "ru", &key, &model) {
                                Ok(b) => json!({"sample": b.items[0], "engine": b.engine, "warning": b.warning, "key": !key.is_empty()}),
                                Err(e) => json!({"error": e}),
                            };
                            js(&p, "keyTested", out);
                        });
                    }
                    "search" => {
                        if let Some(r) = rect_of(&m["rect"]) {
                            let engine = m["engine"].as_str().unwrap_or(&settings.engine).to_string();
                            let q = m["query"].as_str().unwrap_or("").trim().to_string();
                            let adding = m["refine"].as_bool() == Some(true);
                            let target = if adding && !uploading {
                                browser.as_ref().and_then(|b| b.url().ok()).and_then(|u| logic::refine_url(&u, &q))
                            } else {
                                None
                            };
                            if adding && uploading {
                                refine = Some(q);
                                show_browser!(None::<String>, r);
                            } else if let Some(u) = target {
                                if let Some(e) = history.iter_mut().find(|e| e.kind == "image") {
                                    e.q = q;
                                    save_history(&history);
                                }
                                show_browser!(Some(u), r);
                            } else {
                                uploading = false;
                                refine = None;
                                remember(&mut history, "text", &q, &engine, String::new());
                                let url = logic::search_url(&engine, &q, &settings.ui_lang);
                                show_browser!(Some(url), r);
                            }
                        }
                    }
                    "lens" => {
                        let crop = rect_of(&m["crop"]).and_then(|r| {
                            let s = frame.lock().ok()?.shot.clone()?;
                            let r = logic::clamp_rect(r, s.w, s.h)?;
                            Some((win::png_b64(&s.bgra, s.w, r, 1200.0)?, win::png_b64(&s.bgra, s.w, r, 96.0)?))
                        });
                        if let (Some((png, thumb)), Some(r)) = (crop, rect_of(&m["rect"])) {
                            let engine = m["engine"].as_str().unwrap_or("google").to_string();
                            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&png) {
                                let id = remember(&mut history, "image", "", &engine, thumb);
                                let _ = std::fs::write(image_path(id), bytes);
                                let yandex = engine == "yandex";
                                if let Ok(mut f) = frame.lock() {
                                    f.image = png;
                                    f.upload = Some(yandex);
                                }
                                refine = None;
                                start_upload!();
                                show_browser!(Some(upload_start(yandex)), r);
                            }
                        }
                    }
                    "history" => {
                        let _ = ui.evaluate_script(&format!("app.history({})", json!(history)));
                    }
                    "histOpen" => {
                        let found = history.iter().find(|e| e.id == id).cloned();
                        if let (Some(e), Some(r)) = (found, rect_of(&m["rect"])) {
                            if let Ok(bytes) = std::fs::read(image_path(e.id)) {
                                let yandex = e.engine == "yandex";
                                if let Ok(mut f) = frame.lock() {
                                    f.image = base64::engine::general_purpose::STANDARD.encode(bytes);
                                    f.upload = Some(yandex);
                                }
                                refine = (!e.q.is_empty()).then_some(e.q);
                                start_upload!();
                                show_browser!(Some(upload_start(yandex)), r);
                            }
                        }
                    }
                    "histDel" => {
                        history.retain(|e| e.id != id);
                        let _ = std::fs::remove_file(image_path(id));
                        save_history(&history);
                        let _ = ui.evaluate_script(&format!("app.history({})", json!(history)));
                    }
                    "histClear" => {
                        for e in history.drain(..) {
                            let _ = std::fs::remove_file(image_path(e.id));
                        }
                        save_history(&history);
                        let _ = ui.evaluate_script("app.history([])");
                    }
                    "browser" => {
                        if let Some(r) = rect_of(&m["rect"]) {
                            if browser.is_some() {
                                show_browser!(None::<String>, r);
                            }
                        }
                    }
                    "browserHide" => {
                        browser_wanted = false;
                        if let Some(b) = &browser {
                            let _ = b.set_visible(false);
                        }
                        let _ = ui.focus();
                    }
                    "back" => {
                        if let Some(b) = &browser {
                            let _ = b.evaluate_script("history.back()");
                        }
                    }
                    "copy" => win::set_clipboard(m["text"].as_str().unwrap_or("")),
                    "save" => {
                        let v = &m["settings"];
                        let get = |k: &str, old: &str| v[k].as_str().unwrap_or(old).to_string();
                        settings.ui_lang = get("ui_lang", &settings.ui_lang);
                        settings.theme = get("theme", &settings.theme);
                        settings.hotkey = get("hotkey", &settings.hotkey);
                        settings.engine = get("engine", &settings.engine);
                        settings.target = get("target", &settings.target);
                        settings.source = get("source", &settings.source);
                        settings.cursor_fix = v["cursor_fix"].as_bool().unwrap_or(settings.cursor_fix);
                        settings.model = get("model", &settings.model).trim().to_string();
                        settings.urban = v["urban"].as_bool().unwrap_or(settings.urban);
                        settings.draw_cursor = v["draw_cursor"].as_bool().unwrap_or(settings.draw_cursor);
                        settings.auto_image = v["auto_image"].as_bool().unwrap_or(settings.auto_image);
                        if let Some(k) = v["key"].as_str().map(str::trim).filter(|k| !k.is_empty()) {
                            settings.key_enc = win::protect(k);
                        }
                        if v["remove_key"].as_bool() == Some(true) {
                            settings.key_enc.clear();
                        }
                        if let Some(a) = v["autostart"].as_bool() {
                            win::set_autostart(a);
                        }
                        save_settings(&settings);
                        win::set_tray_lang(settings.ui_lang == "ru");
                        if let Some(i) = HOTKEYS.iter().position(|h| *h == settings.hotkey) {
                            win::change_hotkey(i);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    });
}
