#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Stage 1: one Servo WebView in a native window.
use std::{error::Error, rc::Rc};

use embedder_traits::EventLoopWaker;
use euclid::Scale;
use servo::*;
use url::Url;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Window, WindowId};

#[derive(Clone)]
struct Waker(EventLoopProxy<()>);
impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> { Box::new(self.clone()) }
    fn wake(&self) { let _ = self.0.send_event(()); }
}

struct Shell {
    window: Window,
    context: Rc<WindowRenderingContext>,
}
impl WebViewDelegate for Shell {
    fn notify_new_frame_ready(&self, _: WebView) { self.window.request_redraw(); }
    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        self.window.set_title(title.as_deref().unwrap_or("Lite Browser"));
    }
}

struct Running { webview: WebView, servo: Servo, shell: Rc<Shell> }

struct App {
    waker: Waker,
    url: Url,
    running: Option<Running>,
    cursor: (f32, f32),
    mods: ModifiersState,
}

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() { return; }
        let attrs = Window::default_attributes()
            .with_title("Lite Browser")
            .with_theme(Some(winit::window::Theme::Dark));
        let window = el.create_window(attrs).expect("window");
        let context = Rc::new(WindowRenderingContext::new(
            el.display_handle().expect("display handle"),
            window.window_handle().expect("window handle"),
            window.inner_size(),
        ).expect("rendering context"));
        let _ = context.make_current();
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(self.waker.clone()))
            .build();
        let shell = Rc::new(Shell { window, context });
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

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(r) = &self.running else { return };
        r.servo.spin_event_loop();
        let point = || DevicePoint::new(self.cursor.0, self.cursor.1).into();
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                r.webview.paint();
                r.shell.context.present();
            }
            WindowEvent::Resized(size) => r.webview.resize(size),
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
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.logical_key {
                    Key::Named(NamedKey::F5) => r.webview.reload(),
                    Key::Named(NamedKey::ArrowLeft) if self.mods.alt_key() => { r.webview.go_back(1); }
                    Key::Named(NamedKey::ArrowRight) if self.mods.alt_key() => { r.webview.go_forward(1); }
                    _ => {}
                }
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
    let mut app = App { waker, url, running: None, cursor: (0.0, 0.0), mods: Default::default() };
    Ok(event_loop.run_app(&mut app)?)
}
