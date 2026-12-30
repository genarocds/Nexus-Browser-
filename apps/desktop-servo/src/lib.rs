//! Núcleo del navegador: pestañas, interfaz, entrada e historial.
//!
//! Es genérico sobre `nexus_engine::WebEngine`, así que no depende de Servo ni
//! de la ventana. `main.rs` lo conecta a winit y a `ServoEngine`.
//!
//! La interfaz (barra de pestañas y de direcciones) es una página HTML que
//! Servo renderiza en una vista privilegiada aparte. Habla con este núcleo así:
//! - interfaz → núcleo: `fetch("/ipc?m=<json>")`, que llega como `EngineEvent::Message`;
//! - núcleo → interfaz: `nexus.update(<estado>)` con `evaluate_script`.

// `surfman` solo lo usa el binario (declare_surfman! en main.rs).
#[cfg(windows)]
use surfman as _;

use nexus_core::{normalize_input, Result, TabId};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use nexus_engine::{
    ClipboardAction, Cursor, EngineEvent, InputEvent, Modifiers, PixelSize, Rect, ViewId,
    WebEngine, INTERNAL_ORIGIN,
};
use nexus_storage::History;
use nexus_tabs::{Security, TabStrip};
use serde::{Deserialize, Serialize};

/// Página de la interfaz, servida en `INTERNAL_ORIGIN/chrome.html`.
pub const CHROME_HTML: &str = include_str!("../chrome/chrome.html");
pub const CHROME_PATH: &str = "/chrome.html";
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
        let chrome = engine
            .create_privileged_view(&format!("{INTERNAL_ORIGIN}{CHROME_PATH}"), chrome_rect)?;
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
        let target = match event.position() {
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
