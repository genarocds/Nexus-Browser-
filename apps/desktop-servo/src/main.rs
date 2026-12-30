//! Nexus Browser — ventana de escritorio con Servo.
//!
//! Conecta winit con `BrowserCore<ServoEngine>`. La interfaz (pestañas y barra)
//! y las páginas las renderiza Servo; aquí solo se maneja la ventana.
//!
//! Uso:
//!   nexus-servo [URL...] [--screenshot ARCHIVO.png] [--no-history]
//!
//! Cada URL se abre en su propia pestaña (la última queda activa).
//!
//! Atajos: Ctrl+T pestaña nueva · Ctrl+W cerrar · Ctrl+Tab / Ctrl+Shift+Tab cambiar ·
//! Ctrl+L barra de direcciones · Alt+← / Alt+→ · F5 / Ctrl+R recargar.
//! Con `--screenshot` guarda la ventana completa al terminar de cargar y se cierra.

use std::path::PathBuf;

use nexus_desktop_servo::BrowserCore;
use nexus_engine::{
    Control, Cursor, InputEvent, Modifiers, MouseButton, PixelSize, Waker, WebEngine,
};
use nexus_engine_servo::ServoEngine;
use nexus_storage::History;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowId};

// Exporta los símbolos que piden la GPU dedicada en laptops Windows con dos GPU.
#[cfg(windows)]
surfman::declare_surfman!();

const DEFAULT_URL: &str = "https://servo.org";

/// Evento que manda el waker para que el hilo principal procese a Servo.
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
    urls: Vec<String>,
    screenshot: Option<PathBuf>,
    history: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        urls: Vec::new(),
        screenshot: None,
        history: true,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--screenshot" => args.screenshot = it.next().map(PathBuf::from),
            "--no-history" => args.history = false,
            _ => args.urls.push(arg),
        }
    }
    if args.urls.is_empty() {
        args.urls.push(DEFAULT_URL.to_string());
    }
    args
}

/// Abre el historial en la carpeta de datos del usuario
/// (`%APPDATA%\Nexus` en Windows, `~/.local/share/nexus` en Linux).
fn open_history() -> Option<History> {
    let dir = dirs::data_dir()?.join(if cfg!(windows) { "Nexus" } else { "nexus" });
    std::fs::create_dir_all(&dir).ok()?;
    match History::open(dir.join("history.db")) {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("[nexus] no se pudo abrir el historial: {e}");
            None
        }
    }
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

/// Qué mandar a la página para una tecla.
#[derive(Debug, PartialEq)]
enum KeyAction {
    /// Mandar la tecla con este nombre DOM.
    Send(String),
    /// Mandar este carácter como una pulsación completa (bajar + subir). Es el caso de
    /// los códigos Alt (Alt+164 = ñ), cuyo carácter llega al soltar Alt.
    SendCharacter(String),
    /// No mandar nada (tecla muerta: el acento se combina con la tecla siguiente).
    Skip,
}

