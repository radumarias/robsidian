//! P0-S6 spike: the web editor bundle in a GPUI window through `gpui-webview`.
//!
//! - The page is served from `web/dist` by a Wry custom protocol, so nothing is fetched from a
//!   network (`robsidian://localhost/` on macOS and Linux, `http://robsidian.localhost/` on
//!   Windows, where WebView2 maps custom schemes to that form).
//! - A two-way bridge: the page posts JSON with `window.ipc.postMessage`, the host answers by
//!   evaluating `window.__robsidian.receive(json)`.
//! - A GPUI side panel with a focusable box that records the keys GPUI gets, and a red GPUI
//!   overlay that straddles the panel and the webview, to see which one is on top.
//!
//! Every observation is printed as one `EVT {json}` line on stdout. Commands come on stdin, one
//! per line (`help` lists them), so `check-x11.py` can drive it and the owner can type them.

use std::{
    borrow::Cow,
    collections::HashMap,
    io::{BufRead as _, Write as _},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

use futures::{StreamExt as _, channel::mpsc};
use gpui_kit::{prelude::FluentBuilder as _, *};
use gpui_webview::WebView;
use serde_json::{Value, json};
use wry::http::{Request, Response, StatusCode, header::CONTENT_TYPE};

actions!(spike, [Palette]);

const SCHEME: &str = "robsidian";
#[cfg(target_os = "windows")]
const START_URL: &str = "http://robsidian.localhost/index.html";
#[cfg(not(target_os = "windows"))]
const START_URL: &str = "robsidian://localhost/index.html";

const PANEL_WIDTH: f32 = 320.;
/// Window-relative overlay box: x 220..420 crosses the panel's right edge at 320.
const OVERLAY: (f32, f32, f32, f32) = (220., 140., 200., 120.);

const SAMPLE_NOTE: &str = "# Welcome\n\nA note opened by the **GPUI host** over the bridge.\n\n- [ ] a task\n- [[Another note]] link\n\nInline math $e^{i\\pi}+1=0$.\n";

/// Prints one observation for the check script.
fn emit(value: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "EVT {value}");
    let _ = out.flush();
}

enum Inbound {
    /// A message the page posted.
    Ipc(String),
    /// A command line from stdin.
    Command(String),
}

struct Spike {
    box_focus: FocusHandle,
    webview: Entity<WebView>,
    overlay: bool,
    gpui_typed: String,
    last_page_event: String,
    pings: HashMap<u64, Instant>,
    rtts: Vec<Duration>,
    ping_target: u64,
    blob_started: Option<Instant>,
}

impl Spike {
    fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let (tx, mut rx) = mpsc::unbounded::<Inbound>();
        let dist = dist_dir();
        emit(
            json!({"src": "host", "kind": "start", "dist": dist.display().to_string(),
            "url": START_URL, "gpui_fast": gpui_kit::GPUI_FAST}),
        );

        let ipc_tx = tx.clone();
        let builder = wry::WebViewBuilder::new()
            .with_custom_protocol(SCHEME.into(), move |_, request| serve(&dist, &request))
            .with_ipc_handler(move |request: Request<String>| {
                let _ = ipc_tx.unbounded_send(Inbound::Ipc(request.into_body()));
            })
            // Only our own pages: anything else (a pasted link, a stray redirect) stays out.
            .with_navigation_handler(|url| {
                let allowed = url.starts_with("robsidian://")
                    || url.starts_with("http://robsidian.localhost/");
                if !allowed {
                    emit(json!({"src": "host", "kind": "navigation-blocked", "url": url}));
                }
                allowed
            })
            .with_devtools(std::env::var_os("SPIKE_DEVTOOLS").is_some())
            .with_url(START_URL);
        let webview =
            cx.new(|cx| WebView::build(builder, window, cx).expect("failed to build the webview"));

