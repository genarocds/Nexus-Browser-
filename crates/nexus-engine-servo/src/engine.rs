use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::str::FromStr;

use euclid::default::{Point2D, Rect as GlRect, Size2D};
use euclid::Scale;
use http::header::{HeaderValue, CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderMap, StatusCode};
use nexus_core::{NexusError, Result};
use nexus_engine::{
    ClipboardAction, Control, ControlId, ControlResponse, Cursor, EngineEvent, InputEvent,
    MenuAction, MenuItem, Modifiers, MouseButton, NewViewRequest, PixelSize, Rect, Rgb,
    SelectOption, ViewId, Waker, WebEngine, INTERNAL_HOST, IPC_PATH,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use servo::{
    DeviceIntRect, DevicePoint, EventLoopWaker, KeyboardEvent, LoadStatus, MouseButtonAction,
    MouseButtonEvent, MouseMoveEvent, OffscreenRenderingContext, RenderingContext, Servo,
    ServoBuilder, SoftwareRenderingContext, WebResourceLoad, WebResourceResponse, WebView,
    WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use url::Url;

/// Script que se inyecta en las páginas (no en la interfaz) para esquivar un
/// fallo de Servo 0.9: al pulsar un `<select>` sin foco, Servo abre la lista en
/// el `mousedown` y en seguida el evento `focus` la cierra
/// (`htmlselectelement.rs`, `handle_event`). Enfocarlo antes, en la fase de
/// captura, evita ese `focus` tardío.
pub const SELECT_FOCUS_FIX: &str = "addEventListener('mousedown', function (e) {\
  if (e.button !== 0 || !e.isTrusted) return;\
  var t = e.target, s = t && t.closest ? t.closest('select') : null;\
  if (s && !s.disabled && document.activeElement !== s) s.focus();\
}, true);";

/// Otro arreglo para Servo 0.9: al responder un `<input type=color>`, Servo
/// cambia su valor pero no dispara `input` ni `change` (el estándar lo pide), así
/// que la página no se entera. Este script recuerda el selector que se activó y
/// [`COLOR_EVENTS_FIX`] dispara los eventos después de responder.
pub const COLOR_TRACK_FIX: &str = "addEventListener('click', function (e) {\
  var t = e.target;\
  if (e.isTrusted && t && t.localName === 'input' && t.type === 'color')\
    window.__nexusColorInput = { el: t, value: t.value };\
}, true);";

/// Anclaje de scroll (Servo 0.9 no lo tiene: `overflow-anchor` solo existe en
/// Gecko). Sin él, cuando cargan fotos u otro contenido por encima de lo que se
/// está viendo, la página salta. Este script recuerda el elemento visible arriba
/// y, si algo cambia el alto de lo que hay encima, corrige el scroll para que ese
/// elemento se quede donde estaba, como hacen Chrome y Firefox.
pub const SCROLL_ANCHOR_FIX: &str = r#"(function () {
  if (window.__nexusAnchor) return;
  window.__nexusAnchor = true;
  var anchor = null, anchorTop = 0, ours = false, pending = false;
  function usable(e) {
    if (!e || e === document.documentElement || e === document.body) return false;
    var r = e.getBoundingClientRect();
    if (r.height <= 0 || r.height > innerHeight * 2) return false;
    // Una imagen que aún no llegó cambiará ella misma de alto: no sirve de ancla.
    return !(e.localName === 'img' && !e.complete);
  }
  function fixed(e) {
    for (; e && e.nodeType === 1; e = e.parentElement) {
      var p = getComputedStyle(e).position;
      if (p === 'fixed' || p === 'sticky') return true;
    }
    return false;
  }
  // Ancla: el primer elemento que empieza dentro de la pantalla (lo que se está
  // mirando); si no hay, uno que asome desde arriba.
  function pick() {
    anchor = null;
    if (scrollY < 1) return;
    var x = innerWidth / 2, fallback = null;
    for (var y = 4; y < innerHeight; y += 24) {
      // Debajo de cabeceras fijas: esas no se mueven con el scroll.
      var stack = document.elementsFromPoint ? document.elementsFromPoint(x, y)
                                             : [document.elementFromPoint(x, y)];
      var e = null;
      for (var i = 0; i < stack.length && !e; i++) if (!fixed(stack[i])) e = stack[i];
      while (e && !usable(e)) e = e.parentElement;
      if (!e) continue;
      if (e.getBoundingClientRect().top >= -1) { anchor = e; break; }
      if (!fallback) fallback = e;
    }
    anchor = anchor || fallback;
    if (anchor) anchorTop = anchor.getBoundingClientRect().top;
  }
  function fix() {
    pending = false;
    if (!anchor || !anchor.isConnected || scrollY < 1) return pick();
    var d = anchor.getBoundingClientRect().top - anchorTop;
    if (Math.abs(d) >= 1) { ours = true; scrollBy(0, d); }
    anchorTop = anchor.getBoundingClientRect().top;
  }
  function later() {
    if (!pending) { pending = true; requestAnimationFrame(fix); }
  }
  var picking = false;
  addEventListener('scroll', function () {
    if (ours) { ours = false; return; }
    // Como mucho una vez por cuadro: buscar el ancla consulta estilos.
    if (!picking) { picking = true; requestAnimationFrame(function () { picking = false; pick(); }); }
  }, true);
  // Lo que suele cambiar el alto: imágenes, vídeos e iframes que terminan de
  // cargar, y contenido nuevo en la página.
  // En `document`: los `load` de los elementos no llegan a `window` (lo dice el estándar).
  document.addEventListener('load', later, true);
  document.addEventListener('loadedmetadata', later, true);
  if (window.ResizeObserver) {
    var ro = new ResizeObserver(later);
    var watch = function () { if (document.body) ro.observe(document.body); };
    if (document.body) watch(); else addEventListener('DOMContentLoaded', watch);
  }
  if (window.MutationObserver) {
    new MutationObserver(later).observe(document, { childList: true, subtree: true });
  }
})();"#;

