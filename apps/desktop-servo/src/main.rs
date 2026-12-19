//! Nexus Browser — shell de escritorio con Servo.
//!
//! Una ventana winit, un `ServoEngine` y una vista. Reenvía tamaño, ratón,
//! rueda y teclado. Todavía no tiene barra de direcciones (fase siguiente).
//!
//! Uso:
//!   nexus-servo [URL] [--screenshot ARCHIVO.png]
//!
//! Atajos: Alt+← atrás, Alt+→ adelante, F5 / Ctrl+R recargar.
//! Con `--screenshot` guarda una captura al terminar de cargar y se cierra.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use nexus_engine::{
    EngineEvent, InputEvent, Modifiers, MouseButton, PixelSize, ViewId, Waker, WebEngine,
};
use nexus_engine_servo::ServoEngine;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

const DEFAULT_URL: &str = "https://servo.org";

/// Evento que manda el waker para que el hilo principal llame a `spin()`.
#[derive(Debug)]
struct Wake;

#[derive(Clone)]
struct WinitWaker(EventLoopProxy<Wake>);

impl Waker for WinitWaker {
    fn wake(&self) {
        let _ = self.0.send_event(Wake);
    }
    fn clone_box(&self) -> Box<dyn Waker> {
        Box::new(self.clone())
    }
}

struct Args {
    url: String,
    screenshot: Option<PathBuf>,
}

fn parse_args() -> Args {
    let mut url = DEFAULT_URL.to_string();
    let mut screenshot = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        if arg == "--screenshot" {
            screenshot = it.next().map(PathBuf::from);
        } else {
            url = arg;
        }
    }
    Args { url, screenshot }
}

struct Browser {
    window: Window,
    engine: ServoEngine,
    view: ViewId,
    cursor: (f32, f32),
    modifiers: Modifiers,
    screenshot: Option<PathBuf>,
    /// Se llena cuando termina de guardarse la captura.
    screenshot_done: Rc<RefCell<Option<Result<(), String>>>>,
}

enum App {
    Starting { waker: WinitWaker, args: Args },
    Running(Box<Browser>),
    Failed,
}

fn pixel_size(size: PhysicalSize<u32>) -> PixelSize {
    PixelSize {
        width: size.width.max(1),
        height: size.height.max(1),
    }
}

fn to_modifiers(m: ModifiersState) -> Modifiers {
    Modifiers {
        shift: m.shift_key(),
        ctrl: m.control_key(),
        alt: m.alt_key(),
        meta: m.super_key(),
    }
}

/// Nombre DOM de la tecla lógica. Los nombres de winit coinciden con el DOM
/// salvo el espacio, que en el DOM es el carácter " ".
fn dom_key(key: &Key) -> String {
    match key {
        Key::Character(s) => s.to_string(),
        Key::Named(NamedKey::Space) => " ".into(),
        Key::Named(named) => format!("{named:?}"),
        Key::Dead(_) => "Dead".into(),
        _ => "Unidentified".into(),
    }
}

/// Nombre DOM de la tecla física (`KeyA`, `Enter`, ...).
fn dom_code(code: &PhysicalKey) -> String {
    match code {
        PhysicalKey::Code(KeyCode::SuperLeft) => "MetaLeft".into(),
        PhysicalKey::Code(KeyCode::SuperRight) => "MetaRight".into(),
        PhysicalKey::Code(c) => format!("{c:?}"),
        PhysicalKey::Unidentified(_) => "Unidentified".into(),
    }
}

fn to_button(b: winit::event::MouseButton) -> MouseButton {
    match b {
        winit::event::MouseButton::Left => MouseButton::Left,
        winit::event::MouseButton::Middle => MouseButton::Middle,
        winit::event::MouseButton::Right => MouseButton::Right,
        winit::event::MouseButton::Back => MouseButton::Back,
        winit::event::MouseButton::Forward => MouseButton::Forward,
        winit::event::MouseButton::Other(n) => MouseButton::Other(n),
    }
}

impl Browser {
    fn start(event_loop: &ActiveEventLoop, waker: WinitWaker, args: Args) -> Result<Self, String> {
        let attrs = Window::default_attributes()
            .with_title("Nexus Browser")
            .with_inner_size(LogicalSize::new(1200.0, 800.0));
        let window = event_loop.create_window(attrs).map_err(|e| e.to_string())?;
        let mut engine = ServoEngine::new_for_window(
            event_loop,
            &window,
            pixel_size(window.inner_size()),
            window.scale_factor() as f32,
            Box::new(waker),
        )
        .map_err(|e| e.to_string())?;
        let view = engine.create_view(&args.url).map_err(|e| e.to_string())?;
        Ok(Self {
            window,
            engine,
            view,
            cursor: (0.0, 0.0),
            modifiers: Modifiers::default(),
            screenshot: args.screenshot,
            screenshot_done: Rc::default(),
        })
    }

