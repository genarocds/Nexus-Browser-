use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::str::FromStr;

use euclid::Scale;
use nexus_core::{NexusError, Result};
use nexus_engine::{
    EngineEvent, InputEvent, Modifiers, MouseButton, PixelSize, ViewId, Waker, WebEngine,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use servo::{
    DevicePoint, EventLoopWaker, KeyboardEvent, LoadStatus, MouseButtonAction, MouseButtonEvent,
    MouseMoveEvent, RenderingContext, Servo, ServoBuilder, SoftwareRenderingContext, WebView,
    WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use url::Url;

/// Adapta el `Waker` neutral de Nexus al `EventLoopWaker` de Servo.
struct ServoWaker(Box<dyn Waker>);

impl EventLoopWaker for ServoWaker {
    fn wake(&self) {
        self.0.wake();
    }
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(ServoWaker(self.0.clone_box()))
    }
}

/// Recoge los avisos de Servo y los traduce a eventos de Nexus.
struct Delegate {
    view: ViewId,
    events: Rc<RefCell<Vec<EngineEvent>>>,
}

impl Delegate {
    fn push(&self, event: EngineEvent) {
        self.events.borrow_mut().push(event);
    }
}

impl WebViewDelegate for Delegate {
    fn notify_url_changed(&self, _: WebView, url: Url) {
        self.push(EngineEvent::UrlChanged {
            view: self.view,
            url: url.to_string(),
        });
    }
    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        self.push(EngineEvent::TitleChanged {
            view: self.view,
            title,
        });
    }
    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        let view = self.view;
        match status {
            LoadStatus::Started => self.push(EngineEvent::LoadStarted { view }),
            LoadStatus::Complete => self.push(EngineEvent::LoadFinished { view }),
            _ => {}
        }
    }
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();
        self.push(EngineEvent::FrameReady { view: self.view });
    }
}

/// Una instancia de Servo con sus vistas. Solo puede haber una por proceso
/// (Servo guarda sus opciones en un singleton) y vive en el hilo principal.
pub struct ServoEngine {
    servo: Servo,
    rendering_context: Rc<dyn RenderingContext>,
    views: HashMap<ViewId, WebView>,
    events: Rc<RefCell<Vec<EngineEvent>>>,
    scale: f32,
    next_id: u64,
}

impl ServoEngine {
    fn new(rendering_context: Rc<dyn RenderingContext>, waker: Box<dyn Waker>) -> Result<Self> {
        // Servo usa rustls para HTTPS y necesita un proveedor criptográfico.
        // Si ya hay uno instalado, `install_default` falla y no pasa nada.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        rendering_context
            .make_current()
            .map_err(|e| NexusError::Engine(format!("make_current: {e:?}")))?;
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(ServoWaker(waker)))
            .build();
        Ok(Self {
            servo,
            rendering_context,
            views: HashMap::new(),
            events: Rc::default(),
            scale: 1.0,
            next_id: 1,
        })
    }

    /// Motor que dibuja en una ventana del sistema (winit u otra) con OpenGL.
    pub fn new_for_window(
        display: &impl HasDisplayHandle,
        window: &impl HasWindowHandle,
        size: PixelSize,
        scale: f32,
        waker: Box<dyn Waker>,
    ) -> Result<Self> {
        let err = |e: &dyn std::fmt::Debug| NexusError::Engine(format!("ventana: {e:?}"));
        let ctx = WindowRenderingContext::new(
            display.display_handle().map_err(|e| err(&e))?,
            window.window_handle().map_err(|e| err(&e))?,
            dpi::PhysicalSize::new(size.width, size.height),
        )
        .map_err(|e| err(&e))?;
        let mut engine = Self::new(Rc::new(ctx), waker)?;
        engine.scale = scale;
        Ok(engine)
    }

    /// Motor sin ventana que dibuja en memoria (pruebas y capturas).
    pub fn new_headless(size: PixelSize, waker: Box<dyn Waker>) -> Result<Self> {
        let ctx = SoftwareRenderingContext::new(dpi::PhysicalSize::new(size.width, size.height))
            .map_err(|e| NexusError::Engine(format!("SoftwareRenderingContext: {e:?}")))?;
        Self::new(Rc::new(ctx), waker)
    }

    /// Acceso a la vista de Servo para pruebas de este crate.
    pub fn servo_view(&self, view: ViewId) -> Option<&WebView> {
        self.views.get(&view)
    }

    /// Guarda una captura PNG de la vista. `done` se llama cuando termina
    /// (hay que seguir llamando a `spin` mientras tanto).
    pub fn save_screenshot(
        &self,
        view: ViewId,
        path: PathBuf,
        done: impl FnOnce(Result<()>) + 'static,
    ) -> Result<()> {
        self.view(view)?.take_screenshot(None, move |shot| {
            let result = shot
                .map_err(|e| NexusError::Engine(format!("captura: {e:?}")))
                .and_then(|img| {
                    img.save(&path)
                        .map_err(|e| NexusError::Engine(format!("guardar captura: {e}")))
                });
            done(result);
        });
        Ok(())
    }

    fn view(&self, view: ViewId) -> Result<&WebView> {
        self.views
            .get(&view)
            .ok_or_else(|| NexusError::Engine(format!("vista inexistente: {view:?}")))
    }
}

