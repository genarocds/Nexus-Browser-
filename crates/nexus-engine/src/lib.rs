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
    /// Hay un cuadro nuevo listo: la UI debe pedir redibujar.
    FrameReady {
        view: ViewId,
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
    /// Deja que el motor procese red, scripts y entrada pendientes.
    /// Hay que llamarlo cada vez que el motor despierta el bucle de eventos.
    fn spin(&mut self);
    fn drain_events(&mut self) -> Vec<EngineEvent>;
}
