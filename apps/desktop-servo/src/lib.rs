//! Núcleo del navegador: pestañas, interfaz, entrada e historial.
//!
//! Es genérico sobre `nexus_engine::WebEngine`, así que no depende de Servo ni
//! de la ventana. `main.rs` lo conecta a winit y a `ServoEngine`.
//!
//! La interfaz (barra de pestañas y de direcciones) es una página HTML que
//! Servo renderiza en una vista privilegiada aparte. Habla con este núcleo así:
//! - interfaz → núcleo: `fetch("/ipc?m=<json>")`, que llega como `EngineEvent::Message`;
//! - núcleo → interfaz: `nexus.update(<estado>)` con `evaluate_script`.
//!
//! Los diálogos de las páginas (`alert`, `confirm`, `prompt`) y las listas de
//! `<select>` se dibujan en otra vista privilegiada, `overlay.html`, que el núcleo
//! coloca solo sobre el rectángulo del control para que la página siga visible.

// `surfman` solo lo usa el binario (declare_surfman! en main.rs).
#[cfg(windows)]
use surfman as _;

use nexus_core::{normalize_input, Result, TabId};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use nexus_engine::{
    ClipboardAction, Control, ControlId, ControlResponse, Cursor, EngineEvent, InputEvent,
    MenuAction, MenuItem, Modifiers, PixelSize, Rect, Rgb, ViewId, WebEngine, INTERNAL_ORIGIN,
};
use nexus_storage::History;
use nexus_tabs::{Security, TabStrip};
use serde::{Deserialize, Serialize};

/// Página de la interfaz, servida en `INTERNAL_ORIGIN/chrome.html`.
pub const CHROME_HTML: &str = include_str!("../chrome/chrome.html");
pub const CHROME_PATH: &str = "/chrome.html";
/// Página de los diálogos y listas, servida en `INTERNAL_ORIGIN/overlay.html`.
pub const OVERLAY_HTML: &str = include_str!("../chrome/overlay.html");
pub const OVERLAY_PATH: &str = "/overlay.html";
/// Medidas de los controles en píxeles CSS (deben cuadrar con overlay.html).
pub const DIALOG_WIDTH_CSS: f32 = 440.0;
pub const DIALOG_HEIGHT_CSS: f32 = 180.0;
pub const PROMPT_HEIGHT_CSS: f32 = 220.0;
pub const SELECT_ROW_CSS: f32 = 30.0;
pub const SELECT_GROUP_CSS: f32 = 26.0;
pub const SELECT_FOOTER_CSS: f32 = 45.0;
pub const SELECT_MAX_CSS: f32 = 320.0;
pub const SELECT_MIN_WIDTH_CSS: f32 = 180.0;
pub const MENU_WIDTH_CSS: f32 = 250.0;
pub const MENU_ROW_CSS: f32 = 30.0;
pub const MENU_SEPARATOR_CSS: f32 = 9.0;
pub const COLOR_WIDTH_CSS: f32 = 264.0;
pub const COLOR_HEIGHT_CSS: f32 = 236.0;

/// Texto en español de cada acción del menú contextual (Servo los trae en inglés).
pub fn menu_label(action: MenuAction) -> &'static str {
    match action {
        MenuAction::GoBack => "Atrás",
        MenuAction::GoForward => "Adelante",
        MenuAction::Reload => "Recargar",
        MenuAction::CopyLink => "Copiar dirección del enlace",
        MenuAction::OpenLinkInNewTab => "Abrir enlace en pestaña nueva",
        MenuAction::CopyImageLink => "Copiar dirección de la imagen",
        MenuAction::OpenImageInNewTab => "Abrir imagen en pestaña nueva",
        MenuAction::Cut => "Cortar",
        MenuAction::Copy => "Copiar",
        MenuAction::Paste => "Pegar",
        MenuAction::SelectAll => "Seleccionar todo",
    }
}

/// Nombre de la acción en los mensajes con overlay.html.
fn menu_action_name(action: MenuAction) -> &'static str {
    match action {
        MenuAction::GoBack => "go_back",
        MenuAction::GoForward => "go_forward",
        MenuAction::Reload => "reload",
        MenuAction::CopyLink => "copy_link",
        MenuAction::OpenLinkInNewTab => "open_link_in_new_tab",
        MenuAction::CopyImageLink => "copy_image_link",
        MenuAction::OpenImageInNewTab => "open_image_in_new_tab",
        MenuAction::Cut => "cut",
        MenuAction::Copy => "copy",
        MenuAction::Paste => "paste",
        MenuAction::SelectAll => "select_all",
    }
}

const MENU_ACTIONS: [MenuAction; 11] = [
    MenuAction::GoBack,
    MenuAction::GoForward,
    MenuAction::Reload,
    MenuAction::CopyLink,
    MenuAction::OpenLinkInNewTab,
    MenuAction::CopyImageLink,
    MenuAction::OpenImageInNewTab,
    MenuAction::Cut,
    MenuAction::Copy,
    MenuAction::Paste,
    MenuAction::SelectAll,
];

fn parse_menu_action(name: &str) -> Option<MenuAction> {
    MENU_ACTIONS
        .into_iter()
        .find(|a| menu_action_name(*a) == name)
}

/// `#rrggbb` ↔ [`Rgb`].
pub fn color_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

pub fn parse_color_hex(s: &str) -> Option<Rgb> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some(Rgb {
        r: byte(0)?,
        g: byte(2)?,
        b: byte(4)?,
    })
}

/// Controles que se cierran con un clic fuera, sin cambiar nada.
fn is_popup(control: &Control) -> bool {
    matches!(
        control,
        Control::Select { .. } | Control::ContextMenu { .. } | Control::ColorPicker { .. }
    )
}

/// Controles donde la página debe conservar el foco del sistema: Servo cierra
/// la lista de un `<select>` y el selector de color si su elemento lo pierde
/// (`blur`), y las acciones del menú (copiar, pegar, seleccionar todo) actúan
/// sobre lo que la página tiene enfocado. Las teclas igual van a overlay.html.
fn keeps_page_focus(control: &Control) -> bool {
    matches!(
        control,
        Control::Select { .. } | Control::ContextMenu { .. } | Control::ColorPicker { .. }
    )
}

