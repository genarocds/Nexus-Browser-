use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use nexus_core::{NexusError, Result};
use nexus_engine::{EngineEvent, PixelSize, ViewId, WebEngine};
use servo::{
    EventLoopWaker, LoadStatus, RenderingContext, Servo, ServoBuilder, SoftwareRenderingContext,
    WebView, WebViewBuilder, WebViewDelegate,
};
use url::Url;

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
    next_id: u64,
}

impl ServoEngine {
    /// Crea el motor sobre un contexto de renderizado dado por el embebedor
    /// (ventana de escritorio, superficie de Android o software).
    pub fn new(
        rendering_context: Rc<dyn RenderingContext>,
        waker: Box<dyn EventLoopWaker>,
    ) -> Result<Self> {
        rendering_context
            .make_current()
            .map_err(|e| NexusError::Engine(format!("make_current: {e:?}")))?;
        let servo = ServoBuilder::default().event_loop_waker(waker).build();
        Ok(Self {
            servo,
            rendering_context,
            views: HashMap::new(),
            events: Rc::default(),
            next_id: 1,
        })
    }

    /// Motor sin ventana que dibuja en memoria (pruebas y capturas).
    pub fn new_headless(size: PixelSize, waker: Box<dyn EventLoopWaker>) -> Result<Self> {
        let ctx = SoftwareRenderingContext::new(dpi::PhysicalSize::new(size.width, size.height))
            .map_err(|e| NexusError::Engine(format!("SoftwareRenderingContext: {e:?}")))?;
        Self::new(Rc::new(ctx), waker)
    }

    pub fn rendering_context(&self) -> &Rc<dyn RenderingContext> {
        &self.rendering_context
    }

    /// Acceso a la vista de Servo para lo que el contrato aún no cubre
    /// (entrada de teclado/ratón, capturas). Solo para el embebedor.
    pub fn servo_view(&self, view: ViewId) -> Option<&WebView> {
        self.views.get(&view)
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

    fn spin(&mut self) {
        self.servo.spin_event_loop();
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
}
