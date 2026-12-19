# Nexus Browser

Navegador web escrito en Rust con **Servo** como motor de renderizado.
Objetivo: Windows 11 y Linux, luego Android. Interfaz oscura premium, AdBlock,
privacidad, pestañas, descargas y bóveda de contraseñas cifrada.

## Estado actual (honesto)

- **Motor Servo 0.9**: integrado en `crates/nexus-engine-servo`. Pruebas reales en Linux:
  renderizado (píxeles), clic, escritura en un campo y scroll con la rueda.
- **Shell de escritorio con Servo** (`apps/desktop-servo`, binario `nexus-servo`): ventana
  winit + OpenGL que muestra páginas con Servo y reenvía ratón, rueda y teclado.
  Todavía **sin barra de direcciones ni pestañas**: la URL se pasa por la línea de comandos.
- **Prototipo de escritorio** (`apps/desktop`): Tauri con el WebView del sistema
  (WebKitGTK / WebView2). **No usa Servo.** Tiene barra de URL, navegación e
  historial con búsqueda de texto completo. Se reemplazará por el shell de Servo.
- AdBlock, privacidad, descargas y bóveda: esqueletos, aún sin implementar.

![Nexus con Servo en Linux](docs/img/servo-shell-linux.png)

Ver `docs/ROADMAP.md` y `docs/SERVO_INTEGRATION_RESEARCH.md`.

## Requisitos

- Rust ≥ 1.88 (probado con 1.97).
- Linux: `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev` (prototipo Tauri) y `clang` (Servo).
- Windows: Visual Studio 2022 Build Tools (MSVC v143, Windows SDK ≥ 10.0.19041, ATL). Aún sin verificar.

## Comandos

```bash
cargo check --workspace                       # rápido, sin compilar Servo
cargo test --workspace
cargo run -p nexus-desktop                    # prototipo Tauri

# Motor Servo (primera vez ~10 min; descarga SpiderMonkey precompilado)
cargo test -p nexus-engine-servo --features servo

# Navegador con Servo (atajos: Alt+← / Alt+→, F5 o Ctrl+R)
cargo run -p nexus-desktop-servo --features servo -- https://servo.org
cargo run -p nexus-desktop-servo --features servo -- URL --screenshot captura.png
```

## Licencia

GPL-3.0-or-later. Servo es MPL-2.0.
