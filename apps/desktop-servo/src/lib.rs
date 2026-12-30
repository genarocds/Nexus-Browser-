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
    MenuAction, MenuItem, Modifiers, NewViewRequest, PixelSize, Rect, Rgb, ViewId, WebEngine,
    INTERNAL_ORIGIN,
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
/// Página de los tooltips (`title`), servida en `INTERNAL_ORIGIN/tooltip.html`.
pub const TOOLTIP_HTML: &str = include_str!("../chrome/tooltip.html");
pub const TOOLTIP_PATH: &str = "/tooltip.html";
pub const TOOLTIP_MAX_WIDTH_CSS: f32 = 360.0;
pub const TOOLTIP_LINE_CSS: f32 = 18.0;
/// Tiempo con el ratón quieto antes de buscar el `title` bajo el puntero.
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
/// El tooltip que no viene de Servo (atributo `title`) usa este id.
const TITLE_TOOLTIP: ControlId = ControlId(u64::MAX);

/// Script que devuelve el `title` del elemento en (x, y) o de su ancestro más
/// cercano, en píxeles CSS de la vista. Servo 0.9 solo pide tooltips para el
/// `alt` de las imágenes, no para `title`.
pub fn title_query_script(x: f32, y: f32) -> String {
    format!(
        "(function (x, y) {{ var e = document.elementFromPoint(x, y); \
         for (; e && e.nodeType === 1; e = e.parentElement) {{ \
         var t = e.getAttribute('title'); if (t && t.trim()) return t; }} \
         return null; }})({x:.1}, {y:.1})"
    )
}

/// El ratón quieto sobre una vista, para el tooltip de `title`.
#[derive(Debug, Clone, Copy)]
struct Hover {
    since: Instant,
    view: ViewId,
    /// Punto en píxeles CSS de la vista.
    css: (f32, f32),
    query: Option<u64>,
}

/// Dónde va un tooltip: debajo y a la derecha del puntero, dentro de la ventana.
/// El tamaño se estima por el texto (12.5 px ≈ 7 px por carácter, hasta 4 líneas).
pub fn tooltip_rect(text: &str, pointer: (f32, f32), window: PixelSize, scale: f32) -> Rect {
    let px = |css: f32| (css * scale).round() as i32;
    let chars = text.chars().count().max(1) as f32;
    let one_line = chars * 7.0 + 20.0;
    let width = one_line.clamp(40.0, TOOLTIP_MAX_WIDTH_CSS);
    let explicit = text.lines().count().max(1) as f32;
    let lines = (one_line / TOOLTIP_MAX_WIDTH_CSS)
        .ceil()
        .max(explicit)
        .min(4.0);
    let (w, h) = (px(width), px(lines * TOOLTIP_LINE_CSS + 12.0));
    let (ww, wh) = (window.width as i32, window.height as i32);
    let mut x = pointer.0 as i32 + px(12.0);
    let mut y = pointer.1 as i32 + px(20.0);
    if y + h > wh {
        y = pointer.1 as i32 - h - px(8.0);
    }
    if x + w > ww {
        x = ww - w;
    }
    Rect {
        x: x.max(0),
        y: y.max(0),
        width: w.min(ww).max(1) as u32,
        height: h.min(wh).max(1) as u32,
    }
}
/// Medidas de los controles en píxeles CSS (deben cuadrar con overlay.html).
pub const DIALOG_WIDTH_CSS: f32 = 440.0;
pub const DIALOG_HEIGHT_CSS: f32 = 180.0;
pub const PROMPT_HEIGHT_CSS: f32 = 220.0;
pub const SELECT_ROW_CSS: f32 = 30.0;
pub const SELECT_GROUP_CSS: f32 = 26.0;
pub const SELECT_FOOTER_CSS: f32 = 45.0;
pub const SELECT_MAX_CSS: f32 = 320.0;
pub const SELECT_MIN_WIDTH_CSS: f32 = 180.0;
/// Una página solo puede abrir una pestaña (`target="_blank"`, `window.open`)
/// si el usuario hizo clic o pulsó una tecla en ella hace menos de esto. Cada
/// interacción vale para una sola pestaña. Servo 0.9 no bloquea ventanas emergentes.
pub const POPUP_ACTIVATION: Duration = Duration::from_secs(5);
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