/// Se ejecuta en la página tras responder el selector de color.
pub const COLOR_EVENTS_FIX: &str = "(function () {\
  var s = window.__nexusColorInput; window.__nexusColorInput = null;\
  if (!s || s.el.value === s.value) return;\
  s.el.dispatchEvent(new Event('input', { bubbles: true }));\
  s.el.dispatchEvent(new Event('change', { bubbles: true }));\
})();";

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

/// Estado compartido entre el motor y los delegados de cada vista.
#[derive(Default)]
struct Shared {
    events: RefCell<Vec<EngineEvent>>,
    /// Recursos internos: ruta → (tipo MIME, contenido).
    resources: RefCell<HashMap<String, (String, Vec<u8>)>>,
    privileged: RefCell<HashSet<ViewId>>,
    /// Controles abiertos esperando respuesta. Servo responde solo (cancelar o
    /// el valor por defecto) cuando se sueltan, así que hay que guardarlos.
    controls: RefCell<Vec<OpenControl>>,
    next_control: Cell<u64>,
    /// Peticiones de vista nueva esperando decisión. Si se sueltan, Servo
    /// responde "no" (la página recibe `null` de `window.open`).
    new_views: RefCell<Vec<(NewViewRequest, servo::CreateNewWebViewRequest)>>,
    next_new_view: Cell<u64>,
}

struct OpenControl {
    id: ControlId,
    view: ViewId,
    servo_id: servo::EmbedderControlId,
    control: servo::EmbedderControl,
}

fn to_rect(p: servo::DeviceIntRect) -> Rect {
    Rect {
        x: p.min.x,
        y: p.min.y,
        width: p.width().max(0) as u32,
        height: p.height().max(0) as u32,
    }
}

fn to_menu_action(a: servo::ContextMenuAction) -> MenuAction {
    use servo::ContextMenuAction as A;
    match a {
        A::GoBack => MenuAction::GoBack,
        A::GoForward => MenuAction::GoForward,
        A::Reload => MenuAction::Reload,
        A::CopyLink => MenuAction::CopyLink,
        A::OpenLinkInNewWebView => MenuAction::OpenLinkInNewTab,
        A::CopyImageLink => MenuAction::CopyImageLink,
        A::OpenImageInNewView => MenuAction::OpenImageInNewTab,
        A::Cut => MenuAction::Cut,
        A::Copy => MenuAction::Copy,
        A::Paste => MenuAction::Paste,
        A::SelectAll => MenuAction::SelectAll,
    }
}

fn from_menu_action(a: MenuAction) -> servo::ContextMenuAction {
    use servo::ContextMenuAction as A;
    match a {
        MenuAction::GoBack => A::GoBack,
        MenuAction::GoForward => A::GoForward,
        MenuAction::Reload => A::Reload,
        MenuAction::CopyLink => A::CopyLink,
        MenuAction::OpenLinkInNewTab => A::OpenLinkInNewWebView,
        MenuAction::CopyImageLink => A::CopyImageLink,
        MenuAction::OpenImageInNewTab => A::OpenImageInNewView,
        MenuAction::Cut => A::Cut,
        MenuAction::Copy => A::Copy,
        MenuAction::Paste => A::Paste,
        MenuAction::SelectAll => A::SelectAll,
    }
}

