//! Contrato entre la interfaz de Nexus y el motor de renderizado.
//!
//! La UI solo conoce estos tipos. Ningún tipo de Servo cruza esta frontera,
//! así el motor se puede actualizar (o portar a Android) sin tocar la UI.
//!
//! Servo es el único motor de producción (crate `nexus-engine-servo`).
//! Los motores no son `Send`: Servo vive en el hilo principal.

use nexus_core::Result;

/// Origen de los recursos internos (la interfaz del navegador).
/// Las peticiones a este host nunca salen a la red: las responde el motor.
pub const INTERNAL_HOST: &str = "nexus.internal";
pub const INTERNAL_ORIGIN: &str = "https://nexus.internal";
/// Ruta a la que una vista privilegiada manda mensajes: `/ipc?m=<texto>`.
pub const IPC_PATH: &str = "/ipc";

/// Identificador de una vista web dentro del motor (una por pestaña).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(pub u64);

/// Tamaño en píxeles físicos del dispositivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

/// Rectángulo en píxeles físicos, con origen arriba a la izquierda de la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x as f32
            && y >= self.y as f32
            && x < (self.x + self.width as i32) as f32
            && y < (self.y + self.height as i32) as f32
    }

    pub fn size(&self) -> PixelSize {
        PixelSize {
            width: self.width.max(1),
            height: self.height.max(1),
        }
    }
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
    /// Mensaje de una vista privilegiada (la interfaz del navegador).
    Message {
        view: ViewId,
        message: String,
    },
    /// La página pide otra forma de cursor (mano sobre enlaces, barra en texto...).
    CursorChanged {
        view: ViewId,
        cursor: Cursor,
    },
    /// La página abre un control que dibuja el navegador: `alert`, `confirm`,
    /// `prompt` o la lista de un `<select>`. Hay que responder con
    /// [`WebEngine::respond_control`]; mientras tanto el script de la página espera.
    ControlShown {
        view: ViewId,
        id: ControlId,
        control: Control,
    },
    /// El motor cerró el control solo (la página navegó, se quitó el `<select>`...).
    ControlHidden {
        view: ViewId,
        id: ControlId,
    },
    /// La página pide una vista nueva (`target="_blank"`, `window.open`). Hay que
    /// aceptarla con [`WebEngine::open_requested_view`] o rechazarla con
    /// [`WebEngine::deny_requested_view`]; mientras tanto el script espera.
    NewViewRequested {
        opener: ViewId,
        request: NewViewRequest,
    },
    /// Resultado de [`WebEngine::query_text`]: el texto que devolvió el script,
    /// o `None` si no devolvió una cadena o falló.
    TextResult {
        view: ViewId,
        query: u64,
        text: Option<String>,
    },
}

/// Identifica una petición de vista nueva hecha por una página.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NewViewRequest(pub u64);

/// Identifica un control abierto por una página.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ControlId(pub u64);

/// Una opción de un `<select>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    /// Índice que se devuelve en [`ControlResponse::Select`].
    pub id: usize,
    pub label: String,
    pub disabled: bool,
    /// Etiqueta del `<optgroup>`, si la opción está en uno.
    pub group: Option<String>,
}

/// Acciones del menú contextual. Las ejecuta el motor, salvo abrir en pestaña
/// nueva, que el navegador resuelve con sus propias pestañas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuAction {
    GoBack,
    GoForward,
    Reload,
    CopyLink,
    OpenLinkInNewTab,
    CopyImageLink,
    OpenImageInNewTab,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// Una entrada del menú contextual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Action { action: MenuAction, enabled: bool },
    Separator,
}

/// Color RGB de 8 bits por canal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Controles que la página pide y el navegador dibuja.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Alert {
        message: String,
    },
    Confirm {
        message: String,
    },
    Prompt {
        message: String,
        default: String,
    },
    Select {
        /// Dónde está el `<select>`, en píxeles físicos relativos a la vista.
        rect: Rect,
        options: Vec<SelectOption>,
        /// Ids de las opciones elegidas ahora.
        selected: Vec<usize>,
        multiple: bool,
    },
    /// Menú de clic derecho sobre la página.
    ContextMenu {
        /// Elemento donde se abrió, en píxeles físicos relativos a la vista.
        rect: Rect,
        items: Vec<MenuItem>,
        link_url: Option<String>,
        image_url: Option<String>,
    },
    /// Selector de `<input type=color>`.
    ColorPicker {
        rect: Rect,
        current: Option<Rgb>,
    },
    /// Texto de ayuda (`title`) del elemento bajo el ratón. No se responde: el
    /// motor avisa con `ControlHidden` cuando hay que quitarlo.
    Tooltip {
        text: String,
    },
    /// Selector de `<input type=file>`. Lo abre la ventana con el diálogo del sistema.
    FilePicker {
        multiple: bool,
        directory: bool,
        /// Extensiones aceptadas, sin el punto ("png"). Vacío: cualquiera.
        extensions: Vec<String>,
    },
}

/// Respuesta del usuario a un [`Control`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlResponse {
    /// Aceptar (`alert`, `confirm`; en `prompt` devuelve el valor por defecto).
    Ok,
    /// Cancelar o cerrar sin elegir.
    Cancel,
    /// Aceptar un `prompt` con este texto.
    Text(String),
    /// Opciones elegidas de un `<select>` (sus `id`).
    Select(Vec<usize>),
    /// Entrada elegida del menú contextual.
    Menu(MenuAction),
    /// Color elegido.
    Color(Rgb),
    /// Archivos elegidos (vacío equivale a cancelar).
    Files(Vec<std::path::PathBuf>),
}