        // Commands from stdin, read on a thread and handled on the GPUI thread.
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if tx.unbounded_send(Inbound::Command(line)).is_err() {
                    break;
                }
            }
        });

        let this = cx.new(|cx: &mut Context<Self>| {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(message) = rx.next().await {
                    let handled = this.update_in(cx, |this: &mut Self, window, cx| match message {
                        Inbound::Ipc(text) => this.on_page_message(&text, window, cx),
                        Inbound::Command(line) => this.on_command(line.trim(), window, cx),
                    });
                    if handled.is_err() {
                        break;
                    }
                }
            })
            .detach();

            Self {
                box_focus: cx.focus_handle(),
                webview,
                overlay: true,
                gpui_typed: String::new(),
                last_page_event: String::new(),
                pings: HashMap::new(),
                rtts: Vec::new(),
                ping_target: 0,
                blob_started: None,
            }
        });

        // Every keystroke GPUI dispatches, whichever element has GPUI focus.
        let observed = this.downgrade();
        cx.observe_keystrokes(move |event, window, cx| {
            let focus = observed
                .upgrade()
                .map(|this| this.read(cx).focus_owner(window, cx))
                .unwrap_or("gone");
            emit(
                json!({"src": "gpui", "kind": "keystroke", "key": keystroke_text(&event.keystroke),
                "focus": focus}),
            );
        })
        .detach();
        this
    }

    fn focus_owner(&self, window: &Window, cx: &App) -> &'static str {
        if self.box_focus.is_focused(window) {
            "gpui-box"
        } else if self.webview.read(cx).focus_handle(cx).is_focused(window) {
            "webview"
        } else {
            "other"
        }
    }

    fn send(&self, message: Value, cx: &App) {
        let script = format!("window.__robsidian && window.__robsidian.receive({message})");
        if let Err(error) = self.webview.read(cx).evaluate_script(&script) {
            emit(json!({"src": "host", "kind": "eval-error", "error": error.to_string()}));
        }
    }

    fn on_page_message(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let received = Instant::now();
        let Ok(mut message) = serde_json::from_str::<Value>(text) else {
            emit(json!({"src": "host", "kind": "bad-ipc", "bytes": text.len()}));
            return;
        };
        match message["type"].as_str().unwrap_or("") {
            "pong" => {
                let n = message["n"].as_u64().unwrap_or(0);
                if let Some(sent) = self.pings.remove(&n) {
                    self.rtts.push(received - sent);
                }
                if n + 1 < self.ping_target {
                    self.ping(n + 1, cx);
                } else if self.pings.is_empty() {
                    self.report_pings();
                }
                return;
            }
            "blobAck" => {
                let ms = self
                    .blob_started
                    .take()
                    .map(|t| t.elapsed().as_secs_f64() * 1e3);
                emit(
                    json!({"src": "host", "kind": "blob-to-js", "size": message["size"], "ms": ms}),
                );
                return;
            }
            "blob" => {
                let ms = self
                    .blob_started
                    .take()
                    .map(|t| t.elapsed().as_secs_f64() * 1e3);
                let size = message["data"].as_str().map_or(0, str::len);
                emit(json!({"src": "host", "kind": "blob-to-rust", "size": size, "ms": ms}));
                return;
            }
            "shortcut" => {
                // The page hands app shortcuts back; dispatch them as the GPUI action.
                window.dispatch_action(Box::new(Palette), cx);
            }
            _ => {}
        }
        self.last_page_event = format!(
            "{} {}",
            message["type"],
            message.get("key").unwrap_or(&Value::Null)
        );
        message["src"] = "page".into();
        emit(message);
        cx.notify();
    }

    fn ping(&mut self, n: u64, cx: &App) {
        self.pings.insert(n, Instant::now());
        self.send(json!({"type": "ping", "n": n}), cx);
    }

    fn report_pings(&mut self) {
        let mut us: Vec<f64> = self.rtts.drain(..).map(|d| d.as_secs_f64() * 1e6).collect();
        us.sort_by(f64::total_cmp);
        let at = |q: f64| {
            us.get(((us.len() as f64 - 1.) * q).round() as usize)
                .copied()
        };
        emit(
            json!({"src": "host", "kind": "ping-report", "count": us.len(),
            "median_us": at(0.5), "p95_us": at(0.95), "max_us": us.last()}),
        );
    }

    fn on_command(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (command, arg) = line.split_once(' ').unwrap_or((line, ""));
        match command {
            "" => return,
            "open" => {
                let text = if arg.is_empty() {
                    SAMPLE_NOTE.to_string()
                } else {
                    arg.replace("\\n", "\n")
                };
                self.send(
                    json!({"type": "open", "path": "Welcome.md", "text": text}),
                    cx,
                );
            }
            "ping" => {
                self.ping_target = arg.parse().unwrap_or(100);
                self.rtts.clear();
                self.ping(0, cx);
            }
            "blob-to-js" => {
                let size: usize = arg.parse().unwrap_or(1 << 20);
                let data = "y".repeat(size);
                self.blob_started = Some(Instant::now());
                self.send(json!({"type": "blob", "size": size, "data": data}), cx);
            }
            "blob-to-rust" => {
                self.blob_started = Some(Instant::now());
                self.send(
                    json!({"type": "sendBlob", "size": arg.parse().unwrap_or(1usize << 20)}),
                    cx,
                );
            }
            "get-text" => self.send(json!({"type": "getText"}), cx),
            "focus-web" => {
                // GPUI focus to the webview's handle, then the page's own focus.
                let handle = self.webview.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                let result = self.webview.read(cx).focus();
                self.send(json!({"type": "focus"}), cx);
                emit(json!({"src": "host", "kind": "focus-web", "ok": result.is_ok()}));
            }
            "focus-gpui" => {
                window.focus(&self.box_focus, cx);
                emit(json!({"src": "host", "kind": "focus-gpui"}));
            }
            "gpui-write-clipboard" => {
                cx.write_to_clipboard(ClipboardItem::new_string(arg.to_string()));
                emit(json!({"src": "host", "kind": "gpui-write-clipboard", "text": arg}));
            }
            "gpui-read-clipboard" => {
                let started = Instant::now();
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                emit(
                    json!({"src": "host", "kind": "gpui-read-clipboard", "text": text,
                    "ms": started.elapsed().as_secs_f64() * 1e3}),
                );
            }
            // GPUI's X11 clipboard read blocks the GPUI thread until the owner answers. When the
            // owner is the page, that is GTK on this same thread, which cannot answer. GTK's own
            // read serves a selection this process owns directly.
            #[cfg(target_os = "linux")]
            "gtk-read-clipboard" => {
                let started = Instant::now();
                let text = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD)
                    .wait_for_text()
                    .map(|text| text.to_string());
                emit(
                    json!({"src": "host", "kind": "gtk-read-clipboard", "text": text,
                    "ms": started.elapsed().as_secs_f64() * 1e3}),
                );
            }
            "overlay" => {
                self.overlay = arg != "off";
                emit(json!({"src": "host", "kind": "overlay", "on": self.overlay}));
            }
            "web-visible" => {
                let result = self.webview.read(cx).set_visible(arg != "off");
                emit(
                    json!({"src": "host", "kind": "web-visible", "on": arg != "off", "ok": result.is_ok()}),
                );
            }
            "layout" => {
                let b = self.webview.read(cx).bounds();
                emit(
                    json!({"src": "host", "kind": "layout", "scale": window.scale_factor(),
                    "webview": [f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)],
                    "overlay": OVERLAY, "panel_width": PANEL_WIDTH,
                    "gpui_box": [16., 96., PANEL_WIDTH - 32., 32.]}),
                );
            }
            "status" => emit(
                json!({"src": "host", "kind": "status", "focus": self.focus_owner(window, cx),
                "gpui_typed": self.gpui_typed}),
            ),
            // `later SECS COMMAND`: for runs by hand, where the terminal has the focus. After the
            // delay the app activates its window, then runs the command.
            "later" => {
                let (secs, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let delay = Duration::from_secs_f64(secs.parse().unwrap_or(3.));
                let rest = rest.to_string();
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update_in(cx, |this: &mut Self, window, cx| {
                        cx.activate(true);
                        window.activate_window();
                        this.on_command(&rest, window, cx);
                    });
                })
                .detach();
            }
            "quit" => cx.quit(),
            _ => emit(
                json!({"src": "host", "kind": "help", "commands": ["open [text]", "ping N",
                "blob-to-js BYTES", "blob-to-rust BYTES", "get-text", "focus-web", "focus-gpui",
                "gpui-write-clipboard TEXT", "gpui-read-clipboard", "gtk-read-clipboard (Linux)", "overlay on|off",
                "web-visible on|off", "layout", "status", "later SECS COMMAND", "quit"]}),
            ),
        }
        cx.notify();
    }
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let box_focused = self.box_focus.is_focused(window);
        let line = |text: String| {
            div()
                .text_size(px(12.))
                .text_color(rgb(0xd0d6e0))
                .child(text)
        };
        let panel = div()
            .w(px(PANEL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(rgb(0x1e2430))
            .child(div().text_color(rgb(0xffffff)).child("GPUI panel"))
            .child(line("Click the box, then type: keys land here.".into()))
            .child(
                div()
                    .id("gpui-box")
                    .track_focus(&self.box_focus)
                    .absolute()
                    .left(px(16.))
                    .top(px(96.))
                    .w(px(PANEL_WIDTH - 32.))
                    .h(px(32.))
                    .px_2()
                    .bg(rgb(if box_focused { 0x2d4a7a } else { 0x2a303c }))
                    .border_1()
                    .border_color(rgb(if box_focused { 0x7aa2ff } else { 0x444c5c }))
                    .text_color(rgb(0xffffff))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.box_focus, cx);
                            emit(json!({"src": "gpui", "kind": "box-click"}));
                            cx.notify();
                        }),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        let key = keystroke_text(&event.keystroke);
                        emit(json!({"src": "gpui", "kind": "box-key", "key": key}));
                        if let Some(ch) = event.keystroke.key_char.as_ref() {
                            this.gpui_typed.push_str(ch);
                        }
                        cx.notify();
                    }))
                    .child(format!("> {}", self.gpui_typed)),
            )
            .child(div().h(px(64.)))
            .child(line(format!(
                "GPUI focus: {}",
                self.focus_owner(window, cx)
            )))
            .child(line(format!("last from page: {}", self.last_page_event)))
            .child(line(format!(
                "backend: {}",
                if gpui_kit::GPUI_FAST {
                    "gpui-fast"
                } else {
                    "gpui-pre"
                }
            )));

        let (x, y, w, h) = OVERLAY;
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x14181f))
            .on_action(cx.listener(|_, _: &Palette, _, _| {
                emit(json!({"src": "gpui", "kind": "action", "action": "palette"}));
            }))
            .child(panel)
            .child(div().flex_1().h_full().child(self.webview.clone()))
            .when(self.overlay, |root| {
                root.child(
                    deferred(
                        div()
                            .id("overlay")
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(w))
                            .h(px(h))
                            .bg(rgb(0xff0000))
                            .occlude()
                            .text_color(rgb(0xffffff))
                            .p_2()
                            .child("GPUI overlay"),
                    )
                    .with_priority(1),
                )
            })
    }
}