/// Traduce un control de Servo al tipo neutral. `None` para los que Nexus aún
/// no dibuja (IME): al soltarlos, Servo responde solo con el valor por defecto.
fn to_control(control: &servo::EmbedderControl) -> Option<Control> {
    use servo::{EmbedderControl as E, SelectElementOptionOrOptgroup as O, SimpleDialog as D};
    Some(match control {
        E::SimpleDialog(D::Alert(d)) => Control::Alert {
            message: d.message().to_string(),
        },
        E::SimpleDialog(D::Confirm(d)) => Control::Confirm {
            message: d.message().to_string(),
        },
        E::SimpleDialog(D::Prompt(d)) => Control::Prompt {
            message: d.message().to_string(),
            default: d.current_value().to_string(),
        },
        E::SelectElement(s) => {
            let option = |o: &servo::SelectElementOption, group: Option<&str>| SelectOption {
                id: o.id,
                label: o.label.clone(),
                disabled: o.is_disabled,
                group: group.map(str::to_string),
            };
            let mut options = Vec::new();
            for item in s.options() {
                match item {
                    O::Option(o) => options.push(option(o, None)),
                    O::Optgroup { label, options: os } => {
                        options.extend(os.iter().map(|o| option(o, Some(label))));
                    }
                }
            }
            Control::Select {
                rect: to_rect(s.position()),
                options,
                selected: s.selected_options(),
                multiple: s.allow_select_multiple(),
            }
        }
        E::ContextMenu(m) => Control::ContextMenu {
            rect: to_rect(m.position()),
            items: m
                .items()
                .iter()
                .map(|i| match i {
                    servo::ContextMenuItem::Item {
                        action, enabled, ..
                    } => MenuItem::Action {
                        action: to_menu_action(*action),
                        enabled: *enabled,
                    },
                    servo::ContextMenuItem::Separator => MenuItem::Separator,
                })
                .collect(),
            link_url: m.element_info().link_url.as_ref().map(|u| u.to_string()),
            image_url: m.element_info().image_url.as_ref().map(|u| u.to_string()),
        },
        E::ColorPicker(c) => Control::ColorPicker {
            rect: to_rect(c.position()),
            current: c.current_color().map(|c| Rgb {
                r: c.red,
                g: c.green,
                b: c.blue,
            }),
        },
        E::Tooltip(t) => Control::Tooltip {
            text: t.text.clone(),
        },
        E::FilePicker(f) => Control::FilePicker {
            multiple: f.allow_select_multiple(),
            directory: f.select_directory(),
            extensions: f
                .filter_patterns()
                .iter()
                .map(|p| p.0.clone())
                .filter(|e| !e.is_empty())
                .collect(),
        },
        _ => return None,
    })
}

/// Entrega la respuesta a Servo (consume el control).
fn answer(control: servo::EmbedderControl, response: ControlResponse) {
    use servo::{EmbedderControl as E, SimpleDialog as D};
    match (control, response) {
        (E::SimpleDialog(D::Prompt(mut d)), ControlResponse::Text(t)) => {
            d.set_current_value(&t);
            d.confirm();
        }
        (E::SimpleDialog(d), ControlResponse::Cancel) => d.dismiss(),
        (E::SimpleDialog(d), _) => d.confirm(),
        (E::SelectElement(mut s), ControlResponse::Select(ids)) => {
            s.select(ids);
            s.submit();
        }
        // Cancelar un <select>: se queda la opción que tenía.
        (E::SelectElement(s), _) => s.submit(),
        (E::ContextMenu(m), ControlResponse::Menu(a)) => m.select(from_menu_action(a)),
        (E::ContextMenu(m), _) => m.dismiss(),
        (E::ColorPicker(mut c), ControlResponse::Color(rgb)) => {
            c.select(Some(servo::RgbColor {
                red: rgb.r,
                green: rgb.g,
                blue: rgb.b,
            }));
            c.submit();
        }
        // Cancelar el color: se queda el que tenía.
        (E::ColorPicker(c), _) => c.submit(),
        (E::FilePicker(mut f), ControlResponse::Files(paths)) if !paths.is_empty() => {
            f.select(&paths);
            f.submit();
        }
        // Cancelar archivos: los que ya había se quedan.
        (E::FilePicker(f), _) => f.dismiss(),
        _ => {}
    }
}

/// Recoge los avisos de Servo y los traduce a eventos de Nexus.
struct Delegate {
    view: ViewId,
    shared: Rc<Shared>,
}

impl Delegate {
    fn push(&self, event: EngineEvent) {
        self.shared.events.borrow_mut().push(event);
    }