    /// Procesa lo que el motor tenga pendiente. Devuelve `false` para salir.
    fn pump(&mut self) -> bool {
        self.engine.spin();
        for event in self.engine.drain_events() {
            match event {
                EngineEvent::FrameReady { .. } => self.window.request_redraw(),
                EngineEvent::TitleChanged { title, .. } => {
                    let title = title.filter(|t| !t.trim().is_empty());
                    self.window.set_title(&match title {
                        Some(t) => format!("{t} — Nexus Browser"),
                        None => "Nexus Browser".into(),
                    });
                }
                EngineEvent::UrlChanged { url, .. } => eprintln!("[nexus] url: {url}"),
                EngineEvent::LoadFinished { view } => {
                    eprintln!("[nexus] carga terminada");
                    if let Some(path) = self.screenshot.take() {
                        let slot = self.screenshot_done.clone();
                        let shown = path.display().to_string();
                        let res = self.engine.save_screenshot(view, path, move |r| {
                            *slot.borrow_mut() = Some(r.map_err(|e| e.to_string()));
                        });
                        if let Err(e) = res {
                            eprintln!("[nexus] no se pudo pedir la captura: {e}");
                            return false;
                        }
                        eprintln!("[nexus] guardando captura en {shown}");
                    }
                }
                EngineEvent::LoadStarted { .. } => {}
            }
        }
        if let Some(result) = self.screenshot_done.borrow_mut().take() {
            match result {
                Ok(()) => eprintln!("[nexus] captura guardada"),
                Err(e) => eprintln!("[nexus] error en la captura: {e}"),
            }
            return false;
        }
        true
    }

    /// Atajos del navegador. Devuelve `true` si la tecla se consumió.
    fn shortcut(&mut self, key: &Key) -> bool {
        let m = self.modifiers;
        match key {
            Key::Named(NamedKey::ArrowLeft) if m.alt => self.engine.go_back(self.view),
            Key::Named(NamedKey::ArrowRight) if m.alt => self.engine.go_forward(self.view),
            Key::Named(NamedKey::F5) => self.engine.reload(self.view),
            Key::Character(c) if m.ctrl && c.as_str() == "r" => self.engine.reload(self.view),
            _ => return false,
        }
        true
    }

    fn window_event(&mut self, event: WindowEvent) -> bool {
        let view = self.view;
        match event {
            WindowEvent::CloseRequested => return false,
            WindowEvent::RedrawRequested => self.engine.present(),
            WindowEvent::Resized(size) => self.engine.resize(view, pixel_size(size)),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.engine.set_scale_factor(view, scale_factor as f32)
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = to_modifiers(m.state()),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                let (x, y) = self.cursor;
                self.engine
                    .handle_input(view, InputEvent::MouseMove { x, y });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (x, y) = self.cursor;
                self.engine.handle_input(
                    view,
                    InputEvent::MouseButton {
                        button: to_button(button),
                        pressed: state == ElementState::Pressed,
                        x,
                        y,
                    },
                );
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy, lines) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => (dx as f64, dy as f64, true),
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, false),
                };
                let (x, y) = self.cursor;
                let modifiers = self.modifiers;
                self.engine.handle_input(
                    view,
                    InputEvent::Wheel {
                        dx,
                        dy,
                        lines,
                        x,
                        y,
                        modifiers,
                    },
                );
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if pressed && self.shortcut(&event.logical_key) {
                    return true;
                }
                self.engine.handle_input(
                    view,
                    InputEvent::Key {
                        key: dom_key(&event.logical_key),
                        code: dom_code(&event.physical_key),
                        pressed,
                        repeat: event.repeat,
                        modifiers: self.modifiers,
                    },
                );
            }
            _ => {}
        }
        true
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let App::Starting { waker, args } = std::mem::replace(self, App::Failed) else {
            return;
        };
        match Browser::start(event_loop, waker, args) {
            Ok(browser) => *self = App::Running(Box::new(browser)),
            Err(e) => {
                eprintln!("[nexus] no se pudo iniciar Servo: {e}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: Wake) {
        if let App::Running(b) = self {
            if !b.pump() {
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let App::Running(b) = self {
            if !b.window_event(event) || !b.pump() {
                event_loop.exit();
            }
        }
    }
}

fn main() {
    let args = parse_args();
    let event_loop = EventLoop::<Wake>::with_user_event()
        .build()
        .expect("no se pudo crear el bucle de eventos");
    let waker = WinitWaker(event_loop.create_proxy());
    let mut app = App::Starting { waker, args };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("[nexus] error en el bucle de eventos: {e}");
        std::process::exit(1);
    }
    if matches!(app, App::Failed) {
        std::process::exit(1);
    }
}