/// Altura de la interfaz en píxeles CSS: pestañas (38) + barra (46).
pub const CHROME_HEIGHT_CSS: f32 = 84.0;
/// Página de las pestañas nuevas.
pub const NEW_TAB_URL: &str = "about:blank";
/// Altura máxima del panel de sugerencias, en píxeles CSS.
pub const MAX_PANEL_CSS: f32 = 480.0;
/// Espera antes de guardar el título de una página en el historial.
/// Servo avisa la URL nueva y el título nuevo en cualquier orden (sobre todo al ir
/// atrás/adelante), y `page_title` puede estar desactualizado cuando llega la URL.
/// Por eso cada cambio de URL o de título deja la pestaña pendiente, y se guarda la
/// pareja (URL, título) que tenga la pestaña cuando pasa este tiempo sin cambios.
pub const TITLE_SETTLE: Duration = Duration::from_millis(300);
/// Cuántas sugerencias del historial se muestran.
pub const SUGGESTION_LIMIT: usize = 6;

/// Ctrl+C / Ctrl+X / Ctrl+V (o Cmd en Mac) → acción de portapapeles.
/// Servo no copia ni pega solo con las teclas: hay que mandarle la acción.
pub fn clipboard_shortcut(key: &str, m: Modifiers) -> Option<ClipboardAction> {
    if !(m.ctrl || m.meta) || m.alt || m.shift {
        return None;
    }
    match key.to_lowercase().as_str() {
        "c" => Some(ClipboardAction::Copy),
        "x" => Some(ClipboardAction::Cut),
        "v" => Some(ClipboardAction::Paste),
        _ => None,
    }
}

/// Rectángulos de la interfaz y del contenido para un tamaño de ventana.
pub fn layout(size: PixelSize, scale: f32) -> (Rect, Rect) {
    let chrome_h = ((CHROME_HEIGHT_CSS * scale).round() as u32).min(size.height);
    let chrome = Rect {
        x: 0,
        y: 0,
        width: size.width,
        height: chrome_h,
    };
    let content = Rect {
        x: 0,
        y: chrome_h as i32,
        width: size.width,
        height: size.height - chrome_h,
    };
    (chrome, content)
}

/// Mensajes que manda la interfaz.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChromeMessage {
    Navigate {
        input: String,
    },
    Back,
    Forward,
    Reload,
    NewTab,
    CloseTab {
        id: u64,
    },
    SwitchTab {
        id: u64,
    },
    FocusContent,
    /// La interfaz confirma que ya pintó el último estado recibido.
    StateApplied,
    /// Pide sugerencias del historial para lo escrito en la barra.
    Suggest {
        query: String,
    },
    /// Altura (CSS) que necesita el panel de sugerencias; 0 = cerrado.
    Panel {
        height: f32,
    },
}

/// Una sugerencia del historial para la barra de direcciones.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    /// Fragmento con las coincidencias entre los caracteres U+0002 y U+0003.
    pub snippet: String,
}

/// Quién recibe el teclado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardTarget {
    Chrome,
    Content,
    /// Un diálogo o lista abierta por la página.
    Overlay,
}

/// Mensajes de la vista de diálogos.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OverlayMessage {
    /// El usuario respondió el control `id`.
    Answer {
        id: u64,
        ok: bool,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        selected: Option<Vec<usize>>,
        /// Entrada elegida del menú contextual.
        #[serde(default)]
        action: Option<String>,
        /// Color elegido, `#rrggbb`.
        #[serde(default)]
        color: Option<String>,
    },
    /// La vista ya muestra el control `id`.
    Shown { id: u64 },
}

impl OverlayMessage {
    /// La respuesta para el motor. Una acción o un color que no se entienden
    /// cancelan, nunca se adivinan.
    fn response(
        ok: bool,
        text: Option<String>,
        selected: Option<Vec<usize>>,
        action: Option<String>,
        color: Option<String>,
    ) -> ControlResponse {
        if !ok {
            return ControlResponse::Cancel;
        }
        if let Some(a) = action {
            return parse_menu_action(&a).map_or(ControlResponse::Cancel, ControlResponse::Menu);
        }
        if let Some(c) = color {
            return parse_color_hex(&c).map_or(ControlResponse::Cancel, ControlResponse::Color);
        }
        match (text, selected) {
            (_, Some(ids)) => ControlResponse::Select(ids),
            (Some(t), None) => ControlResponse::Text(t),
            (None, None) => ControlResponse::Ok,
        }
    }
}

/// Un control abierto por una página, esperando respuesta.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenControl {
    pub view: ViewId,
    pub id: ControlId,
    pub control: Control,
}

/// Lo que recibe overlay.html para dibujar un control.
#[derive(Serialize)]
struct OverlayState<'a> {
    id: u64,
    kind: &'static str,
    message: &'a str,
    default: &'a str,
    /// De dónde viene el texto: `alert` lo escribe la página, no el navegador.
    origin: String,
    options: Vec<OverlayOption<'a>>,
    selected: &'a [usize],
    multiple: bool,
    items: Vec<OverlayMenuItem>,
    /// Color actual, `#rrggbb`.
    color: Option<String>,
}

#[derive(Serialize)]
struct OverlayMenuItem {
    /// `None` para un separador.
    action: Option<&'static str>,
    label: &'static str,
    enabled: bool,
}

#[derive(Serialize)]
struct OverlayOption<'a> {
    id: usize,
    label: &'a str,
    disabled: bool,
    group: Option<&'a str>,
}

/// Servidor de una URL para mostrar "<servidor> dice:" en los diálogos.
pub fn page_origin(url: &str) -> String {
    match url.split_once("://") {
        Some(("file", _)) => "Este archivo".into(),
        Some((_, rest)) => rest
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .rsplit('@')
            .next()
            .unwrap_or("")
            .to_string(),
        None => String::new(),
    }
}

fn overlay_json(c: &OpenControl, url: &str) -> String {
    let mut state = OverlayState {
        id: c.id.0,
        kind: "",
        message: "",
        default: "",
        origin: page_origin(url),
        options: Vec::new(),
        selected: &[],
        multiple: false,
        items: Vec::new(),
        color: None,
    };
    match &c.control {
        Control::Alert { message } => {
            state.kind = "alert";
            state.message = message;
        }
        Control::Confirm { message } => {
            state.kind = "confirm";
            state.message = message;
        }
        Control::Prompt { message, default } => {
            state.kind = "prompt";
            state.message = message;
            state.default = default;
        }
        Control::Select {
            options,
            selected,
            multiple,
            ..
        } => {
            state.kind = "select";
            state.options = options
                .iter()
                .map(|o| OverlayOption {
                    id: o.id,
                    label: &o.label,
                    disabled: o.disabled,
                    group: o.group.as_deref(),
                })
                .collect();
            state.selected = selected;
            state.multiple = *multiple;
        }
        Control::ContextMenu { items, .. } => {
            state.kind = "menu";
            state.items = items
                .iter()
                .map(|i| match *i {
                    MenuItem::Action { action, enabled } => OverlayMenuItem {
                        action: Some(menu_action_name(action)),
                        label: menu_label(action),
                        enabled,
                    },
                    MenuItem::Separator => OverlayMenuItem {
                        action: None,
                        label: "",
                        enabled: false,
                    },
                })
                .collect();
        }
        Control::ColorPicker { current, .. } => {
            state.kind = "color";
            state.color = Some(color_hex(current.unwrap_or(Rgb { r: 0, g: 0, b: 0 })));
        }
        // Lo abre la ventana con el diálogo del sistema; no llega aquí.
        Control::FilePicker { .. } => state.kind = "file",
    }
    serde_json::to_string(&state).expect("control serializable")
}

