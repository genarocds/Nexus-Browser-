//! Nexus Browser — ventana de escritorio.
//! Una ventana con dos webviews: "toolbar" (barra local) y "content" (la web).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use nexus_storage::{History, HistoryEntry};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{
    webview::WebviewBuilder, window::WindowBuilder, AppHandle, Emitter, LogicalPosition,
    LogicalSize, Manager, State, Url, Webview, WebviewUrl, WindowEvent,
};

const BAR_HEIGHT: f64 = 48.0;
const PANEL_HEIGHT: f64 = 420.0;
const HOME: &str = "https://duckduckgo.com";
const SEARCH_LIMIT: usize = 8;

/// Corre en cada página: cuando termina de cargar, entrega su título y texto
/// visible al historial. Solo funciona en el marco principal.
const INDEX_SCRIPT: &str = r#"
(function () {
  if (window.top !== window) return;
  function send() {
    try {
      var text = (document.body && document.body.innerText) || '';
      window.__TAURI_INTERNALS__.invoke('index_page', {
        title: document.title || '',
        text: text.slice(0, 20000)
      }).catch(function () {});
    } catch (e) {}
  }
  if (document.readyState === 'complete') setTimeout(send, 800);
  else window.addEventListener('load', function () { setTimeout(send, 800); });
})();
"#;

struct AppState {
    history: Mutex<History>,
    panel_open: AtomicBool,
}

fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Convierte lo que escribe el usuario en una URL: dirección o búsqueda.
fn normalize(input: &str) -> Url {
    let s = input.trim();
    if let Ok(u) = Url::parse(s) {
        if is_web(&u) {
            return u;
        }
    }
    if !s.contains(' ') && (s.contains('.') || s.starts_with("localhost")) {
        if let Ok(u) = Url::parse(&format!("https://{s}")) {
            return u;
        }
    }
    let mut u = Url::parse("https://duckduckgo.com/").unwrap();
    u.query_pairs_mut().append_pair("q", s);
    u
}

/// Acomoda la barra y el contenido según el tamaño de la ventana
/// y si el panel del historial está abierto.
fn layout(app: &AppHandle) -> tauri::Result<()> {
    let (Some(window), Some(toolbar), Some(content)) = (
        app.get_window("main"),
        app.get_webview("toolbar"),
        app.get_webview("content"),
    ) else {
        return Ok(());
    };
    let open = app.state::<AppState>().panel_open.load(Ordering::Relaxed);
    let s = window
        .inner_size()?
        .to_logical::<f64>(window.scale_factor()?);
    let top = if open { PANEL_HEIGHT } else { BAR_HEIGHT }.min(s.height);
    toolbar.set_size(LogicalSize::new(s.width, top))?;
    content.set_position(LogicalPosition::new(0.0, top))?;
    content.set_size(LogicalSize::new(s.width, (s.height - top).max(0.0)))?;
    Ok(())
}

#[tauri::command]
fn navigate(app: AppHandle, input: String) -> Result<String, String> {
    let url = normalize(&input);
    let content = app
        .get_webview("content")
        .ok_or("sin webview de contenido")?;
    content.navigate(url.clone()).map_err(|e| e.to_string())?;
    Ok(url.to_string())
}

#[tauri::command]
fn history(app: AppHandle, action: String) -> Result<(), String> {
    let content = app
        .get_webview("content")
        .ok_or("sin webview de contenido")?;
    let js = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => return Err(format!("acción desconocida: {action}")),
    };
    content.eval(js).map_err(|e| e.to_string())
}

#[tauri::command]
fn search_history(state: State<AppState>, query: String) -> Result<Vec<HistoryEntry>, String> {
    let h = state.history.lock().map_err(|e| e.to_string())?;
    h.search(&query, SEARCH_LIMIT).map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_history(state: State<AppState>) -> Result<(), String> {
    let h = state.history.lock().map_err(|e| e.to_string())?;
    h.clear().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_panel(app: AppHandle, state: State<AppState>, open: bool) -> Result<(), String> {
    state.panel_open.store(open, Ordering::Relaxed);
    layout(&app).map_err(|e| e.to_string())
}

/// Llamado por la propia página. La URL se toma del webview, no de la página,
/// así un sitio solo puede escribir el texto de su propia dirección.
#[tauri::command]
fn index_page(
    webview: Webview,
    state: State<AppState>,
    title: String,
    text: String,
) -> Result<(), String> {
    if webview.label() != "content" {
        return Err("no permitido".into());
    }
    let url = webview.url().map_err(|e| e.to_string())?;
    if !is_web(&url) {
        return Ok(());
    }
    let title: String = title.chars().take(300).collect();
    let h = state.history.lock().map_err(|e| e.to_string())?;
    h.update_content(url.as_str(), &title, &text)
        .map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            navigate,
            history,
            search_history,
            clear_history,
            set_panel,
            index_page
        ])
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            app.manage(AppState {
                history: Mutex::new(History::open(data_dir.join("history.db"))?),
                panel_open: AtomicBool::new(false),
            });

            let window = WindowBuilder::new(app, "main")
                .title("Nexus Browser")
                .inner_size(1200.0, 800.0)
                .min_inner_size(500.0, 300.0)
                .build()?;
            let size = window
                .inner_size()?
                .to_logical::<f64>(window.scale_factor()?);

            window.add_child(
                WebviewBuilder::new("toolbar", WebviewUrl::App("index.html".into())),
                LogicalPosition::new(0.0, 0.0),
                LogicalSize::new(size.width, BAR_HEIGHT),
            )?;

            let handle = app.handle().clone();
            window.add_child(
                WebviewBuilder::new("content", WebviewUrl::External(HOME.parse()?))
                    .initialization_script(INDEX_SCRIPT)
                    .on_navigation(move |url| {
                        if is_web(url) {
                            if let Ok(h) = handle.state::<AppState>().history.lock() {
                                let _ = h.record_visit(url.as_str());
                            }
                        }
                        let _ = handle.emit_to("toolbar", "url-changed", url.to_string());
                        true
                    }),
                LogicalPosition::new(0.0, BAR_HEIGHT),
                LogicalSize::new(size.width, (size.height - BAR_HEIGHT).max(0.0)),
            )?;

            let handle = app.handle().clone();
            window.on_window_event(move |event| {
                if let WindowEvent::Resized(_) = event {
                    let _ = layout(&handle);
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error al iniciar Nexus Browser");
}

#[cfg(test)]
mod tests {
    use super::normalize;
    #[test]
    fn urls_y_busquedas() {
        assert_eq!(
            normalize("https://rust-lang.org").as_str(),
            "https://rust-lang.org/"
        );
        assert_eq!(normalize("github.com").as_str(), "https://github.com/");
        assert!(normalize("hola mundo")
            .as_str()
            .starts_with("https://duckduckgo.com/?q=hola+mundo"));
        assert!(normalize("javascript:alert(1)")
            .as_str()
            .starts_with("https://duckduckgo.com/?q="));
    }
}
