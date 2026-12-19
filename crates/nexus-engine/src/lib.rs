//! Contrato entre la interfaz de Nexus y el motor de renderizado.
//!
//! La UI solo conoce estos tipos. Ningún tipo de Servo cruza esta frontera,
//! así el motor se puede actualizar (o portar a Android) sin tocar la UI.
//!
//! Servo es el único motor de producción (crate `nexus-engine-servo`).
//! Los motores no son `Send`: Servo vive en el hilo principal.

use nexus_core::Result;

/// Identificador de una vista web dentro del motor (una por pestaña).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(pub u64);

/// Tamaño en píxeles físicos del dispositivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

/// Lo que el motor le avisa a la UI. Se recogen con [`WebEngine::drain_events`].
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    UrlChanged {
        view: ViewId,
        url: String,
    },
    TitleChanged {
        view: ViewId,
        title: Option<String>,
    },
    LoadStarted {
        view: ViewId,
    },
    LoadFinished {
        view: ViewId,
    },
    /// Hay un cuadro nuevo listo: la UI debe pedir redibujar y llamar a
    /// [`WebEngine::present`].
    FrameReady {
        view: ViewId,
    },
}

/// Despierta el bucle de eventos del embebedor desde cualquier hilo.
/// Cuando se llama, el embebedor debe ejecutar [`WebEngine::spin`] en el hilo principal.
pub trait Waker: Send + Sync {
    fn wake(&self);
    fn clone_box(&self) -> Box<dyn Waker>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
    Other(u16),
}

/// Entrada del usuario. Coordenadas en píxeles físicos, relativas a la vista.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    MouseMove {
        x: f32,
        y: f32,
    },
    MouseButton {
        button: MouseButton,
        pressed: bool,
        x: f32,
        y: f32,
    },
    /// `dy` positivo desplaza la vista hacia arriba (igual que winit y Servo).
    /// Con `lines = true` los deltas son líneas; si no, píxeles.
    Wheel {
        dx: f64,
        dy: f64,
        lines: bool,
        x: f32,
        y: f32,
        modifiers: Modifiers,
    },
    /// `key` y `code` usan los nombres del estándar DOM
    /// (`"a"`, `"Enter"`, `"ArrowLeft"`; `"KeyA"`, `"Digit1"`).
    Key {
        key: String,
        code: String,
        pressed: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
}

pub trait WebEngine {
    /// Crea una vista nueva y empieza a cargar `url`.
    fn create_view(&mut self, url: &str) -> Result<ViewId>;
    fn close_view(&mut self, view: ViewId);
    fn navigate(&mut self, view: ViewId, url: &str) -> Result<()>;
    fn go_back(&mut self, view: ViewId);
    fn go_forward(&mut self, view: ViewId);
    fn reload(&mut self, view: ViewId);
    fn resize(&mut self, view: ViewId, size: PixelSize);
    /// Factor de escala HiDPI (1.0 = 96 ppp).
    fn set_scale_factor(&mut self, view: ViewId, scale: f32);
    fn handle_input(&mut self, view: ViewId, event: InputEvent);
    /// Muestra en pantalla el último cuadro pintado.
    fn present(&mut self);
    /// Deja que el motor procese red, scripts y entrada pendientes.
    /// Hay que llamarlo cada vez que el [`Waker`] despierta el bucle de eventos.
    fn spin(&mut self);
    fn drain_events(&mut self) -> Vec<EngineEvent>;
}