/// Dónde va la vista de diálogos (píxeles físicos de la ventana).
/// `content` es el rectángulo de la página; el de un `<select>` es relativo a ella.
pub fn control_rect(control: &Control, content: Rect, window: PixelSize, scale: f32) -> Rect {
    let px = |css: f32| (css * scale).round() as i32;
    let clamp = |v: i32, lo: i32, hi: i32| v.max(lo).min(hi.max(lo));
    let (w, h, x, y) = match control {
        Control::Select {
            rect,
            options,
            multiple,
            ..
        } => {
            let groups = {
                let mut last: Option<&str> = None;
                let mut n = 0;
                for o in options {
                    if o.group.is_some() && o.group.as_deref() != last {
                        n += 1;
                    }
                    last = o.group.as_deref();
                }
                n
            };
            let mut css =
                options.len() as f32 * SELECT_ROW_CSS + groups as f32 * SELECT_GROUP_CSS + 10.0;
            css = css.min(SELECT_MAX_CSS);
            if *multiple {
                css += SELECT_FOOTER_CSS;
            }
            let h = px(css);
            let w = (rect.width as i32).max(px(SELECT_MIN_WIDTH_CSS));
            let x = content.x + rect.x;
            let below = content.y + rect.y + rect.height as i32;
            let above = content.y + rect.y - h;
            // Debajo del <select>; arriba si no cabe y arriba hay sitio.
            let y = if below + h > window.height as i32 && above >= content.y {
                above
            } else {
                below
            };
            (w, h, x, y)
        }
        Control::Prompt { .. } => {
            let w = px(DIALOG_WIDTH_CSS);
            (
                w,
                px(PROMPT_HEIGHT_CSS),
                content.x + (content.width as i32 - w) / 2,
                content.y + px(24.0),
            )
        }
        Control::Alert { .. } | Control::Confirm { .. } => {
            let w = px(DIALOG_WIDTH_CSS);
            (
                w,
                px(DIALOG_HEIGHT_CSS),
                content.x + (content.width as i32 - w) / 2,
                content.y + px(24.0),
            )
        }
        Control::ContextMenu { rect, items, .. } => {
            // `rect` es el punto del clic derecho (relativo a la página).
            let rows = items
                .iter()
                .filter(|i| matches!(i, MenuItem::Action { .. }));
            let separators = items.len() - rows.count();
            let css = (items.len() - separators) as f32 * MENU_ROW_CSS
                + separators as f32 * MENU_SEPARATOR_CSS
                + 10.0;
            let (w, h) = (px(MENU_WIDTH_CSS), px(css));
            let (cx, cy) = (content.x + rect.x, content.y + rect.y);
            // A la derecha y abajo del puntero; si no cabe, hacia el otro lado.
            let x = if cx + w > window.width as i32 {
                cx - w
            } else {
                cx
            };
            let y = if cy + h > window.height as i32 && cy - h >= content.y {
                cy - h
            } else {
                cy
            };
            (w, h, x, y)
        }
        Control::ColorPicker { rect, .. } => {
            let (w, h) = (px(COLOR_WIDTH_CSS), px(COLOR_HEIGHT_CSS));
            let x = content.x + rect.x;
            let below = content.y + rect.y + rect.height as i32;
            let above = content.y + rect.y - h;
            let y = if below + h > window.height as i32 && above >= content.y {
                above
            } else {
                below
            };
            (w, h, x, y)
        }
        // El selector de archivos es el diálogo del sistema, no esta vista.
        Control::FilePicker { .. } => (1, 1, content.x, content.y),
    };
    let w = w.min(window.width as i32).max(1);
    let h = h.min(window.height as i32).max(1);
    Rect {
        x: clamp(x, 0, window.width as i32 - w),
        y: clamp(y, 0, window.height as i32 - h),
        width: w as u32,
        height: h as u32,
    }
}

/// Lo que la ventana debe hacer después de `process`.
#[derive(Debug, Default, PartialEq)]
pub struct Update {
    pub redraw: bool,
    /// Nuevo título de la ventana, si cambió.
    pub window_title: Option<String>,
    /// Nueva forma del cursor, si cambió.
    pub cursor: Option<Cursor>,
}

#[derive(Serialize)]
struct TabState<'a> {
    id: u64,
    title: &'a str,
    url: &'a str,
    loading: bool,
    security: Security,
    active: bool,
}

#[derive(Serialize)]
struct ChromeState<'a> {
    tabs: Vec<TabState<'a>>,
    url: &'a str,
    loading: bool,
    security: Option<Security>,
    can_back: bool,
    can_forward: bool,
}

/// Solo se guardan en el historial las páginas web y los archivos locales.
fn recordable(url: &str) -> bool {
    let web = url.starts_with("http://") || url.starts_with("https://");
    (web || url.starts_with("file:")) && !url.starts_with(INTERNAL_ORIGIN)
}

pub struct BrowserCore<E: WebEngine> {
    engine: E,
    chrome: ViewId,
    tabs: TabStrip,
    history: Option<History>,
    size: PixelSize,
    scale: f32,
    chrome_ready: bool,
    keyboard: KeyboardTarget,
    dirty: bool,
    /// La interfaz ya muestra el último estado enviado.
    chrome_synced: bool,
    last_title: String,
    /// Altura del panel de sugerencias (CSS). 0 = cerrado.
    panel_css: f32,
    suggestions: Vec<Suggestion>,
    /// Vista bajo el puntero y el cursor que pidió cada vista.
    hovered: Option<ViewId>,
    cursors: HashMap<ViewId, Cursor>,
    last_cursor: Cursor,
    /// Pestañas con URL o título recién cambiados, esperando `TITLE_SETTLE`.
    pending_titles: HashMap<ViewId, Instant>,
    /// Vista de diálogos y listas (oculta si no hay ninguno).
    overlay: ViewId,
    overlay_ready: bool,
    /// Controles abiertos por las páginas, en orden de llegada.
    controls: Vec<OpenControl>,
    /// El control que muestra ahora la vista de diálogos y dónde.
    shown: Option<(ControlId, Rect)>,
    /// overlay.html confirmó que dibujó este control.
    overlay_synced: Option<ControlId>,
    /// Última posición del ratón (para colocar el menú contextual).
    pointer: Option<(f32, f32)>,
}