/// Decide qué mandar según la tecla lógica y el texto que entrega el sistema.
/// Windows y X11 entregan en `text` el carácter ya compuesto: "á" después de ´ + a,
/// o "ñ" al soltar Alt después de Alt+164. Ese texto manda sobre la tecla física.
fn key_action(logical: &Key, text: Option<&str>, pressed: bool) -> KeyAction {
    let text = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    let is_alt = matches!(logical, Key::Named(NamedKey::Alt | NamedKey::AltGraph));
    match (logical, text, pressed) {
        (Key::Dead(_), None, _) => KeyAction::Skip,
        (_, Some(t), true) => KeyAction::Send(t.to_string()),
        // Solo con Alt: en Linux el texto también llega al soltar cualquier tecla,
        // y mandarlo otra vez duplicaría cada letra.
        (_, Some(t), false) if is_alt => KeyAction::SendCharacter(t.to_string()),
        (k, _, _) => KeyAction::Send(dom_key(k)),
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

/// Forma de cursor de Nexus → cursor de winit. `None` (ocultar) no tiene icono.
fn to_cursor_icon(c: Cursor) -> Option<CursorIcon> {
    Some(match c {
        Cursor::None => return None,
        Cursor::Default => CursorIcon::Default,
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::ContextMenu => CursorIcon::ContextMenu,
        Cursor::Help => CursorIcon::Help,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Cell => CursorIcon::Cell,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::Text => CursorIcon::Text,
        Cursor::VerticalText => CursorIcon::VerticalText,
        Cursor::Alias => CursorIcon::Alias,
        Cursor::Copy => CursorIcon::Copy,
        Cursor::Move => CursorIcon::Move,
        Cursor::NoDrop => CursorIcon::NoDrop,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::EResize => CursorIcon::EResize,
        Cursor::NResize => CursorIcon::NResize,
        Cursor::NeResize => CursorIcon::NeResize,
        Cursor::NwResize => CursorIcon::NwResize,
        Cursor::SResize => CursorIcon::SResize,
        Cursor::SeResize => CursorIcon::SeResize,
        Cursor::SwResize => CursorIcon::SwResize,
        Cursor::WResize => CursorIcon::WResize,
        Cursor::EwResize => CursorIcon::EwResize,
        Cursor::NsResize => CursorIcon::NsResize,
        Cursor::NeswResize => CursorIcon::NeswResize,
        Cursor::NwseResize => CursorIcon::NwseResize,
        Cursor::ColResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::AllScroll => CursorIcon::AllScroll,
        Cursor::ZoomIn => CursorIcon::ZoomIn,
        Cursor::ZoomOut => CursorIcon::ZoomOut,
    })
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

struct Browser {
    window: Window,
    core: BrowserCore<ServoEngine>,
    cursor: (f32, f32),
    modifiers: Modifiers,
    screenshot: Option<PathBuf>,
    /// Cuadros pintados desde que todo terminó de cargar (para la captura).
    settled_frames: u32,
}

enum App {
    Starting { waker: WinitWaker, args: Args },
    Running(Box<Browser>),
    Failed,
}

impl Browser {
    fn start(event_loop: &ActiveEventLoop, waker: WinitWaker, args: Args) -> Result<Self, String> {
        let attrs = Window::default_attributes()
            .with_title("Nexus Browser")
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(LogicalSize::new(420.0, 300.0));
        let window = event_loop.create_window(attrs).map_err(|e| e.to_string())?;
        let size = pixel_size(window.inner_size());
        let scale = window.scale_factor() as f32;
        let engine = ServoEngine::new_for_window(event_loop, &window, size, scale, Box::new(waker))
            .map_err(|e| e.to_string())?;
        let history = if args.history { open_history() } else { None };
        let mut core = BrowserCore::new(engine, history, size, scale, &args.urls[0])
            .map_err(|e| e.to_string())?;
        for url in &args.urls[1..] {
            core.open_tab(url).map_err(|e| e.to_string())?;
        }
        Ok(Self {
            window,
            core,
            cursor: (0.0, 0.0),
            modifiers: Modifiers::default(),
            screenshot: args.screenshot,
            settled_frames: 0,
        })
    }

    /// `<input type=file>`: abre el diálogo de archivos del sistema y responde.
    /// El diálogo es modal: mientras está abierto la ventana no se redibuja.
    fn ask_files(&mut self) {
        let Some((
            id,
            Control::FilePicker {
                multiple,
                directory,
                extensions,
            },
        )) = self.core.file_request().map(|(id, c)| (id, c.clone()))
        else {
            return;
        };
        let mut dialog = rfd::FileDialog::new().set_parent(&self.window);
        if !extensions.is_empty() {
            dialog = dialog.add_filter("Archivos aceptados", &extensions);
        }
        let paths = match (directory, multiple) {
            (true, _) => dialog.pick_folder().into_iter().collect(),
            (false, true) => dialog.pick_files().unwrap_or_default(),
            (false, false) => dialog.pick_file().into_iter().collect(),
        };
        self.core.answer_files(id, paths);
        self.window.request_redraw();
    }

    /// Procesa lo pendiente del motor. Devuelve `false` para salir.
    fn pump(&mut self) -> bool {
        let result = self.core.process();
        if result.is_ok() {
            self.ask_files();
        }
        match result {
            Ok(update) => {
                if let Some(title) = update.window_title {
                    self.window.set_title(&title);
                }
                if update.redraw {
                    self.window.request_redraw();
                }
                if let Some(cursor) = update.cursor {
                    if std::env::var_os("NEXUS_DEBUG_CURSOR").is_some() {
                        eprintln!("[nexus] cursor: {cursor:?}");
                    }
                    match to_cursor_icon(cursor) {
                        Some(icon) => {
                            self.window.set_cursor_visible(true);
                            self.window.set_cursor(icon);
                        }
                        None => self.window.set_cursor_visible(false),
                    }
                }
                true
            }
            Err(e) => {
                eprintln!("[nexus] error: {e}");
                true
            }
        }
    }

    /// Listo para la captura: todo cargado, o un diálogo de la página ya dibujado
    /// (un `alert` durante la carga la detiene hasta que se responda).
    fn all_loaded(&self) -> bool {
        let loaded =
            self.core.tabs().tabs().iter().all(|t| !t.loading) && self.core.controls().is_empty();
        self.core.chrome_synced() && (loaded || self.core.overlay_synced())
    }

    fn redraw(&mut self) -> bool {
        self.core.engine_mut().present();
        if self.screenshot.is_some() && self.all_loaded() {
            self.settled_frames += 1;
            // Unos cuadros de margen para que la interfaz reciba su estado.
            if self.settled_frames >= 3 {
                let path = self.screenshot.take().expect("ruta de captura");
                match self.core.engine_mut().capture_window(&path) {
                    Ok(()) => eprintln!("[nexus] captura guardada en {}", path.display()),
                    Err(e) => eprintln!("[nexus] error en la captura: {e}"),
                }
                return false;
            }
            self.window.request_redraw();
        } else if self.screenshot.is_some() {
            self.settled_frames = 0;
        }
        true
    }

    /// Atajos del navegador. Devuelve `true` si la tecla se consumió.
    fn shortcut(&mut self, key: &Key) -> bool {
        let m = self.modifiers;
        let result = match key {
            Key::Named(NamedKey::ArrowLeft) if m.alt => {
                self.core.go_back();
                Ok(())
            }
            Key::Named(NamedKey::ArrowRight) if m.alt => {
                self.core.go_forward();
                Ok(())
            }
            Key::Named(NamedKey::F5) => {
                self.core.reload();
                Ok(())
            }
            Key::Named(NamedKey::Tab) if m.ctrl => {
                self.core.cycle_tabs(m.shift);
                Ok(())
            }
            Key::Character(c) if m.ctrl => match c.to_lowercase().as_str() {
                "r" => {
                    self.core.reload();
                    Ok(())
                }
                "t" => self
                    .core
                    .open_tab("")
                    .map(|_| self.core.focus_address_bar()),
                "w" => self.core.close_active_tab(),
                "l" => {
                    self.core.focus_address_bar();
                    Ok(())
                }
                _ => return false,
            },
            _ => return false,
        };
        if let Err(e) = result {
            eprintln!("[nexus] {e}");
        }
        true
    }

    fn window_event(&mut self, event: WindowEvent) -> bool {
        match event {
            WindowEvent::CloseRequested => return false,
            WindowEvent::RedrawRequested => return self.redraw(),
            WindowEvent::Resized(size) => {
                self.core.resize(pixel_size(size));
                self.window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.core.set_scale_factor(scale_factor as f32);
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = to_modifiers(m.state()),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                let (x, y) = self.cursor;
                self.core.handle_input(InputEvent::MouseMove { x, y });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (x, y) = self.cursor;
                self.core.handle_input(InputEvent::MouseButton {
                    button: to_button(button),
                    pressed: state == ElementState::Pressed,
                    x,
                    y,
                });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy, lines) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => (dx as f64, dy as f64, true),
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, false),
                };
                let (x, y) = self.cursor;
                self.core.handle_input(InputEvent::Wheel {
                    dx,
                    dy,
                    lines,
                    x,
                    y,
                    modifiers: self.modifiers,
                });
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if pressed && self.shortcut(&event.logical_key) {
                    return true;
                }
                let code = dom_code(&event.physical_key);
                let key_event = |key: String, pressed: bool| InputEvent::Key {
                    key,
                    code: code.clone(),
                    pressed,
                    repeat: event.repeat,
                    modifiers: self.modifiers,
                };
                let action = key_action(&event.logical_key, event.text.as_deref(), pressed);
                if std::env::var_os("NEXUS_DEBUG_KEYS").is_some() {
                    eprintln!(
                        "[nexus] tecla {:?} texto {:?} física {:?} {} -> {action:?}",
                        event.logical_key,
                        event.text,
                        event.physical_key,
                        if pressed { "baja" } else { "sube" }
                    );
                }
                match action {
                    KeyAction::Skip => {}
                    KeyAction::Send(key) => self.core.handle_input(key_event(key, pressed)),
                    KeyAction::SendCharacter(ch) => {
                        // Sin Alt/Ctrl: es texto, no un atajo.
                        let plain = |pressed| InputEvent::Key {
                            key: ch.clone(),
                            code: "Unidentified".into(),
                            pressed,
                            repeat: false,
                            modifiers: Modifiers {
                                shift: self.modifiers.shift,
                                ..Modifiers::default()
                            },
                        };
                        self.core.handle_input(plain(true));
                        self.core.handle_input(plain(false));
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::SmolStr;

    #[test]
    fn acentos_ene_y_codigos_alt() {
        let a = Key::Character(SmolStr::new("a"));
        // Tecla normal.
        assert_eq!(key_action(&a, Some("a"), true), KeyAction::Send("a".into()));
        assert_eq!(key_action(&a, None, false), KeyAction::Send("a".into()));
        // Tecla muerta (´): esperar la siguiente.
        let dead = Key::Dead(Some('´'));
        assert_eq!(key_action(&dead, None, true), KeyAction::Skip);
        // ´ + a: el sistema entrega "á" en `text`.
        assert_eq!(key_action(&a, Some("á"), true), KeyAction::Send("á".into()));
        // Alt+164: la "ñ" llega al soltar Alt.
        let alt = Key::Named(NamedKey::Alt);
        assert_eq!(
            key_action(&alt, Some("ñ"), false),
            KeyAction::SendCharacter("ñ".into())
        );
        assert_eq!(key_action(&alt, None, false), KeyAction::Send("Alt".into()));
        // Al soltar una letra con texto (Linux) no se repite el carácter.
        assert_eq!(
            key_action(&a, Some("a"), false),
            KeyAction::Send("a".into())
        );
        // Teclas con texto de control (Enter, Backspace) usan su nombre.
        let enter = Key::Named(NamedKey::Enter);
        assert_eq!(
            key_action(&enter, Some("\r"), true),
            KeyAction::Send("Enter".into())
        );
        // Espacio.
        let space = Key::Named(NamedKey::Space);
        assert_eq!(
            key_action(&space, Some(" "), true),
            KeyAction::Send(" ".into())
        );
    }
}