/// Formas de cursor (las mismas que CSS `cursor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Cursor {
    /// Ocultar el cursor.
    None,
    #[default]
    Default,
    Pointer,
    ContextMenu,
    Help,
    Progress,
    Wait,
    Cell,
    Crosshair,
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    Grab,
    Grabbing,
    EResize,
    NResize,
    NeResize,
    NwResize,
    SResize,
    SeResize,
    SwResize,
    WResize,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    ColResize,
    RowResize,
    AllScroll,
    ZoomIn,
    ZoomOut,
}

/// Acciones del portapapeles sobre el texto seleccionado o el campo con foco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardAction {
    Copy,
    Cut,
    Paste,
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
    /// Copiar, cortar o pegar (Servo no lo hace solo con las teclas Ctrl+C/X/V).
    Clipboard(ClipboardAction),
}

impl InputEvent {
    /// Posición del puntero, si el evento la tiene.
    pub fn position(&self) -> Option<(f32, f32)> {
        match *self {
            InputEvent::MouseMove { x, y }
            | InputEvent::MouseButton { x, y, .. }
            | InputEvent::Wheel { x, y, .. } => Some((x, y)),
            InputEvent::Key { .. } | InputEvent::Clipboard(_) => None,
        }
    }

    /// El mismo evento con la posición desplazada (de ventana a vista).
    pub fn translated(mut self, dx: f32, dy: f32) -> Self {
        match &mut self {
            InputEvent::MouseMove { x, y }
            | InputEvent::MouseButton { x, y, .. }
            | InputEvent::Wheel { x, y, .. } => {
                *x -= dx;
                *y -= dy;
            }
            InputEvent::Key { .. } | InputEvent::Clipboard(_) => {}
        }
        self
    }
}

pub trait WebEngine {
    /// Crea una vista normal (una pestaña) y empieza a cargar `url`.
    fn create_view(&mut self, url: &str, rect: Rect) -> Result<ViewId>;
    /// Crea una vista privilegiada: puede cargar recursos de [`INTERNAL_ORIGIN`]
    /// y mandar mensajes con `fetch("/ipc?m=...")`. Solo para la interfaz.
    fn create_privileged_view(&mut self, url: &str, rect: Rect) -> Result<ViewId>;
    fn close_view(&mut self, view: ViewId);
    /// Registra un recurso que se servirá en `INTERNAL_ORIGIN + path`.
    fn register_internal_resource(&mut self, path: &str, mime: &str, body: Vec<u8>);

    fn navigate(&mut self, view: ViewId, url: &str) -> Result<()>;
    fn go_back(&mut self, view: ViewId);
    fn go_forward(&mut self, view: ViewId);
    fn reload(&mut self, view: ViewId);
    fn can_go_back(&self, view: ViewId) -> bool;
    fn can_go_forward(&self, view: ViewId) -> bool;
    /// Título actual de la página de la vista.
    fn page_title(&self, view: ViewId) -> Option<String>;
    /// Ejecuta JavaScript en la vista (sin esperar el resultado).
    fn evaluate_script(&mut self, view: ViewId, script: &str);
    /// Ejecuta `script` en la vista y entrega su valor (si es una cadena) con
    /// [`EngineEvent::TextResult`] y el mismo `query`.
    fn query_text(&mut self, view: ViewId, script: &str, query: u64);

    /// Tamaño de la superficie completa (la ventana).
    fn resize_surface(&mut self, size: PixelSize);
    /// Dónde se dibuja la vista dentro de la superficie.
    fn set_view_rect(&mut self, view: ViewId, rect: Rect);
    fn view_rect(&self, view: ViewId) -> Option<Rect>;
    /// Las vistas ocultas no se dibujan (pestañas en segundo plano).
    fn set_visible(&mut self, view: ViewId, visible: bool);
    /// Foco del sistema: la vista que recibe el teclado.
    fn set_focus(&mut self, view: ViewId, focused: bool);
    /// Factor de escala HiDPI (1.0 = 96 ppp) para todas las vistas.
    fn set_scale_factor(&mut self, scale: f32);

    /// Entrada con coordenadas relativas a la vista.
    fn handle_input(&mut self, view: ViewId, event: InputEvent);
    /// Responde un control abierto con [`EngineEvent::ControlShown`]. Ignora ids
    /// que ya no existen.
    fn respond_control(&mut self, id: ControlId, response: ControlResponse);
    /// Crea la vista pedida con [`EngineEvent::NewViewRequested`]. La URL llega
    /// después con `UrlChanged`. Error si la petición ya no existe.
    fn open_requested_view(&mut self, request: NewViewRequest, rect: Rect) -> Result<ViewId>;
    /// Rechaza la petición: para la página, `window.open` devuelve `null`.
    fn deny_requested_view(&mut self, request: NewViewRequest);
    /// Compone las vistas visibles y muestra el cuadro.
    fn present(&mut self);
    /// Deja que el motor procese red, scripts y entrada pendientes.
    /// Hay que llamarlo cada vez que el [`Waker`] despierta el bucle de eventos.
    fn spin(&mut self);
    fn drain_events(&mut self) -> Vec<EngineEvent>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_y_traslado_de_entrada() {
        let r = Rect {
            x: 0,
            y: 84,
            width: 800,
            height: 500,
        };
        assert!(r.contains(10.0, 84.0));
        assert!(!r.contains(10.0, 83.9));
        assert!(!r.contains(800.0, 100.0));
        let e = InputEvent::MouseMove { x: 10.0, y: 100.0 }.translated(0.0, 84.0);
        assert_eq!(e, InputEvent::MouseMove { x: 10.0, y: 16.0 });
        assert_eq!(e.position(), Some((10.0, 16.0)));
    }
}