impl<E: WebEngine> BrowserCore<E> {
    /// Crea la interfaz y la primera pestaña con `start` (dirección o búsqueda).
    pub fn new(
        mut engine: E,
        history: Option<History>,
        size: PixelSize,
        scale: f32,
        start: &str,
    ) -> Result<Self> {
        engine.register_internal_resource(
            CHROME_PATH,
            "text/html; charset=utf-8",
            CHROME_HTML.as_bytes().to_vec(),
        );
        engine.set_scale_factor(scale);
        let (chrome_rect, _) = layout(size, scale);
        engine.register_internal_resource(
            OVERLAY_PATH,
            "text/html; charset=utf-8",
            OVERLAY_HTML.as_bytes().to_vec(),
        );
        let chrome = engine
            .create_privileged_view(&format!("{INTERNAL_ORIGIN}{CHROME_PATH}"), chrome_rect)?;
        let overlay_rect = Rect {
            x: 0,
            y: 0,
            width: (DIALOG_WIDTH_CSS * scale) as u32,
            height: (DIALOG_HEIGHT_CSS * scale) as u32,
        };
        let overlay = engine
            .create_privileged_view(&format!("{INTERNAL_ORIGIN}{OVERLAY_PATH}"), overlay_rect)?;
        engine.set_visible(overlay, false);
        let mut core = Self {
            engine,
            chrome,
            tabs: TabStrip::new(),
            history,
            size,
            scale,
            chrome_ready: false,
            keyboard: KeyboardTarget::Content,
            dirty: true,
            chrome_synced: false,
            last_title: String::new(),
            panel_css: 0.0,
            suggestions: Vec::new(),
            hovered: None,
            cursors: HashMap::new(),
            last_cursor: Cursor::Default,
            pending_titles: HashMap::new(),
            overlay,
            overlay_ready: false,
            controls: Vec::new(),
            shown: None,
            overlay_synced: None,
            pointer: None,
        };
        core.open_tab(start)?;
        Ok(core)
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
    }

    pub fn chrome_view(&self) -> ViewId {
        self.chrome
    }

    pub fn chrome_ready(&self) -> bool {
        self.chrome_ready
    }

    pub fn overlay_view(&self) -> ViewId {
        self.overlay
    }

    /// Controles abiertos por las páginas que esperan respuesta.
    pub fn controls(&self) -> &[OpenControl] {
        &self.controls
    }

    /// El control que se ve ahora y su rectángulo en la ventana.
    pub fn shown_control(&self) -> Option<(ControlId, Rect)> {
        self.shown
    }

    /// `true` cuando overlay.html ya dibujó el control que se muestra.
    pub fn overlay_synced(&self) -> bool {
        self.shown.is_some() && self.shown.map(|s| s.0) == self.overlay_synced
    }

    /// Responde el control que se muestra (lo mismo que hacen sus botones).
    pub fn answer_control(&mut self, response: ControlResponse) {
        if let Some((id, _)) = self.shown {
            self.finish_control(id, response);
        }
    }

    fn finish_control(&mut self, id: ControlId, response: ControlResponse) {
        if let Some(i) = self.controls.iter().position(|c| c.id == id) {
            let open = self.controls.remove(i);
            // "Abrir en pestaña nueva": Servo pediría crear otra WebView; Nexus
            // abre una pestaña propia y al motor le dice que se cerró el menú.
            let new_tab = match (&open.control, &response) {
                (
                    Control::ContextMenu { link_url, .. },
                    ControlResponse::Menu(MenuAction::OpenLinkInNewTab),
                ) => link_url.clone(),
                (
                    Control::ContextMenu { image_url, .. },
                    ControlResponse::Menu(MenuAction::OpenImageInNewTab),
                ) => image_url.clone(),
                _ => None,
            };
            match new_tab {
                Some(url) => {
                    self.engine.respond_control(id, ControlResponse::Cancel);
                    if let Err(e) = self.open_tab(&url) {
                        eprintln!("[nexus] no se pudo abrir la pestaña: {e}");
                    }
                }
                None => self.engine.respond_control(id, response),
            }
        }
        self.sync_controls();
    }

    /// Selector de archivos pedido por la pestaña activa, para abrir el
    /// diálogo del sistema (lo hace la ventana, no la vista de diálogos).
    pub fn file_request(&self) -> Option<(ControlId, &Control)> {
        let active = self.active_view()?;
        self.controls
            .iter()
            .find(|c| c.view == active && matches!(c.control, Control::FilePicker { .. }))
            .map(|c| (c.id, &c.control))
    }

    /// Responde un selector de archivos. Vacío: cancelado (se quedan los que había).
    pub fn answer_files(&mut self, id: ControlId, paths: Vec<std::path::PathBuf>) {
        let is_file = self
            .controls
            .iter()
            .any(|c| c.id == id && matches!(c.control, Control::FilePicker { .. }));
        if is_file {
            self.finish_control(id, ControlResponse::Files(paths));
        }
    }

    /// Muestra el primer control de la pestaña activa, o esconde la vista de
    /// diálogos. Los controles de otras pestañas esperan a que se activen.
    fn sync_controls(&mut self) {
        if !self.overlay_ready {
            return;
        }
        let active = self.active_view();
        let wanted = self
            .controls
            .iter()
            .find(|c| Some(c.view) == active && !matches!(c.control, Control::FilePicker { .. }))
            .cloned();
        let content = self.content_rect();
        match wanted {
            Some(c) => {
                let rect = control_rect(&c.control, content, self.size, self.scale);
                if self.shown == Some((c.id, rect)) {
                    return;
                }
                let new_control = self.shown.map(|s| s.0) != Some(c.id);
                self.shown = Some((c.id, rect));
                self.engine.set_view_rect(self.overlay, rect);
                self.engine.set_visible(self.overlay, true);
                if new_control {
                    self.overlay_synced = None;
                    let url = self
                        .tabs
                        .tabs()
                        .iter()
                        .find(|t| t.view == c.view)
                        .map(|t| t.url.clone())
                        .unwrap_or_default();
                    if keeps_page_focus(&c.control) {
                        // La página conserva el foco y solo las teclas van a la lista.
                        self.keyboard = KeyboardTarget::Overlay;
                    } else {
                        self.set_keyboard(KeyboardTarget::Overlay);
                    }
                    let json = overlay_json(&c, &url);
                    let script = format!("window.nexusOverlay && nexusOverlay.show({json})");
                    self.engine.evaluate_script(self.overlay, &script);
                }
            }
            None => {
                if self.shown.take().is_some() {
                    self.overlay_synced = None;
                    self.engine.set_visible(self.overlay, false);
                    if self.keyboard == KeyboardTarget::Overlay {
                        self.set_keyboard(KeyboardTarget::Content);
                    }
                }
            }
        }
        self.dirty = true;
    }