    /// Responde las peticiones a `INTERNAL_HOST`. Solo las vistas
    /// privilegiadas pueden usarlas; al resto se les cancela la carga.
    fn serve_internal(&self, load: WebResourceLoad, url: Url) {
        let respond = |load: WebResourceLoad, status: StatusCode, mime: &str, body: Vec<u8>| {
            let mut headers = HeaderMap::new();
            if let Ok(v) = HeaderValue::from_str(mime) {
                headers.insert(CONTENT_TYPE, v);
            }
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            let response = WebResourceResponse::new(url.clone())
                .headers(headers)
                .status_code(status);
            let mut intercepted = load.intercept(response);
            if !body.is_empty() {
                intercepted.send_body_data(body);
            }
            intercepted.finish();
        };

        if !self.shared.privileged.borrow().contains(&self.view) {
            respond(load, StatusCode::FORBIDDEN, "text/plain", Vec::new());
            return;
        }
        if url.path() == IPC_PATH {
            // Además de venir de una vista privilegiada, el documento que manda el
            // mensaje tiene que ser de nexus.internal (defensa en profundidad).
            let from_internal = load
                .request()
                .referrer_url
                .as_ref()
                .is_some_and(|r| is_internal(r.as_url()));
            if !from_internal {
                respond(load, StatusCode::FORBIDDEN, "text/plain", Vec::new());
                return;
            }
            if let Some((_, m)) = url.query_pairs().find(|(k, _)| k == "m") {
                self.push(EngineEvent::Message {
                    view: self.view,
                    message: m.into_owned(),
                });
            }
            respond(load, StatusCode::NO_CONTENT, "text/plain", Vec::new());
            return;
        }
        let found = self.shared.resources.borrow().get(url.path()).cloned();
        match found {
            Some((mime, body)) => respond(load, StatusCode::OK, &mime, body),
            None => respond(load, StatusCode::NOT_FOUND, "text/plain", b"404".to_vec()),
        }
    }
}

/// `https://nexus.internal/...`
fn is_internal(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str() == Some(INTERNAL_HOST)
}

impl WebViewDelegate for Delegate {
    fn request_navigation(&self, webview: WebView, request: servo::NavigationRequest) {
        // Solo llegan aquí las navegaciones que inicia una página (enlaces,
        // location, formularios), no las de la barra de direcciones.
        let privileged = self.shared.privileged.borrow().contains(&self.view);
        let from_web = webview
            .url()
            .is_some_and(|u| matches!(u.scheme(), "http" | "https"));
        let deny = if privileged {
            // La interfaz y las vistas de diálogos nunca salen de nexus.internal: una
            // página externa en una vista privilegiada heredaría el canal IPC.
            !is_internal(&request.url)
        } else {
            // Una web no puede llevar a archivos locales ni a la interfaz.
            (from_web && request.url.scheme() == "file") || is_internal(&request.url)
        };
        if deny {
            eprintln!("[nexus] navegación bloqueada: {}", request.url);
            request.deny();
        } else {
            request.allow();
        }
    }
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
        // Pinta en el contexto de esta vista; `present` lo compone en la ventana.
        webview.paint();
        self.push(EngineEvent::FrameReady { view: self.view });
    }
    fn notify_cursor_changed(&self, _: WebView, cursor: servo::Cursor) {
        self.push(EngineEvent::CursorChanged {
            view: self.view,
            cursor: to_cursor(cursor),
        });
    }
    fn request_create_new(&self, _: WebView, request: servo::CreateNewWebViewRequest) {
        // La interfaz y la vista de diálogos no abren ventanas.
        if self.shared.privileged.borrow().contains(&self.view) {
            return;
        }
        let id = NewViewRequest(self.shared.next_new_view.get());
        self.shared.next_new_view.set(id.0 + 1);
        self.shared.new_views.borrow_mut().push((id, request));
        self.push(EngineEvent::NewViewRequested {
            opener: self.view,
            request: id,
        });
    }
    fn show_embedder_control(&self, _: WebView, control: servo::EmbedderControl) {
        let Some(info) = to_control(&control) else {
            return;
        };
        let id = ControlId(self.shared.next_control.get());
        self.shared.next_control.set(id.0 + 1);
        self.shared.controls.borrow_mut().push(OpenControl {
            id,
            view: self.view,
            servo_id: control.id(),
            control,
        });
        self.push(EngineEvent::ControlShown {
            view: self.view,
            id,
            control: info,
        });
    }
    fn hide_embedder_control(&self, _: WebView, servo_id: servo::EmbedderControlId) {
        let removed = {
            let mut controls = self.shared.controls.borrow_mut();
            let pos = controls.iter().position(|c| c.servo_id == servo_id);
            pos.map(|i| controls.remove(i))
        };
        if let Some(c) = removed {
            self.push(EngineEvent::ControlHidden {
                view: c.view,
                id: c.id,
            });
            // Al soltarlo, Servo recibe la respuesta por defecto (ya no la espera).
        }
    }
    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        let url = load.request().url.as_url().clone();
        if url.host_str() == Some(INTERNAL_HOST) {
            self.serve_internal(load, url);
        }
        // Si no se intercepta, Servo sigue con la carga normal al soltar `load`.
    }
}

