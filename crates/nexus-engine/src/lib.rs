//! Abstracción del motor web (WebView/Chromium hoy, Servo como opción).
pub trait WebEngine {
    fn navigate(&mut self, url: &str) -> nexus_core::Result<()>;
    fn reload(&mut self);
    fn go_back(&mut self);
    fn go_forward(&mut self);
}