    /// `true` cuando la interfaz confirmó que muestra el estado actual.
    pub fn chrome_synced(&self) -> bool {
        self.chrome_synced && !self.dirty
    }

    pub fn tabs(&self) -> &TabStrip {
        &self.tabs
    }

    pub fn history(&self) -> Option<&History> {
        self.history.as_ref()
    }

    /// Últimas sugerencias enviadas a la interfaz.
    pub fn suggestions(&self) -> &[Suggestion] {
        &self.suggestions
    }

    /// Rectángulo actual de la interfaz (incluye el panel de sugerencias abierto).
    pub fn chrome_rect(&self) -> Rect {
        let (mut chrome, _) = layout(self.size, self.scale);
        let extra = (self.panel_css * self.scale).round() as u32;
        chrome.height = (chrome.height + extra).min(self.size.height);
        chrome
    }

    pub fn keyboard_target(&self) -> KeyboardTarget {
        self.keyboard
    }

    pub fn active_view(&self) -> Option<ViewId> {
        self.tabs.active().map(|t| t.view)
    }

    fn content_rect(&self) -> Rect {
        layout(self.size, self.scale).1
    }

    fn show_only_active(&mut self) {
        let active = self.active_view();
        let views: Vec<ViewId> = self.tabs.tabs().iter().map(|t| t.view).collect();
        for view in views {
            self.engine.set_visible(view, Some(view) == active);
        }
        self.dirty = true;
        self.sync_controls();
    }

    /// Abre una pestaña nueva con `input` y la activa.
    pub fn open_tab(&mut self, input: &str) -> Result<TabId> {
        let url = if input.trim().is_empty() {
            NEW_TAB_URL.to_string()
        } else {
            normalize_input(input)
        };
        let view = self.engine.create_view(&url, self.content_rect())?;
        let id = self.tabs.add(view, &url);
        self.show_only_active();
        Ok(id)
    }

    /// Cierra una pestaña. Si era la última, abre una nueva vacía.
    pub fn close_tab(&mut self, id: TabId) -> Result<()> {
        if let Some(view) = self.tabs.close(id) {
            self.engine.close_view(view);
            self.cursors.remove(&view);
            self.pending_titles.remove(&view);
            // El motor cancela los controles de la vista al cerrarla.
            self.controls.retain(|c| c.view != view);
            if self.tabs.is_empty() {
                self.open_tab("")?;
            }
            self.show_only_active();
        }
        Ok(())
    }

    pub fn switch_tab(&mut self, id: TabId) {
        if self.tabs.activate(id) {
            self.show_only_active();
        }
    }

    pub fn cycle_tabs(&mut self, backwards: bool) {
        self.tabs.cycle(backwards);
        self.show_only_active();
    }

    pub fn close_active_tab(&mut self) -> Result<()> {
        match self.tabs.active().map(|t| t.id) {
            Some(id) => self.close_tab(id),
            None => Ok(()),
        }
    }

    /// Navega la pestaña activa a una dirección o búsqueda.
    pub fn navigate(&mut self, input: &str) -> Result<()> {
        if input.trim().is_empty() {
            return Ok(());
        }
        let url = normalize_input(input);
        if let Some(view) = self.active_view() {
            self.engine.navigate(view, &url)?;
            self.focus_content();
        }
        Ok(())
    }

    pub fn go_back(&mut self) {
        if let Some(v) = self.active_view() {
            self.engine.go_back(v);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(v) = self.active_view() {
            self.engine.go_forward(v);
        }
    }

    pub fn reload(&mut self) {
        if let Some(v) = self.active_view() {
            self.engine.reload(v);
        }
    }

    /// Pone el teclado en la barra de direcciones y selecciona su texto.
    pub fn focus_address_bar(&mut self) {
        self.set_keyboard(KeyboardTarget::Chrome);
        self.engine
            .evaluate_script(self.chrome, "window.nexus && nexus.focusAddress()");
    }

    pub fn focus_content(&mut self) {
        self.set_keyboard(KeyboardTarget::Content);
    }

    fn set_keyboard(&mut self, target: KeyboardTarget) {
        self.keyboard = target;
        let chrome = self.chrome;
        self.engine
            .set_focus(chrome, target == KeyboardTarget::Chrome);
        let overlay = self.overlay;
        self.engine
            .set_focus(overlay, target == KeyboardTarget::Overlay);
        if let Some(v) = self.active_view() {
            self.engine.set_focus(v, target == KeyboardTarget::Content);
        }
    }

    /// Nuevo tamaño de la ventana (píxeles físicos).
    pub fn resize(&mut self, size: PixelSize) {
        self.size = size;
        self.apply_layout();
    }

    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale = scale;
        self.engine.set_scale_factor(scale);
        self.apply_layout();
    }

    fn apply_layout(&mut self) {
        self.engine.resize_surface(self.size);
        let (_, content_rect) = layout(self.size, self.scale);
        let chrome_rect = self.chrome_rect();
        self.engine.set_view_rect(self.chrome, chrome_rect);
        let views: Vec<ViewId> = self.tabs.tabs().iter().map(|t| t.view).collect();
        for view in views {
            self.engine.set_view_rect(view, content_rect);
        }
        self.sync_controls();
    }

