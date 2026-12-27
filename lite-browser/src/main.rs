#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Stage 2: native toolbar on the parent window, Servo in a child window below it.
mod tabs;
mod toolbar;

use std::{cell::RefCell, error::Error, rc::Rc, time::Instant};

use tabs::{Tab, Tabs};
use winit::event_loop::ControlFlow;
use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};

use embedder_traits::EventLoopWaker;
use euclid::Scale;
use servo::*;
use keyboard_types::{Key as PageKey, KeyState};
use url::Url;
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

#[derive(Clone)]
struct Waker(EventLoopProxy<()>);
impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> { Box::new(self.clone()) }
    fn wake(&self) { let _ = self.0.send_event(()); }
}

struct Shell {
    frame: Window,
    window: Window,
    context: Rc<WindowRenderingContext>,
    tabs: RefCell<Tabs>,
}
impl Shell {
    fn update(&self, view: &WebView, change: impl FnOnce(&mut Tab)) {
        if let Some(tab) = self.tabs.borrow_mut().by_id(view.id()) { change(tab); }
        self.frame.request_redraw();
    }
}
impl WebViewDelegate for Shell {
    fn notify_new_frame_ready(&self, _: WebView) { self.window.request_redraw(); }
    fn notify_page_title_changed(&self, view: WebView, title: Option<String>) {
        self.update(&view, |t| t.title = title.unwrap_or_default());
    }
    fn notify_url_changed(&self, view: WebView, url: Url) {
        self.update(&view, |t| t.url = url.to_string());
    }
    fn notify_load_status_changed(&self, view: WebView, status: LoadStatus) {
        self.update(&view, |t| t.loading = !matches!(status, LoadStatus::Complete));
    }
}

fn ram() -> String {
    // SAFETY: the struct is plain data and its size is passed along.
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let size = std::mem::size_of_val(&c) as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) == 0 { return String::new(); }
        format!("RAM {} MB", c.WorkingSetSize / 1_048_576)
    }
}

struct Running { servo: Servo, shell: Rc<Shell> }

impl Running {
    fn view(&self) -> Option<WebView> {
        let tabs = self.shell.tabs.borrow();
        tabs.list[tabs.active].view.clone()
    }

    fn new_tab(&self, url: String) {
        self.shell.tabs.borrow_mut().list.push(Tab { url, ..Default::default() });
        let last = self.shell.tabs.borrow().list.len() - 1;
        self.activate(last);
    }

    /// Shows a tab, rebuilding its view if it was sleeping.
    fn activate(&self, index: usize) {
        let (old, url, view) = {
            let mut tabs = self.shell.tabs.borrow_mut();
            let previous = tabs.active;
            let mut old = None;
            if previous != index {
                if let Some(tab) = tabs.list.get_mut(previous) {
                    tab.hidden_since = Some(Instant::now());
                    old = tab.view.clone();
                }
            }
            tabs.active = index;
            let tab = &mut tabs.list[index];
            tab.hidden_since = None;
            (old, tab.url.clone(), tab.view.clone())
        };
        if let Some(old) = old { old.hide(); }
        let view = view.unwrap_or_else(|| {
            let url = Url::parse(&url).unwrap_or_else(|_| Url::parse("about:blank").unwrap());
            let view = WebViewBuilder::new(&self.servo, self.shell.context.clone())
                .url(url)
                .hidpi_scale_factor(Scale::new(self.shell.window.scale_factor() as f32))
                .delegate(self.shell.clone())
                .build();
            let mut tabs = self.shell.tabs.borrow_mut();
            let tab = &mut tabs.list[index];
            tab.view = Some(view.clone());
            tab.loading = true;
            view
        });
        view.show();
        view.resize(content_size(&self.shell.frame));
        self.shell.window.request_redraw();
        self.shell.frame.request_redraw();
    }

    /// Returns false when the last tab was closed.
    fn close(&self, index: usize) -> bool {
        let (tab, next) = {
            let mut tabs = self.shell.tabs.borrow_mut();
            let tab = tabs.list.remove(index);
            tabs.closed.push(tab.url.clone());
            if tabs.list.is_empty() { return false; }
            if tabs.active > index { tabs.active -= 1; }
            tabs.active = tabs.active.min(tabs.list.len() - 1);
            (tab, tabs.active)
        };
        drop(tab);
        self.activate(next);
        true
    }

    fn sleep(&self, all: bool) {
        let views = self.shell.tabs.borrow_mut().sleep(all);
        if views.is_empty() { return; }
        drop(views);
        self.shell.frame.request_redraw();
    }
}

struct App {
    waker: Waker,
    url: Url,
    running: Option<Running>,
    cursor: (f32, f32),
    mods: ModifiersState,
    /// Text being typed in the address bar; `None` when the page has the keyboard.
    input: Option<String>,
    frame_pos: (f64, f64),
}

