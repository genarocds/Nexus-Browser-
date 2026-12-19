fn main() {
    // Declarar los comandos genera un permiso por comando (allow-navigate, ...),
    // así cada webview recibe solo los que le tocan (ver capabilities/).
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "navigate",
            "history",
            "search_history",
            "clear_history",
            "set_panel",
            "index_page",
        ]),
    ))
    .expect("error en tauri-build");
}