    /// Envía la entrada a la vista que corresponde. El ratón va a la vista que
    /// está debajo del puntero; un clic además le da el teclado.
    pub fn handle_input(&mut self, event: InputEvent) {
        // Ctrl+C/X/V: Servo necesita la acción de portapapeles, no la tecla.
        let event = match event {
            InputEvent::Key {
                ref key,
                pressed,
                modifiers,
                ..
            } => match clipboard_shortcut(key, modifiers) {
                Some(action) if pressed => InputEvent::Clipboard(action),
                Some(_) => return,
                None => event,
            },
            other => other,
        };
        // El panel de sugerencias abierto tapa la parte de arriba del contenido.
        let (_, content_rect) = layout(self.size, self.scale);
        let chrome_rect = self.chrome_rect();
        let shown = self.shown;
        if let Some(p) = event.position() {
            self.pointer = Some(p);
        }
        let target = match event.position() {
            // Un diálogo o lista abierta va encima de todo.
            Some((x, y)) if shown.is_some_and(|(_, r)| r.contains(x, y)) => {
                shown.map(|(_, r)| (self.overlay, r, KeyboardTarget::Overlay))
            }
            Some((x, y)) if shown.is_some() && content_rect.contains(x, y) => {
                // Fuera del control, la página no recibe nada. Un clic fuera de
                // una lista la cierra sin cambiar la opción, como en otros navegadores.
                let popup = self
                    .controls
                    .iter()
                    .any(|c| Some(c.id) == shown.map(|s| s.0) && is_popup(&c.control));
                if popup && matches!(event, InputEvent::MouseButton { pressed: true, .. }) {
                    self.answer_control(ControlResponse::Cancel);
                }
                None
            }
            Some((x, y)) if chrome_rect.contains(x, y) => {
                Some((self.chrome, chrome_rect, KeyboardTarget::Chrome))
            }
            Some((x, y)) if content_rect.contains(x, y) => self
                .active_view()
                .map(|v| (v, content_rect, KeyboardTarget::Content)),
            Some(_) => None,
            None => {
                let view = match self.keyboard {
                    KeyboardTarget::Chrome => Some(self.chrome),
                    KeyboardTarget::Content => self.active_view(),
                    KeyboardTarget::Overlay => Some(self.overlay),
                };
                view.map(|v| (v, Rect::default(), self.keyboard))
            }
        };
        let Some((view, rect, region)) = target else {
            return;
        };
        if event.position().is_some() {
            self.hovered = Some(view);
        }
        if matches!(event, InputEvent::MouseButton { pressed: true, .. }) && region != self.keyboard
        {
            self.set_keyboard(region);
        }
        let event = event.translated(rect.x as f32, rect.y as f32);
        self.engine.handle_input(view, event);
    }

    /// Atiende un mensaje de la interfaz. Se ignoran los de otras vistas.
    pub fn handle_message(&mut self, from: ViewId, message: &str) -> Result<()> {
        if from == self.overlay {
            self.handle_overlay_message(message);
            return Ok(());
        }
        if from != self.chrome {
            return Ok(());
        }
        let Ok(message) = serde_json::from_str::<ChromeMessage>(message) else {
            return Ok(());
        };
        match message {
            ChromeMessage::Navigate { input } => self.navigate(&input)?,
            ChromeMessage::Back => self.go_back(),
            ChromeMessage::Forward => self.go_forward(),
            ChromeMessage::Reload => self.reload(),
            ChromeMessage::NewTab => {
                self.open_tab("")?;
                self.focus_address_bar();
            }
            ChromeMessage::CloseTab { id } => self.close_tab(TabId(id))?,
            ChromeMessage::SwitchTab { id } => self.switch_tab(TabId(id)),
            ChromeMessage::FocusContent => self.focus_content(),
            ChromeMessage::StateApplied => self.chrome_synced = true,
            ChromeMessage::Suggest { query } => self.send_suggestions(&query),
            ChromeMessage::Panel { height } => {
                let height = if height.is_finite() {
                    height.clamp(0.0, MAX_PANEL_CSS)
                } else {
                    0.0
                };
                if height != self.panel_css {
                    self.panel_css = height;
                    self.apply_layout();
                }
            }
        }
        Ok(())
    }

    fn handle_overlay_message(&mut self, message: &str) {
        let Ok(message) = serde_json::from_str::<OverlayMessage>(message) else {
            return;
        };
        let current = self.shown.map(|s| s.0);
        match message {
            // Solo vale la respuesta al control que se está mostrando.
            OverlayMessage::Answer {
                id,
                ok,
                text,
                selected,
                action,
                color,
            } if current == Some(ControlId(id)) => {
                let response = OverlayMessage::response(ok, text, selected, action, color);
                self.finish_control(ControlId(id), response);
            }
            OverlayMessage::Shown { id } if current == Some(ControlId(id)) => {
                self.overlay_synced = Some(ControlId(id));
            }
            _ => {}
        }
    }

    /// Guarda (URL, título) de las pestañas que llevan `TITLE_SETTLE` sin cambios.
    fn flush_pending_titles(&mut self) {
        let now = Instant::now();
        let ready: Vec<ViewId> = self
            .pending_titles
            .iter()
            .filter(|(_, t)| now.duration_since(**t) >= TITLE_SETTLE)
            .map(|(v, _)| *v)
            .collect();
        for view in ready {
            self.pending_titles.remove(&view);
            if let Some(tab) = self.tabs.by_view_mut(view) {
                let (url, title) = (tab.url.clone(), tab.title.clone());
                if recordable(&url) && !title.trim().is_empty() {
                    self.record(|h| h.update_title(&url, &title));
                }
            }
        }
    }

    /// Busca en el historial y manda las sugerencias a la interfaz.
    fn send_suggestions(&mut self, query: &str) {
        self.suggestions = match &self.history {
            Some(h) => h
                .search(query, SUGGESTION_LIMIT)
                .unwrap_or_default()
                .into_iter()
                .map(|e| Suggestion {
                    url: e.url,
                    title: e.title,
                    snippet: e.snippet,
                })
                .collect(),
            None => Vec::new(),
        };
        let json = serde_json::to_string(&self.suggestions).expect("sugerencias serializables");
        let script = format!("window.nexus && nexus.suggestions({json})");
        self.engine.evaluate_script(self.chrome, &script);
    }

    fn record<T, Er: std::fmt::Display>(
        &self,
        f: impl FnOnce(&History) -> std::result::Result<T, Er>,
    ) {
        if let Some(h) = &self.history {
            if let Err(e) = f(h) {
                eprintln!("[nexus] historial: {e}");
            }
        }
    }