/// Page area below the toolbar.
fn content_size(frame: &Window) -> PhysicalSize<u32> {
    let size = frame.inner_size();
    let bar = (toolbar::HEIGHT * frame.scale_factor()) as u32;
    PhysicalSize::new(size.width.max(1), size.height.saturating_sub(bar).max(1))
}

fn to_url(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() { return None; }
    if text.contains("://") || text.starts_with("about:") { return Url::parse(text).ok(); }
    if text.contains('.') && !text.contains(' ') {
        return Url::parse(&format!("https://{text}")).ok();
    }
    Url::parse_with_params("https://duckduckgo.com/", [("q", text)]).ok()
}

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() { return; }
        let attrs = Window::default_attributes()
            .with_title("Lite Browser")
            .with_theme(Some(winit::window::Theme::Dark));
        let frame = el.create_window(attrs).expect("window");
        let bar = (toolbar::HEIGHT * frame.scale_factor()) as i32;
        let parent = frame.window_handle().expect("window handle").as_raw();
        let child = Window::default_attributes()
            .with_decorations(false)
            .with_position(PhysicalPosition::new(0, bar))
            .with_inner_size(content_size(&frame));
        // SAFETY: the parent lives in `Shell` next to the child and is dropped with it.
        let child = unsafe { child.with_parent_window(Some(parent)) };
        let window = el.create_window(child).expect("page window");
        let context = Rc::new(WindowRenderingContext::new(
            el.display_handle().expect("display handle"),
            window.window_handle().expect("window handle"),
            window.inner_size(),
        ).expect("rendering context"));
        let _ = context.make_current();
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(self.waker.clone()))
            .build();
        let shell = Rc::new(Shell { frame, window, context, tabs: Default::default() });
        let running = Running { servo, shell };
        running.new_tab(self.url.to_string());
        self.running = Some(running);
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(r) = &self.running else { return };
        r.sleep(false);
        let next = r.shell.tabs.borrow().next_deadline();
        el.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        if let Some(r) = &self.running { r.servo.spin_event_loop(); }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(r) = &self.running else { return };
        r.servo.spin_event_loop();
        let point = || DevicePoint::new(self.cursor.0, self.cursor.1).into();
        let frame = &r.shell.frame;
        let scale = frame.scale_factor();
        if id == frame.id() {
            match event {
                WindowEvent::CloseRequested => return el.exit(),
                WindowEvent::Resized(_) => {
                    let size = content_size(frame);
                    let _ = r.shell.window.request_inner_size(size);
                    if let Some(v) = r.view() { v.resize(size); }
                    return frame.request_redraw();
                }
                WindowEvent::RedrawRequested => {
                    let RawWindowHandle::Win32(h) = frame.window_handle().expect("handle").as_raw() else { return };
                    let tabs = r.shell.tabs.borrow();
                    let tab = &tabs.list[tabs.active];
                    let address = self.input.clone().unwrap_or_else(|| if tab.loading {
                        format!("Yükleniyor... {}", tab.url)
                    } else { tab.url.clone() });
                    let labels: Vec<_> = tabs.list.iter().map(|t| {
                        let title = if t.title.is_empty() { t.url.clone() } else { t.title.clone() };
                        (title, t.view.is_none())
                    }).collect();
                    toolbar::paint(h.hwnd.get() as _, frame.inner_size().width as i32, scale,
                        &labels, tabs.active, &address, self.input.is_some(), &ram());
                    return;
                }
                WindowEvent::CursorMoved { position, .. } => return self.frame_pos = (position.x, position.y),
                WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => {
                    self.input = None;
                    let count = r.shell.tabs.borrow().list.len();
                    let active = r.shell.tabs.borrow().active;
                    let hit = toolbar::hit(self.frame_pos.0, self.frame_pos.1, frame.inner_size().width as f64, scale, count);
                    match (button, hit) {
                        (winit::event::MouseButton::Middle, toolbar::Hit::Tab(i)) => { if !r.close(i) { el.exit(); } }
                        (winit::event::MouseButton::Left, hit) => match hit {
                            toolbar::Hit::Tab(i) => r.activate(i),
                            toolbar::Hit::Back => { if let Some(v) = r.view() { v.go_back(1); } }
                            toolbar::Hit::Forward => { if let Some(v) = r.view() { v.go_forward(1); } }
                            toolbar::Hit::Reload => { if let Some(v) = r.view() { v.reload(); } }
                            toolbar::Hit::Address => self.input = Some(String::new()),
                            toolbar::Hit::New => { r.new_tab("about:blank".into()); self.input = Some(String::new()); }
                            toolbar::Hit::Close => { if !r.close(active) { el.exit(); } }
                            toolbar::Hit::Sleep => r.sleep(true),
                            toolbar::Hit::None => {}
                        },
                        _ => {}
                    }
                    return frame.request_redraw();
                }
                WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => return,
                _ => {}
            }
        } else if matches!(event, WindowEvent::MouseInput { .. }) {
            frame.focus_window();
            if self.input.take().is_some() { frame.request_redraw(); }
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event {
            if event.state.is_pressed() && self.mods.control_key() {
                if let Key::Character(c) = &event.logical_key {
                    let active = r.shell.tabs.borrow().active;
                    match c.to_lowercase().as_str() {
                        "t" if self.mods.shift_key() => {
                            let url = r.shell.tabs.borrow_mut().closed.pop();
                            if let Some(url) = url { r.new_tab(url); }
                            return;
                        }
                        "t" => {
                            r.new_tab("about:blank".into());
                            self.input = Some(String::new());
                            return;
                        }
                        "w" => { if !r.close(active) { el.exit(); } return; }
                        _ => {}
                    }
                }
            }
        }
        // A wake-up above may have left no live view only after the last tab closed.
        let Some(view) = r.view() else { return };
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                view.paint();
                r.shell.context.present();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                let p = DevicePoint::new(self.cursor.0, self.cursor.1).into();
                view.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(p)));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    winit::event::MouseButton::Left => MouseButton::Primary,
                    winit::event::MouseButton::Right => MouseButton::Secondary,
                    winit::event::MouseButton::Middle => MouseButton::Auxiliary,
                    _ => return,
                };
                let action = match state {
                    ElementState::Pressed => MouseButtonAction::Down,
                    ElementState::Released => MouseButtonAction::Up,
                };
                view.notify_input_event(InputEvent::MouseButton(
                    MouseButtonEvent::new(action, button, point())));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) =>
                        (x as f64 * 76.0, y as f64 * 76.0, WheelMode::DeltaLine),
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, WheelMode::DeltaPixel),
                };
                view.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                    WheelDelta { x, y, z: 0.0, mode }, point(), Modifiers::default())));
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state.is_pressed();
                if pressed {
                    match &event.logical_key {
                        Key::Named(NamedKey::F5) => return view.reload(),
                        Key::Named(NamedKey::ArrowLeft) if self.mods.alt_key() => { view.go_back(1); return; }
                        Key::Named(NamedKey::ArrowRight) if self.mods.alt_key() => { view.go_forward(1); return; }
                        Key::Character(c) if self.mods.control_key() && c.eq_ignore_ascii_case("l") => {
                            self.input = Some(String::new());
                            return frame.request_redraw();
                        }
                        _ => {}
                    }
                }
                if let Some(input) = &mut self.input {
                    if !pressed { return; }
                    match &event.logical_key {
                        Key::Named(NamedKey::Enter) => {
                            if let Some(url) = to_url(input) { view.load(url); }
                            self.input = None;
                        }
                        Key::Named(NamedKey::Escape) => self.input = None,
                        Key::Named(NamedKey::Backspace) => { input.pop(); }
                        _ if !self.mods.control_key() => {
                            if let Some(t) = &event.text {
                                input.extend(t.chars().filter(|c| !c.is_control()));
                            }
                        }
                        _ => {}
                    }
                    return frame.request_redraw();
                }
                let key = match &event.logical_key {
                    Key::Character(c) => PageKey::Character(c.to_string()),
                    Key::Named(NamedKey::Space) => PageKey::Character(" ".into()),
                    Key::Named(n) => match format!("{n:?}").parse() {
                        Ok(named) => PageKey::Named(named),
                        Err(_) => return,
                    },
                    _ => return,
                };
                let mut modifiers = Modifiers::empty();
                modifiers.set(Modifiers::SHIFT, self.mods.shift_key());
                modifiers.set(Modifiers::CONTROL, self.mods.control_key());
                modifiers.set(Modifiers::ALT, self.mods.alt_key());
                let state = if pressed { KeyState::Down } else { KeyState::Up };
                view.notify_input_event(InputEvent::Keyboard(KeyboardEvent::new(
                    keyboard_types::KeyboardEvent { state, key, modifiers, ..Default::default() })));
            }
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| "crypto provider already installed")?;
    let url = match std::env::args().nth(1) {
        Some(a) if a.contains("://") => Url::parse(&a)?,
        Some(a) => Url::parse(&format!("https://{a}"))?,
        None => Url::parse("about:blank")?,
    };
    let event_loop = EventLoop::<()>::with_user_event().build()?;
    let waker = Waker(event_loop.create_proxy());
    let mut app = App { waker, url, running: None, cursor: (0.0, 0.0), mods: Default::default(), input: None, frame_pos: (0.0, 0.0) };
    Ok(event_loop.run_app(&mut app)?)
}