/// Controles que no usan la vista de diálogos: los tooltips van en su propia
/// vista y el selector de archivos es el diálogo del sistema.
fn uses_overlay(control: &Control) -> bool {
    !matches!(
        control,
        Control::Tooltip { .. } | Control::FilePicker { .. }
    )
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
/// Plazo máximo para esperar que una pestaña vacía termine de cargar `about:blank`
/// antes de hacer la navegación que se le pidió.
pub const FRESH_TAB_TIMEOUT: Duration = Duration::from_secs(1);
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
        // Van en otra vista o en el diálogo del sistema; no llegan aquí.
        Control::FilePicker { .. } => state.kind = "file",
        Control::Tooltip { .. } => state.kind = "tooltip",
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
        // Van en otra vista o en el diálogo del sistema, no en esta.
        Control::FilePicker { .. } | Control::Tooltip { .. } => (1, 1, content.x, content.y),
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
/// La URL tal como se guarda en el historial: sin `usuario:clave@`, que nunca
/// debe quedar escrito en disco. `None` si no se guarda.
pub fn history_url(url: &str) -> Option<String> {
    if !recordable(url) {
        return None;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some(url.to_string());
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    Some(format!("{scheme}://{host}{tail}"))
}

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
    /// Último clic o tecla del usuario en cada pestaña (para permitir ventanas nuevas).
    activations: HashMap<ViewId, Instant>,
    /// Ventanas emergentes bloqueadas por pestaña.
    blocked_popups: HashMap<ViewId, u32>,
    /// Vista de tooltips y el que muestra ahora (con su texto y rectángulo).
    tooltip_view: ViewId,
    tooltip: Option<(ControlId, String, Rect)>,
    /// Pestañas vacías que aún no terminan de cargar `about:blank`. Una
    /// navegación hecha antes se perdería (la carga inicial la pisa), así que
    /// se guarda en `queued_navigation` y se hace al terminar esa carga.
    fresh_tabs: HashMap<ViewId, Instant>,
    queued_navigation: HashMap<ViewId, String>,
    hover: Option<Hover>,
    next_query: u64,
    /// Pestaña abierta por un enlace o `window.open` → la que la abrió. Al
    /// cerrarla (si estaba activa) se vuelve a la de origen.
    openers: HashMap<ViewId, ViewId>,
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
        engine.register_internal_resource(
            TOOLTIP_PATH,
            "text/html; charset=utf-8",
            TOOLTIP_HTML.as_bytes().to_vec(),
        );
        let tooltip_view = engine.create_privileged_view(
            &format!("{INTERNAL_ORIGIN}{TOOLTIP_PATH}"),
            Rect {
                x: 0,
                y: 0,
                width: (TOOLTIP_MAX_WIDTH_CSS * scale) as u32,
                height: (TOOLTIP_LINE_CSS * scale) as u32,
            },
        )?;
        engine.set_visible(tooltip_view, false);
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
            activations: HashMap::new(),
            blocked_popups: HashMap::new(),
            tooltip_view,
            tooltip: None,
            fresh_tabs: HashMap::new(),
            queued_navigation: HashMap::new(),
            hover: None,
            next_query: 0,
            openers: HashMap::new(),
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
            .find(|c| Some(c.view) == active && uses_overlay(&c.control))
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
        self.hide_tooltip();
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
        if url == NEW_TAB_URL {
            self.fresh_tabs.insert(view, Instant::now());
        }
        let id = self.tabs.add(view, &url);
        self.show_only_active();
        Ok(id)
    }

    /// Cierra una pestaña. Si era la última, abre una nueva vacía.
    pub fn close_tab(&mut self, id: TabId) -> Result<()> {
        let closing = self.tabs.tabs().iter().find(|t| t.id == id).map(|t| t.view);
        let was_active = closing.is_some() && closing == self.active_view();
        // Si la abrió otra pestaña que sigue abierta, se vuelve a ella.
        let back_to = closing
            .and_then(|v| self.openers.remove(&v))
            .filter(|_| was_active)
            .and_then(|o| self.tabs.tabs().iter().find(|t| t.view == o).map(|t| t.id));
        if let Some(view) = self.tabs.close(id) {
            self.openers.retain(|_, opener| *opener != view);
            if let Some(tab) = back_to {
                self.tabs.activate(tab);
            }
            self.engine.close_view(view);
            self.cursors.remove(&view);
            self.pending_titles.remove(&view);
            // El motor cancela los controles de la vista al cerrarla.
            self.controls.retain(|c| c.view != view);
            self.activations.remove(&view);
            self.blocked_popups.remove(&view);
            self.fresh_tabs.remove(&view);
            self.queued_navigation.remove(&view);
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
            if self.fresh_tabs.contains_key(&view) {
                self.queued_navigation.insert(view, url.clone());
                if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.url = url;
                    tab.loading = true;
                }
                self.dirty = true;
            } else {
                self.engine.navigate(view, &url)?;
            }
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
        // Un tooltip se quita al hacer clic, girar la rueda o escribir.
        if !matches!(event, InputEvent::MouseMove { .. }) {
            self.hide_tooltip();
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
            self.hover = None;
            return;
        };
        if event.position().is_some() {
            self.hovered = Some(view);
        }
        if matches!(event, InputEvent::MouseButton { pressed: true, .. }) && region != self.keyboard
        {
            self.set_keyboard(region);
        }
        let user_gesture = matches!(
            event,
            InputEvent::MouseButton { pressed: true, .. }
                | InputEvent::Key {
                    pressed: true,
                    repeat: false,
                    ..
                }
        );
        if user_gesture && region == KeyboardTarget::Content {
            self.activations.insert(view, Instant::now());
        }
        // Al mover el ratón se quita el tooltip de `title` y se vuelve a esperar.
        if let InputEvent::MouseMove { x, y } = event {
            if self.tooltip.as_ref().is_some_and(|t| t.0 == TITLE_TOOLTIP) {
                self.hide_tooltip();
            }
            self.hover = (region != KeyboardTarget::Overlay).then(|| Hover {
                since: Instant::now(),
                view,
                css: (
                    (x - rect.x as f32) / self.scale,
                    (y - rect.y as f32) / self.scale,
                ),
                query: None,
            });
        } else {
            self.hover = None;
        }
        let event = event.translated(rect.x as f32, rect.y as f32);
        self.engine.handle_input(view, event);
    }

    /// El tooltip que se ve ahora: texto y rectángulo en la ventana.
    pub fn shown_tooltip(&self) -> Option<(&str, Rect)> {
        self.tooltip.as_ref().map(|(_, t, r)| (t.as_str(), *r))
    }

    pub fn tooltip_view(&self) -> ViewId {
        self.tooltip_view
    }

    fn show_tooltip(&mut self, id: ControlId, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return self.hide_tooltip();
        }
        let pointer = self.pointer.unwrap_or((0.0, 0.0));
        let rect = tooltip_rect(&text, pointer, self.size, self.scale);
        let json = serde_json::to_string(&text).expect("texto serializable");
        self.engine.evaluate_script(
            self.tooltip_view,
            &format!("window.nexusTip && nexusTip.show({json})"),
        );
        self.engine.set_view_rect(self.tooltip_view, rect);
        self.engine.set_visible(self.tooltip_view, true);
        self.tooltip = Some((id, text, rect));
        self.dirty = true;
    }

    fn hide_tooltip(&mut self) {
        if self.tooltip.take().is_some() {
            self.engine.set_visible(self.tooltip_view, false);
            self.dirty = true;
        }
    }

    /// Ventanas emergentes que se le bloquearon a la pestaña de `view`.
    pub fn blocked_popups(&self, view: ViewId) -> u32 {
        self.blocked_popups.get(&view).copied().unwrap_or(0)
    }

    /// `target="_blank"` / `window.open`: pestaña nueva al lado, si hubo un
    /// clic o una tecla reciente en la página (y se gasta); si no, se bloquea.
    fn on_new_view_requested(&mut self, opener: ViewId, request: NewViewRequest) {
        let is_tab = self.tabs.tabs().iter().any(|t| t.view == opener);
        let activated = self
            .activations
            .get(&opener)
            .is_some_and(|t| t.elapsed() < POPUP_ACTIVATION);
        if !is_tab || !activated {
            self.engine.deny_requested_view(request);
            if is_tab {
                *self.blocked_popups.entry(opener).or_insert(0) += 1;
                eprintln!("[nexus] ventana emergente bloqueada (sin clic ni tecla del usuario)");
            }
            return;
        }
        self.activations.remove(&opener);
        match self
            .engine
            .open_requested_view(request, self.content_rect())
        {
            Ok(view) => {
                self.openers.insert(view, opener);
                self.tabs.add(view, NEW_TAB_URL);
                self.show_only_active();
                self.focus_content();
            }
            Err(e) => eprintln!("[nexus] no se pudo abrir la pestaña nueva: {e}"),
        }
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

    /// Con el ratón quieto `TOOLTIP_DELAY`, pregunta a la vista por el `title`.
    fn ask_title_tooltip(&mut self) {
        let Some(hover) = self.hover.as_mut() else {
            return;
        };
        if hover.query.is_some() || hover.since.elapsed() < TOOLTIP_DELAY || self.tooltip.is_some()
        {
            return;
        }
        self.next_query += 1;
        hover.query = Some(self.next_query);
        let (view, (x, y)) = (hover.view, hover.css);
        self.engine
            .query_text(view, &title_query_script(x, y), self.next_query);
    }

    /// Si `about:blank` no avisó a tiempo que terminó, navega igual.
    fn flush_fresh_tabs(&mut self) {
        let late: Vec<ViewId> = self
            .fresh_tabs
            .iter()
            .filter(|(_, t)| t.elapsed() >= FRESH_TAB_TIMEOUT)
            .map(|(v, _)| *v)
            .collect();
        for view in late {
            self.fresh_tabs.remove(&view);
            if let Some(url) = self.queued_navigation.remove(&view) {
                if let Err(e) = self.engine.navigate(view, &url) {
                    eprintln!("[nexus] no se pudo navegar: {e}");
                }
            }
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
                let title = tab.title.clone();
                if let Some(url) = history_url(&tab.url).filter(|_| !title.trim().is_empty()) {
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
                if let Some(saved) = history_url(&url) {
                    self.record(|h| h.record_visit(&saved));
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
                // La interacción del usuario es del documento: la página nueva no la hereda.
                self.activations.remove(&view);
                if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.loading = true;
                }
            }
            EngineEvent::LoadFinished { view } => {
                self.fresh_tabs.remove(&view);
                if let Some(url) = self.queued_navigation.remove(&view) {
                    if let Err(e) = self.engine.navigate(view, &url) {
                        eprintln!("[nexus] no se pudo navegar: {e}");
                    }
                } else if let Some(tab) = self.tabs.by_view_mut(view) {
                    tab.loading = false;
                }
            }
            EngineEvent::ControlShown {
                id,
                control: Control::Tooltip { text },
                ..
            } => self.show_tooltip(id, text),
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
            EngineEvent::TextResult { view, query, text } => {
                let current = self
                    .hover
                    .is_some_and(|h| h.view == view && h.query == Some(query));
                if let (true, Some(text)) = (current, text) {
                    self.show_tooltip(TITLE_TOOLTIP, text);
                }
            }
            EngineEvent::NewViewRequested { opener, request } => {
                self.on_new_view_requested(opener, request);
            }
            EngineEvent::ControlHidden { id, .. }
                if self.tooltip.as_ref().is_some_and(|t| t.0 == id) =>
            {
                self.hide_tooltip();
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
        self.flush_fresh_tabs();
        self.ask_title_tooltip();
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
        // Usuario y contraseña de la URL nunca se guardan.
        assert_eq!(
            history_url("https://ana:clave@sitio.com:8443/a?b=1#c").as_deref(),
            Some("https://sitio.com:8443/a?b=1#c")
        );
        assert_eq!(
            history_url("http://u@x.org").as_deref(),
            Some("http://x.org")
        );
        // Una @ en la ruta no es credencial.
        assert_eq!(
            history_url("https://x.org/@usuario").as_deref(),
            Some("https://x.org/@usuario")
        );
        assert_eq!(history_url("about:blank"), None);
    }
}
