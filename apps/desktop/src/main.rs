//! Nexus Browser — ventana de escritorio.
//! Una ventana con dos webviews: "toolbar" (barra local) y "content" (la web).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::{
    webview::WebviewBuilder, window::WindowBuilder, AppHandle, Emitter, LogicalPosition,
    LogicalSize, Manager, Url, WebviewUrl, WindowEvent,
};

const BAR_HEIGHT: f64 = 48.0;
const HOME: &str = "https://duckduckgo.com";

/// Convierte lo que escribe el usuario en una URL: dirección o búsqueda.
fn normalize(input: &str) -> Url {
    let s = input.trim();
    if let Ok(u) = Url::parse(s) {
        if matches!(u.scheme(), "http" | "https") {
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

#[tauri::command]
fn navigate(app: AppHandle, input: String) -> Result<String, String> {
    let url = normalize(&input);
    let content = app.get_webview("content").ok_or("sin webview de contenido")?;
    content.navigate(url.clone()).map_err(|e| e.to_string())?;
    Ok(url.to_string())
}

#[tauri::command]
fn history(app: AppHandle, action: String) -> Result<(), String> {
    let content = app.get_webview("content").ok_or("sin webview de contenido")?;
    let js = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => return Err(format!("acción desconocida: {action}")),
    };
    content.eval(js).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![navigate, history])
        .setup(|app| {
            let window = WindowBuilder::new(app, "main")
                .title("Nexus Browser")
                .inner_size(1200.0, 800.0)
                .min_inner_size(500.0, 300.0)
                .build()?;
            let size = window.inner_size()?.to_logical::<f64>(window.scale_factor()?);

            let toolbar = window.add_child(
                WebviewBuilder::new("toolbar", WebviewUrl::App("index.html".into())),
                LogicalPosition::new(0.0, 0.0),
                LogicalSize::new(size.width, BAR_HEIGHT),
            )?;

            let handle = app.handle().clone();
            let content = window.add_child(
                WebviewBuilder::new("content", WebviewUrl::External(HOME.parse()?)).on_navigation(
                    move |url| {
                        let _ = handle.emit_to("toolbar", "url-changed", url.to_string());
                        true
                    },
                ),
                LogicalPosition::new(0.0, BAR_HEIGHT),
                LogicalSize::new(size.width, (size.height - BAR_HEIGHT).max(0.0)),
            )?;

            let win = window.clone();
            window.on_window_event(move |event| {
                if let WindowEvent::Resized(physical) = event {
                    let scale = win.scale_factor().unwrap_or(1.0);
                    let s = physical.to_logical::<f64>(scale);
                    let _ = toolbar.set_size(LogicalSize::new(s.width, BAR_HEIGHT));
                    let _ = content.set_size(LogicalSize::new(s.width, (s.height - BAR_HEIGHT).max(0.0)));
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
        assert_eq!(normalize("https://rust-lang.org").as_str(), "https://rust-lang.org/");
        assert_eq!(normalize("github.com").as_str(), "https://github.com/");
        assert!(normalize("hola mundo").as_str().starts_with("https://duckduckgo.com/?q=hola+mundo"));
    }
}