fn parse(url: &str) -> Result<Url> {
    Url::parse(url).map_err(|_| NexusError::InvalidUrl(url.to_string()))
}

fn point(x: f32, y: f32) -> servo::WebViewPoint {
    DevicePoint::new(x, y).into()
}

fn modifiers(m: Modifiers) -> servo::Modifiers {
    let mut out = servo::Modifiers::empty();
    out.set(servo::Modifiers::SHIFT, m.shift);
    out.set(servo::Modifiers::CONTROL, m.ctrl);
    out.set(servo::Modifiers::ALT, m.alt);
    out.set(servo::Modifiers::META, m.meta);
    out
}

fn mouse_button(b: MouseButton) -> servo::MouseButton {
    match b {
        MouseButton::Left => servo::MouseButton::Primary,
        MouseButton::Middle => servo::MouseButton::Auxiliary,
        MouseButton::Right => servo::MouseButton::Secondary,
        MouseButton::Back => servo::MouseButton::Back,
        MouseButton::Forward => servo::MouseButton::Forward,
        MouseButton::Other(n) => servo::MouseButton::Other(n),
    }
}

/// Traduce la entrada neutral de Nexus al evento de Servo.
fn to_servo_input(event: InputEvent) -> servo::InputEvent {
    match event {
        InputEvent::MouseMove { x, y } => {
            servo::InputEvent::MouseMove(MouseMoveEvent::new(point(x, y)))
        }
        InputEvent::MouseButton {
            button,
            pressed,
            x,
            y,
        } => {
            let action = if pressed {
                MouseButtonAction::Down
            } else {
                MouseButtonAction::Up
            };
            servo::InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                mouse_button(button),
                point(x, y),
            ))
        }
        InputEvent::Wheel {
            dx,
            dy,
            lines,
            x,
            y,
            modifiers: m,
        } => {
            let mode = if lines {
                WheelMode::DeltaLine
            } else {
                WheelMode::DeltaPixel
            };
            let delta = WheelDelta {
                x: dx,
                y: dy,
                z: 0.0,
                mode,
            };
            servo::InputEvent::Wheel(WheelEvent::new(delta, point(x, y), modifiers(m)))
        }
        InputEvent::Key {
            key,
            code,
            pressed,
            repeat,
            modifiers: m,
        } => {
            let state = if pressed {
                servo::KeyState::Down
            } else {
                servo::KeyState::Up
            };
            servo::InputEvent::Keyboard(KeyboardEvent::new_without_event(
                state,
                servo::Key::from_str(&key)
                    .unwrap_or(servo::Key::Named(servo::NamedKey::Unidentified)),
                servo::Code::from_str(&code).unwrap_or(servo::Code::Unidentified),
                servo::Location::Standard,
                modifiers(m),
                repeat,
                false,
            ))
        }
    }
}

impl WebEngine for ServoEngine {
    fn create_view(&mut self, url: &str) -> Result<ViewId> {
        let url = parse(url)?;
        let id = ViewId(self.next_id);
        self.next_id += 1;
        let delegate = Rc::new(Delegate {
            view: id,
            events: self.events.clone(),
        });
        let webview = WebViewBuilder::new(&self.servo, self.rendering_context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(self.scale))
            .delegate(delegate)
            .build();
        self.views.insert(id, webview);
        Ok(id)
    }

    fn close_view(&mut self, view: ViewId) {
        // Servo cierra la vista cuando se suelta el último `WebView`.
        self.views.remove(&view);
    }

    fn navigate(&mut self, view: ViewId, url: &str) -> Result<()> {
        let url = parse(url)?;
        self.view(view)?.load(url);
        Ok(())
    }

    fn go_back(&mut self, view: ViewId) {
        if let Some(v) = self.views.get(&view).filter(|v| v.can_go_back()) {
            v.go_back(1);
        }
    }

    fn go_forward(&mut self, view: ViewId) {
        if let Some(v) = self.views.get(&view).filter(|v| v.can_go_forward()) {
            v.go_forward(1);
        }
    }

    fn reload(&mut self, view: ViewId) {
        if let Some(v) = self.views.get(&view) {
            v.reload();
        }
    }

    fn resize(&mut self, view: ViewId, size: PixelSize) {
        let size = dpi::PhysicalSize::new(size.width, size.height);
        self.rendering_context.resize(size);
        if let Some(v) = self.views.get(&view) {
            v.resize(size);
        }
    }

    fn set_scale_factor(&mut self, view: ViewId, scale: f32) {
        self.scale = scale;
        if let Some(v) = self.views.get(&view) {
            v.set_hidpi_scale_factor(Scale::new(scale));
        }
    }

    fn handle_input(&mut self, view: ViewId, event: InputEvent) {
        if let Some(v) = self.views.get(&view) {
            v.notify_input_event(to_servo_input(event));
        }
    }

    fn present(&mut self) {
        self.rendering_context.present();
    }

    fn spin(&mut self) {
        self.servo.spin_event_loop();
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
}