/// Dónde dibuja el motor.
enum Surface {
    /// Ventana real con OpenGL: cada vista dibuja en su propio contexto fuera
    /// de pantalla y `present` las copia a la ventana en su rectángulo.
    Window(Rc<WindowRenderingContext>),
    /// Sin ventana (pruebas): todas las vistas comparten un contexto en memoria.
    Software(Rc<SoftwareRenderingContext>),
}

/// De dónde sale una vista nueva.
enum Source {
    Url(Url),
    /// Pedida por una página (`window.open`, `target="_blank"`).
    Request(servo::CreateNewWebViewRequest),
}

struct View {
    webview: WebView,
    offscreen: Option<Rc<OffscreenRenderingContext>>,
    rect: Rect,
    visible: bool,
}

/// Una instancia de Servo con sus vistas. Solo puede haber una por proceso
/// (Servo guarda sus opciones en un singleton) y vive en el hilo principal.
pub struct ServoEngine {
    servo: Servo,
    surface: Surface,
    /// Ordenadas por id: se componen en orden de creación.
    views: BTreeMap<ViewId, View>,
    shared: Rc<Shared>,
    scale: f32,
    next_id: u64,
    /// Scripts de usuario de las páginas normales (ver [`SELECT_FOCUS_FIX`]).
    page_content: Rc<servo::UserContentManager>,
}

fn physical(size: PixelSize) -> dpi::PhysicalSize<u32> {
    dpi::PhysicalSize::new(size.width.max(1), size.height.max(1))
}