    fn on_tab_event(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::UrlChanged { view, url } => {
                if recordable(&url) {
                    self.record(|h| h.record_visit(&url));
                }
                if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.url = url;
                    // El título se guarda cuando URL y título dejen de cambiar.
                    self.pending_titles.insert(view, Instant::now());
                }
            }
            EngineEvent::TitleChanged { view, title } => {
                let title = title.unwrap_or_default();
                if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.title = title;
                    // No guardarlo ya: la URL de este título puede no haber llegado.
                    self.pending_titles.insert(view, Instant::now());
                }
            }
            EngineEvent::LoadStarted { view } => {
                if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.loading = true;
                }
            }
            EngineEvent::LoadFinished { view } => {
                if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.loading = false;
                }
            }
            EngineEvent::ControlShown {
                view,
                id,
                mut control,
            } => {
                // El menú sale donde está el ratón, no en el borde del elemento.
                if let (Control::ContextMenu { rect, .. }, Some((x, y))) =
                    (&mut control, self.pointer)
                {
                    let content = self.content_rect();
                    *rect = Rect {
                        x: x as i32 - content.x,
                        y: y as i32 - content.y,
                        width: 0,
                        height: 0,
                    };
                }
                self.controls.push(OpenControl { view, id, control });
                self.sync_controls();
            }
            EngineEvent::ControlHidden { id, .. } => {
                self.controls.retain(|c| c.id != id);
                self.sync_controls();
            }
            EngineEvent::FrameReady { .. }
            | EngineEvent::Message { .. }
            | EngineEvent::CursorChanged { .. } => return,
        }
        self.dirty = true;
    }

    /// Procesa el trabajo pendiente del motor. Llamar cuando el `Waker`
    /// despierte el bucle y después de cada evento de la ventana.
    pub fn process(&mut self) -> Result<Update> {
        let mut update = Update::default();
        self.engine.spin();
        for event in self.engine.drain_events() {
            if std::env::var_os("NEXUS_DEBUG_EVENTS").is_some()
                && !matches!(event, EngineEvent::FrameReady { .. })
            {
                let title = match &event {
                    EngineEvent::UrlChanged { view, .. }
                    | EngineEvent::TitleChanged { view, .. } => {
                        format!(" [page_title={:?}]", self.engine.page_title(*view))
                    }
                    _ => String::new(),
                };
                eprintln!("[evento] {event:?}{title}");
            }
            match event {
                EngineEvent::FrameReady { .. } => update.redraw = true,
                EngineEvent::Message { view, message } => self.handle_message(view, &message)?,
                EngineEvent::CursorChanged { view, cursor } => {
                    self.cursors.insert(view, cursor);
                }
                EngineEvent::LoadFinished { view } if view == self.chrome => {
                    self.chrome_ready = true;
                    self.dirty = true;
                }
                EngineEvent::LoadFinished { view } if view == self.overlay => {
                    self.overlay_ready = true;
                    self.sync_controls();
                }
                e => self.on_tab_event(e),
            }
        }
        self.flush_pending_titles();
        if self.dirty && self.chrome_ready {
            self.push_state();
        }
        let cursor = self
            .hovered
            .and_then(|v| self.cursors.get(&v).copied())
            .unwrap_or_default();
        if cursor != self.last_cursor {
            self.last_cursor = cursor;
            update.cursor = Some(cursor);
        }
        let title = self
            .tabs
            .active()
            .map(|t| t.display_title().to_string())
            .unwrap_or_default();
        if title != self.last_title {
            update.window_title = Some(if title.is_empty() {
                "Nexus Browser".into()
            } else {
                format!("{title} — Nexus Browser")
            });
            self.last_title = title;
        }
        Ok(update)
    }

    /// Manda el estado actual a la interfaz.
    fn push_state(&mut self) {
        self.dirty = false;
        self.chrome_synced = false;
        let active = self.tabs.active();
        let active_view = active.map(|t| t.view);
        let state = ChromeState {
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|t| TabState {
                    id: t.id.0,
                    title: t.display_title(),
                    url: &t.url,
                    loading: t.loading,
                    security: t.security(),
                    active: Some(t.view) == active_view,
                })
                .collect(),
            url: active.map(|t| t.url.as_str()).unwrap_or(""),
            loading: active.is_some_and(|t| t.loading),
            security: active.map(|t| t.security()),
            can_back: active_view.is_some_and(|v| self.engine.can_go_back(v)),
            can_forward: active_view.is_some_and(|v| self.engine.can_go_forward(v)),
        };
        let json = serde_json::to_string(&state).expect("estado serializable");
        let script = format!("window.nexus && nexus.update({json})");
        self.engine.evaluate_script(self.chrome, &script);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_engine::SelectOption;

    #[test]
    fn origen_de_los_dialogos() {
        assert_eq!(page_origin("https://ejemplo.com/a?b#c"), "ejemplo.com");
        assert_eq!(
            page_origin("http://u:p@ejemplo.com:8080/x"),
            "ejemplo.com:8080"
        );
        assert_eq!(page_origin("file:///tmp/a.html"), "Este archivo");
        assert_eq!(page_origin("about:blank"), "");
    }

    #[test]
    fn posicion_de_dialogos_y_listas() {
        let window = PixelSize {
            width: 1000,
            height: 700,
        };
        let content = Rect {
            x: 0,
            y: 84,
            width: 1000,
            height: 616,
        };
        let alert = Control::Alert {
            message: "x".into(),
        };
        let r = control_rect(&alert, content, window, 1.0);
        assert_eq!((r.x, r.y, r.width, r.height), (280, 108, 440, 180));
        // HiDPI: el doble de píxeles físicos.
        let r2 = control_rect(&alert, content, window, 2.0);
        assert_eq!((r2.width, r2.height), (880, 360));

        let option = |id, group: Option<&str>| SelectOption {
            id,
            label: format!("o{id}"),
            disabled: false,
            group: group.map(str::to_string),
        };
        let select = |y, options| Control::Select {
            rect: Rect {
                x: 20,
                y,
                width: 120,
                height: 30,
            },
            options,
            selected: vec![0],
            multiple: false,
        };
        // Debajo del select, con ancho mínimo; el grupo suma su encabezado.
        let s = select(
            20,
            vec![option(0, None), option(1, Some("g")), option(2, Some("g"))],
        );
        let r = control_rect(&s, content, window, 1.0);
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (20, 134, 180, 3 * 30 + 26 + 10)
        );
        // Abajo no cabe: se abre hacia arriba.
        let s = select(560, (0..5).map(|i| option(i, None)).collect());
        let r = control_rect(&s, content, window, 1.0);
        assert_eq!(r.y, 84 + 560 - (5 * 30 + 10));
        // Muchas opciones: altura máxima (con scroll dentro).
        let s = select(20, (0..100).map(|i| option(i, None)).collect());
        assert_eq!(
            control_rect(&s, content, window, 1.0).height,
            SELECT_MAX_CSS as u32
        );
    }

    #[test]
    fn acciones_del_menu_y_colores() {
        for a in MENU_ACTIONS {
            assert_eq!(parse_menu_action(menu_action_name(a)), Some(a));
            assert!(!menu_label(a).is_empty());
        }
        assert_eq!(parse_menu_action("borrar_todo"), None);
        let c = Rgb {
            r: 0x33,
            g: 0x66,
            b: 0x99,
        };
        assert_eq!(color_hex(c), "#336699");
        assert_eq!(parse_color_hex("#336699"), Some(c));
        assert_eq!(
            parse_color_hex(" #FFFFFF "),
            Some(Rgb {
                r: 255,
                g: 255,
                b: 255
            })
        );
        for bad in ["336699", "#33669", "#3366999", "#gg0000", "#ñññ", ""] {
            assert_eq!(parse_color_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn posicion_del_menu_y_del_color() {
        let window = PixelSize {
            width: 1000,
            height: 700,
        };
        let content = Rect {
            x: 0,
            y: 84,
            width: 1000,
            height: 616,
        };
        let item = |action| MenuItem::Action {
            action,
            enabled: true,
        };
        let menu = |x, y| Control::ContextMenu {
            rect: Rect {
                x,
                y,
                width: 0,
                height: 0,
            },
            items: vec![
                item(MenuAction::GoBack),
                item(MenuAction::Reload),
                MenuItem::Separator,
                item(MenuAction::SelectAll),
            ],
            link_url: None,
            image_url: None,
        };
        let h = 3 * 30 + 9 + 10;
        // En el puntero.
        let r = control_rect(&menu(100, 50), content, window, 1.0);
        assert_eq!((r.x, r.y, r.width, r.height), (100, 134, 250, h));
        // Pegado al borde derecho o de abajo: se abre hacia el otro lado.
        let r = control_rect(&menu(900, 560), content, window, 1.0);
        assert_eq!((r.x, r.y), (900 - 250, 84 + 560 - h as i32));
        // El color, debajo de su <input>.
        let color = Control::ColorPicker {
            rect: Rect {
                x: 20,
                y: 130,
                width: 60,
                height: 30,
            },
            current: None,
        };
        let r = control_rect(&color, content, window, 1.0);
        assert_eq!((r.x, r.y, r.width, r.height), (20, 84 + 160, 264, 236));
    }

    #[test]
    fn respuestas_de_menu_y_color() {
        let answer = |s: &str| match serde_json::from_str::<OverlayMessage>(s).unwrap() {
            OverlayMessage::Answer {
                ok,
                text,
                selected,
                action,
                color,
                ..
            } => OverlayMessage::response(ok, text, selected, action, color),
            m => panic!("{m:?}"),
        };
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":true,"action":"copy_link"}"#),
            ControlResponse::Menu(MenuAction::CopyLink)
        );
        assert_eq!(
            answer(r##"{"type":"answer","id":1,"ok":true,"color":"#ff0000"}"##),
            ControlResponse::Color(Rgb { r: 255, g: 0, b: 0 })
        );
        // Lo que no se entiende cancela; nunca se adivina.
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":true,"action":"formatear"}"#),
            ControlResponse::Cancel
        );
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":true,"color":"rojo"}"#),
            ControlResponse::Cancel
        );
    }

    #[test]
    fn respuestas_de_la_vista_de_dialogos() {
        let parse = |s: &str| serde_json::from_str::<OverlayMessage>(s).unwrap();
        let answer = |s: &str| match parse(s) {
            OverlayMessage::Answer {
                ok,
                text,
                selected,
                action,
                color,
                ..
            } => OverlayMessage::response(ok, text, selected, action, color),
            m => panic!("{m:?}"),
        };
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":true}"#),
            ControlResponse::Ok
        );
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":false,"text":"x"}"#),
            ControlResponse::Cancel
        );
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":true,"text":"ñ"}"#),
            ControlResponse::Text("ñ".into())
        );
        assert_eq!(
            answer(r#"{"type":"answer","id":1,"ok":true,"selected":[2,0]}"#),
            ControlResponse::Select(vec![2, 0])
        );
        assert_eq!(
            parse(r#"{"type":"shown","id":7}"#),
            OverlayMessage::Shown { id: 7 }
        );
    }

    #[test]
    fn layout_con_y_sin_hidpi() {
        let size = PixelSize {
            width: 1200,
            height: 800,
        };
        let (c, p) = layout(size, 1.0);
        assert_eq!((c.y, c.height, p.y, p.height), (0, 84, 84, 716));
        let (c, p) = layout(size, 2.0);
        assert_eq!((c.height, p.y, p.height), (168, 168, 632));
        assert_eq!(p.width, 1200);
        // Ventana más baja que la interfaz: el contenido queda en cero.
        let tiny = PixelSize {
            width: 300,
            height: 50,
        };
        let (c, p) = layout(tiny, 1.0);
        assert_eq!((c.height, p.height), (50, 0));
    }

    #[test]
    fn atajos_del_portapapeles() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        assert_eq!(clipboard_shortcut("c", ctrl), Some(ClipboardAction::Copy));
        assert_eq!(clipboard_shortcut("X", ctrl), Some(ClipboardAction::Cut));
        assert_eq!(clipboard_shortcut("v", meta), Some(ClipboardAction::Paste));
        assert_eq!(clipboard_shortcut("v", Modifiers::default()), None);
        assert_eq!(clipboard_shortcut("t", ctrl), None);
        let ctrl_shift = Modifiers {
            shift: true,
            ..ctrl
        };
        assert_eq!(clipboard_shortcut("c", ctrl_shift), None);
    }

    #[test]
    fn mensajes_de_la_interfaz() {
        let m: ChromeMessage =
            serde_json::from_str(r#"{"type":"navigate","input":"rust lang"}"#).unwrap();
        assert_eq!(
            m,
            ChromeMessage::Navigate {
                input: "rust lang".into()
            }
        );
        let m: ChromeMessage = serde_json::from_str(r#"{"type":"suggest","query":"rus"}"#).unwrap();
        assert_eq!(
            m,
            ChromeMessage::Suggest {
                query: "rus".into()
            }
        );
        let m: ChromeMessage = serde_json::from_str(r#"{"type":"panel","height":200}"#).unwrap();
        assert_eq!(m, ChromeMessage::Panel { height: 200.0 });
        let m: ChromeMessage = serde_json::from_str(r#"{"type":"close_tab","id":3}"#).unwrap();
        assert_eq!(m, ChromeMessage::CloseTab { id: 3 });
        assert!(serde_json::from_str::<ChromeMessage>(r#"{"type":"rm_rf"}"#).is_err());
    }

    #[test]
    fn que_se_guarda_en_el_historial() {
        assert!(recordable("https://a.com/"));
        assert!(recordable("file:///tmp/a.html"));
        assert!(!recordable("about:blank"));
        assert!(!recordable("https://nexus.internal/chrome.html"));
        assert!(!recordable("data:text/html,hola"));
    }
}
