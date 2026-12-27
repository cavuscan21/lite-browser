#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Stage 2: native toolbar on the parent window, Servo in a child window below it.
mod toolbar;

use std::{cell::RefCell, error::Error, rc::Rc};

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
    address: RefCell<String>,
    context: Rc<WindowRenderingContext>,
}
impl WebViewDelegate for Shell {
    fn notify_new_frame_ready(&self, _: WebView) { self.window.request_redraw(); }
    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        self.frame.set_title(title.as_deref().unwrap_or("Lite Browser"));
    }
    fn notify_url_changed(&self, _: WebView, url: Url) {
        *self.address.borrow_mut() = url.to_string();
        self.frame.request_redraw();
    }
}

struct Running { webview: WebView, servo: Servo, shell: Rc<Shell> }

struct App {
    waker: Waker,
    url: Url,
    running: Option<Running>,
    cursor: (f32, f32),
    mods: ModifiersState,
    /// Text being typed in the address bar; `None` when the page has the keyboard.
    input: Option<String>,
    frame_x: f64,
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
        let address = RefCell::new(self.url.to_string());
        let shell = Rc::new(Shell { frame, window, address, context });
        let webview = WebViewBuilder::new(&servo, shell.context.clone())
            .url(self.url.clone())
            .hidpi_scale_factor(Scale::new(shell.window.scale_factor() as f32))
            .delegate(shell.clone())
            .build();
        self.running = Some(Running { webview, servo, shell });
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
                    r.webview.resize(size);
                    return frame.request_redraw();
                }
                WindowEvent::RedrawRequested => {
                    let RawWindowHandle::Win32(h) = frame.window_handle().expect("handle").as_raw() else { return };
                    let address = self.input.clone().unwrap_or_else(|| r.shell.address.borrow().clone());
                    toolbar::paint(h.hwnd.get() as _, frame.inner_size().width as i32, scale, &address, self.input.is_some());
                    return;
                }
                WindowEvent::CursorMoved { position, .. } => return self.frame_x = position.x,
                WindowEvent::MouseInput { state: ElementState::Pressed, button: winit::event::MouseButton::Left, .. } => {
                    self.input = None;
                    match toolbar::hit(self.frame_x, scale) {
                        toolbar::Hit::Back => { r.webview.go_back(1); }
                        toolbar::Hit::Forward => { r.webview.go_forward(1); }
                        toolbar::Hit::Reload => r.webview.reload(),
                        // Start empty: typing replaces the address.
                        toolbar::Hit::Address => self.input = Some(String::new()),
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
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                r.webview.paint();
                r.shell.context.present();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                let p = DevicePoint::new(self.cursor.0, self.cursor.1).into();
                r.webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(p)));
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
                r.webview.notify_input_event(InputEvent::MouseButton(
                    MouseButtonEvent::new(action, button, point())));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) =>
                        (x as f64 * 76.0, y as f64 * 76.0, WheelMode::DeltaLine),
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, WheelMode::DeltaPixel),
                };
                r.webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                    WheelDelta { x, y, z: 0.0, mode }, point(), Modifiers::default())));
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state.is_pressed();
                if pressed {
                    match &event.logical_key {
                        Key::Named(NamedKey::F5) => return r.webview.reload(),
                        Key::Named(NamedKey::ArrowLeft) if self.mods.alt_key() => { r.webview.go_back(1); return; }
                        Key::Named(NamedKey::ArrowRight) if self.mods.alt_key() => { r.webview.go_forward(1); return; }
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
                            if let Some(url) = to_url(input) { r.webview.load(url); }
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
                r.webview.notify_input_event(InputEvent::Keyboard(KeyboardEvent::new(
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
    let mut app = App { waker, url, running: None, cursor: (0.0, 0.0), mods: Default::default(), input: None, frame_x: 0.0 };
    Ok(event_loop.run_app(&mut app)?)
}