impl ServoEngine {
    fn new(surface: Surface, waker: Box<dyn Waker>) -> Result<Self> {
        // Servo usa rustls para HTTPS y necesita un proveedor criptográfico.
        // Si ya hay uno instalado, `install_default` falla y no pasa nada.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let made_current = match &surface {
            Surface::Window(c) => c.make_current(),
            Surface::Software(c) => c.make_current(),
        };
        made_current.map_err(|e| NexusError::Engine(format!("make_current: {e:?}")))?;
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(ServoWaker(waker)))
            .build();
        let page_content = Rc::new(servo::UserContentManager::new(&servo));
        for fix in [SELECT_FOCUS_FIX, COLOR_TRACK_FIX, SCROLL_ANCHOR_FIX] {
            page_content.add_script(Rc::new(servo::UserScript::new(fix.to_string(), None)));
        }
        Ok(Self {
            page_content,
            servo,
            surface,
            views: BTreeMap::new(),
            shared: Rc::default(),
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
            physical(size),
        )
        .map_err(|e| err(&e))?;
        let mut engine = Self::new(Surface::Window(Rc::new(ctx)), waker)?;
        engine.scale = scale;
        Ok(engine)
    }

    /// Motor sin ventana que dibuja en memoria (pruebas y capturas).
    pub fn new_headless(size: PixelSize, waker: Box<dyn Waker>) -> Result<Self> {
        let ctx = SoftwareRenderingContext::new(physical(size))
            .map_err(|e| NexusError::Engine(format!("SoftwareRenderingContext: {e:?}")))?;
        Self::new(Surface::Software(Rc::new(ctx)), waker)
    }

    /// Acceso a la vista de Servo para pruebas de este crate.
    pub fn servo_view(&self, view: ViewId) -> Option<&WebView> {
        self.views.get(&view).map(|v| &v.webview)
    }

    /// Guarda una captura PNG de una vista. `done` se llama cuando termina
    /// (hay que seguir llamando a `spin` mientras tanto).
    pub fn save_screenshot(
        &self,
        view: ViewId,
        path: PathBuf,
        done: impl FnOnce(Result<()>) + 'static,
    ) -> Result<()> {
        self.view(view)?.webview.take_screenshot(None, move |shot| {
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

    /// Compone todas las vistas visibles y guarda la ventana completa en PNG.
    /// Solo con ventana (en modo sin ventana no hay composición).
    pub fn capture_window(&mut self, path: &std::path::Path) -> Result<()> {
        let Surface::Window(window) = &self.surface else {
            return Err(NexusError::Engine("captura de ventana sin ventana".into()));
        };
        let window = window.clone();
        self.composite(&window);
        let size = window.size();
        let rect = DeviceIntRect::from_size(servo::DeviceIntSize::new(
            size.width as i32,
            size.height as i32,
        ));
        let image = window
            .read_to_image(rect)
            .ok_or_else(|| NexusError::Engine("no se pudo leer la ventana".into()))?;
        window.present();
        image
            .save(path)
            .map_err(|e| NexusError::Engine(format!("guardar captura: {e}")))
    }

    fn view(&self, view: ViewId) -> Result<&View> {
        self.views
            .get(&view)
            .ok_or_else(|| NexusError::Engine(format!("vista inexistente: {view:?}")))
    }

    fn add_view(&mut self, url: &str, rect: Rect, privileged: bool) -> Result<ViewId> {
        let url = Url::parse(url).map_err(|_| NexusError::InvalidUrl(url.to_string()))?;
        self.build_view(Source::Url(url), rect, privileged)
    }

    fn build_view(&mut self, source: Source, rect: Rect, privileged: bool) -> Result<ViewId> {
        let id = ViewId(self.next_id);
        self.next_id += 1;
        if privileged {
            self.shared.privileged.borrow_mut().insert(id);
        }
        let delegate = Rc::new(Delegate {
            view: id,
            shared: self.shared.clone(),
        });
        let (ctx, offscreen): (Rc<dyn RenderingContext>, _) = match &self.surface {
            Surface::Window(w) => {
                let off = Rc::new(w.offscreen_context(physical(rect.size())));
                (off.clone(), Some(off))
            }
            // Sin ventana, cada vista tiene su propio contexto, como con ventana.
            // Si compartieran uno, redimensionar una vista (la de un diálogo)
            // cambiaría el tamaño de todas.
            Surface::Software(_) => {
                let ctx = SoftwareRenderingContext::new(physical(rect.size()))
                    .map_err(|e| NexusError::Engine(format!("SoftwareRenderingContext: {e:?}")))?;
                (Rc::new(ctx) as Rc<dyn RenderingContext>, None)
            }
        };
        let mut builder = match source {
            Source::Url(url) => WebViewBuilder::new(&self.servo, ctx).url(url),
            // La vista nueva queda unida a su página de origen (window.opener).
            Source::Request(request) => request.builder(ctx),
        };
        if !privileged {
            builder = builder.user_content_manager(self.page_content.clone());
        }
        let webview = builder
            .hidpi_scale_factor(Scale::new(self.scale))
            .delegate(delegate)
            .build();
        webview.resize(physical(rect.size()));
        self.views.insert(
            id,
            View {
                webview,
                offscreen,
                rect,
                visible: true,
            },
        );
        Ok(id)
    }

    /// Copia cada vista visible (su contexto fuera de pantalla) a su
    /// rectángulo en la ventana. OpenGL cuenta `y` desde abajo.
    fn composite(&self, window: &WindowRenderingContext) {
        window.prepare_for_rendering();
        let gl = window.glow_gl_api();
        let window_height = window.size().height as i32;
        // Primero las páginas y al final las vistas privilegiadas (la interfaz),
        // para que su panel de sugerencias quede encima del contenido.
        let privileged = self.shared.privileged.borrow();
        let mut order: Vec<(&ViewId, &View)> =
            self.views.iter().filter(|(_, v)| v.visible).collect();
        order.sort_by_key(|(id, _)| privileged.contains(id));
        for (_, view) in order {
            let Some(blit) = view
                .offscreen
                .as_ref()
                .and_then(|o| o.render_to_parent_callback())
            else {
                continue;
            };
            let r = view.rect;
            let target = GlRect::new(
                Point2D::new(r.x, window_height - r.y - r.height as i32),
                Size2D::new(r.width as i32, r.height as i32),
            );
            blit(&gl, target);
        }
    }
}

/// Píxeles por "línea" de rueda. Es el valor del ejemplo oficial de Servo
/// (`examples/winit_minimal.rs`): Servo espera los deltas de línea ya en píxeles.
pub const WHEEL_LINE_HEIGHT: f64 = 76.0;

/// Deltas de rueda tal como los espera Servo.
fn wheel_delta(dx: f64, dy: f64, lines: bool) -> (f64, f64, WheelMode) {
    if lines {
        (
            dx * WHEEL_LINE_HEIGHT,
            dy * WHEEL_LINE_HEIGHT,
            WheelMode::DeltaLine,
        )
    } else {
        (dx, dy, WheelMode::DeltaPixel)
    }
}

fn to_cursor(c: servo::Cursor) -> Cursor {
    use servo::Cursor as S;
    match c {
        S::None => Cursor::None,
        S::Default => Cursor::Default,
        S::Pointer => Cursor::Pointer,
        S::ContextMenu => Cursor::ContextMenu,
        S::Help => Cursor::Help,
        S::Progress => Cursor::Progress,
        S::Wait => Cursor::Wait,
        S::Cell => Cursor::Cell,
        S::Crosshair => Cursor::Crosshair,
        S::Text => Cursor::Text,
        S::VerticalText => Cursor::VerticalText,
        S::Alias => Cursor::Alias,
        S::Copy => Cursor::Copy,
        S::Move => Cursor::Move,
        S::NoDrop => Cursor::NoDrop,
        S::NotAllowed => Cursor::NotAllowed,
        S::Grab => Cursor::Grab,
        S::Grabbing => Cursor::Grabbing,
        S::EResize => Cursor::EResize,
        S::NResize => Cursor::NResize,
        S::NeResize => Cursor::NeResize,
        S::NwResize => Cursor::NwResize,
        S::SResize => Cursor::SResize,
        S::SeResize => Cursor::SeResize,
        S::SwResize => Cursor::SwResize,
        S::WResize => Cursor::WResize,
        S::EwResize => Cursor::EwResize,
        S::NsResize => Cursor::NsResize,
        S::NeswResize => Cursor::NeswResize,
        S::NwseResize => Cursor::NwseResize,
        S::ColResize => Cursor::ColResize,
        S::RowResize => Cursor::RowResize,
        S::AllScroll => Cursor::AllScroll,
        S::ZoomIn => Cursor::ZoomIn,
        S::ZoomOut => Cursor::ZoomOut,
    }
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
            let (x_delta, y_delta, mode) = wheel_delta(dx, dy, lines);
            let delta = WheelDelta {
                x: x_delta,
                y: y_delta,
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
        InputEvent::Clipboard(action) => servo::InputEvent::EditingAction(match action {
            ClipboardAction::Copy => servo::ClipboardAction::Copy,
            ClipboardAction::Cut => servo::ClipboardAction::Cut,
            ClipboardAction::Paste => servo::ClipboardAction::Paste,
        }),
    }
}

impl WebEngine for ServoEngine {
    fn create_view(&mut self, url: &str, rect: Rect) -> Result<ViewId> {
        self.add_view(url, rect, false)
    }

    fn create_privileged_view(&mut self, url: &str, rect: Rect) -> Result<ViewId> {
        self.add_view(url, rect, true)
    }

    fn close_view(&mut self, view: ViewId) {
        // Servo cierra la vista cuando se suelta el último `WebView`.
        self.views.remove(&view);
        self.shared.privileged.borrow_mut().remove(&view);
        // Los controles abiertos de la vista se cancelan al soltarlos.
        self.shared.controls.borrow_mut().retain(|c| c.view != view);
    }

    fn register_internal_resource(&mut self, path: &str, mime: &str, body: Vec<u8>) {
        self.shared
            .resources
            .borrow_mut()
            .insert(path.to_string(), (mime.to_string(), body));
    }

    fn navigate(&mut self, view: ViewId, url: &str) -> Result<()> {
        let url = Url::parse(url).map_err(|_| NexusError::InvalidUrl(url.to_string()))?;
        if self.shared.privileged.borrow().contains(&view) && !is_internal(&url) {
            return Err(NexusError::Engine(format!(
                "una vista privilegiada no puede ir a {url}"
            )));
        }
        self.view(view)?.webview.load(url);
        Ok(())
    }

    fn go_back(&mut self, view: ViewId) {
        if let Some(v) = self.views.get(&view).filter(|v| v.webview.can_go_back()) {
            v.webview.go_back(1);
        }
    }

    fn go_forward(&mut self, view: ViewId) {
        if let Some(v) = self.views.get(&view).filter(|v| v.webview.can_go_forward()) {
            v.webview.go_forward(1);
        }
    }

    fn reload(&mut self, view: ViewId) {
        if let Some(v) = self.views.get(&view) {
            v.webview.reload();
        }
    }

    fn can_go_back(&self, view: ViewId) -> bool {
        self.views
            .get(&view)
            .is_some_and(|v| v.webview.can_go_back())
    }

    fn can_go_forward(&self, view: ViewId) -> bool {
        self.views
            .get(&view)
            .is_some_and(|v| v.webview.can_go_forward())
    }

    fn page_title(&self, view: ViewId) -> Option<String> {
        self.views.get(&view).and_then(|v| v.webview.page_title())
    }

    fn evaluate_script(&mut self, view: ViewId, script: &str) {
        if let Some(v) = self.views.get(&view) {
            v.webview.evaluate_javascript(script, |_| {});
        }
    }

    fn query_text(&mut self, view: ViewId, script: &str, query: u64) {
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let shared = self.shared.clone();
        v.webview.evaluate_javascript(script, move |result| {
            let text = match result {
                Ok(servo::JSValue::String(s)) => Some(s),
                _ => None,
            };
            shared
                .events
                .borrow_mut()
                .push(EngineEvent::TextResult { view, query, text });
        });
    }

    fn resize_surface(&mut self, size: PixelSize) {
        match &self.surface {
            Surface::Window(c) => c.resize(physical(size)),
            Surface::Software(c) => c.resize(physical(size)),
        }
    }

    fn set_view_rect(&mut self, view: ViewId, rect: Rect) {
        if let Some(v) = self.views.get_mut(&view) {
            let size_changed = v.rect.size() != rect.size();
            v.rect = rect;
            if size_changed {
                // Solo `webview.resize`: Servo redimensiona él mismo el contexto de la
                // vista. Si lo redimensionáramos antes, Servo vería el tamaño ya
                // cambiado, no actualizaría el viewport y la parte nueva quedaría
                // sin pintar (painter.rs, `resize_rendering_context`).
                v.webview.resize(physical(rect.size()));
            }
        }
    }

    fn view_rect(&self, view: ViewId) -> Option<Rect> {
        self.views.get(&view).map(|v| v.rect)
    }

    fn set_visible(&mut self, view: ViewId, visible: bool) {
        if let Some(v) = self.views.get_mut(&view) {
            if v.visible != visible {
                v.visible = visible;
                if visible {
                    v.webview.show();
                } else {
                    v.webview.hide();
                }
            }
        }
    }

    fn set_focus(&mut self, view: ViewId, focused: bool) {
        if let Some(v) = self.views.get(&view) {
            v.webview.set_focused(focused);
        }
    }

    fn set_scale_factor(&mut self, scale: f32) {
        self.scale = scale;
        for v in self.views.values() {
            v.webview.set_hidpi_scale_factor(Scale::new(scale));
        }
    }

    fn handle_input(&mut self, view: ViewId, event: InputEvent) {
        if let Some(v) = self.views.get(&view) {
            v.webview.notify_input_event(to_servo_input(event));
        }
    }

    fn respond_control(&mut self, id: ControlId, response: ControlResponse) {
        let open = {
            let mut controls = self.shared.controls.borrow_mut();
            let pos = controls.iter().position(|c| c.id == id);
            pos.map(|i| controls.remove(i))
        };
        if let Some(open) = open {
            let is_color = matches!(open.control, servo::EmbedderControl::ColorPicker(_));
            answer(open.control, response);
            if is_color {
                // Va después de la respuesta por el mismo camino, así que ya ve el valor nuevo.
                self.evaluate_script(open.view, COLOR_EVENTS_FIX);
            }
        }
    }

    fn open_requested_view(&mut self, request: NewViewRequest, rect: Rect) -> Result<ViewId> {
        let found = {
            let mut pending = self.shared.new_views.borrow_mut();
            let pos = pending.iter().position(|(id, _)| *id == request);
            pos.map(|i| pending.remove(i).1)
        };
        let servo_request = found.ok_or_else(|| {
            NexusError::Engine(format!("petición de vista inexistente: {request:?}"))
        })?;
        self.build_view(Source::Request(servo_request), rect, false)
    }

    fn deny_requested_view(&mut self, request: NewViewRequest) {
        // Al soltarla, Servo responde que no.
        self.shared
            .new_views
            .borrow_mut()
            .retain(|(id, _)| *id != request);
    }

    fn present(&mut self) {
        match &self.surface {
            Surface::Window(w) => {
                let w = w.clone();
                self.composite(&w);
                w.present();
            }
            Surface::Software(s) => s.present(),
        }
    }

    fn spin(&mut self) {
        self.servo.spin_event_loop();
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut *self.shared.events.borrow_mut())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_rueda_por_lineas_se_convierte_a_pixeles() {
        let (dx, dy, mode) = wheel_delta(0.0, -1.0, true);
        assert_eq!((dx, dy), (0.0, -WHEEL_LINE_HEIGHT));
        assert!(matches!(mode, WheelMode::DeltaLine));
        let (_, dy, mode) = wheel_delta(0.0, -12.5, false);
        assert_eq!(dy, -12.5);
        assert!(matches!(mode, WheelMode::DeltaPixel));
    }
}