fn keystroke_text(keystroke: &Keystroke) -> String {
    let m = &keystroke.modifiers;
    let mut text = String::new();
    for (on, name) in [
        (m.control, "ctrl-"),
        (m.alt, "alt-"),
        (m.shift, "shift-"),
        (m.platform, "super-"),
    ] {
        if on {
            text.push_str(name);
        }
    }
    text.push_str(&keystroke.key);
    text
}

/// The built editor page: `SPIKE_DIST`, else `web/dist` next to the executable's sources.
fn dist_dir() -> PathBuf {
    std::env::var_os("SPIKE_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("web/dist"))
}

/// The custom protocol: files under `dist`, nothing else.
fn serve(dist: &Path, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = request.uri().path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let relative = Path::new(path);
    let safe = relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    let body = safe
        .then(|| std::fs::read(dist.join(relative)).ok())
        .flatten();
    emit(
        json!({"src": "protocol", "kind": "request", "uri": request.uri().to_string(),
        "status": if body.is_some() { 200 } else { 404 }}),
    );
    let mime = match relative.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    };
    match body {
        Some(bytes) => Response::builder()
            .header(CONTENT_TYPE, mime)
            .body(Cow::Owned(bytes))
            .expect("valid response"),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&b"not found"[..]))
            .expect("valid response"),
    }
}

fn main() {
    // gpui-webview's example: WebView2 does not show inside GPUI's DirectComposition swap chain.
    #[cfg(target_os = "windows")]
    // SAFETY: set before any thread starts.
    unsafe {
        std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "true");
    }

    // WebKitGTK embeds only in X11 windows, so Linux runs on X11 (XWayland under Wayland).
    #[cfg(target_os = "linux")]
    let app = gpui_kit::platform::linux(WindowingModes::X11);
    #[cfg(not(target_os = "linux"))]
    let app = gpui_kit::application();

    app.run(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("ctrl-shift-p", Palette, None)]);
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("P0-S6 gpui-webview".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, Spike::new)
            .expect("failed to open the window");
        cx.activate(true);
    });
}
