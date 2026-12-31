# CLAUDE.md — Nexus Browser

Guía para agentes que trabajan en este repo.

## Reglas del proyecto

- **Servo es el único motor de producción.** No sustituir por WebView2, Chromium ni Gecko.
- El prototipo `apps/desktop` (Tauri, WebView del sistema) **no es Servo**. No borrarlo
  hasta que el shell de Servo lo reemplace con las mismas funciones.
- Solo `crates/nexus-engine-servo` puede depender de `servo`. La UI usa `nexus_engine`.
- Nada de implementaciones falsas: si algo no está hecho, se dice en README/ROADMAP.
- No empezar AdBlock, contraseñas ni descargas hasta validar el renderizado con Servo.
- Actualizar siempre `README.md`, `docs/ROADMAP.md` y este archivo cuando cambie el estado.
- Trabajo nuevo en ramas `feature/*`; no fusionar a `main` sin que lo pida el dueño.

## Validación antes de cada commit

Pruebas intermitentes: correr el binario `target/debug/deps/browser-*` ~30 veces.

```bash
cargo fmt --all --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
cargo test -p nexus-engine-servo --features servo   # si tocaste el motor
cargo test -p nexus-desktop-servo --features servo     # si tocaste el navegador
cargo clippy -p nexus-engine-servo -p nexus-desktop-servo \
  --features nexus-engine-servo/servo,nexus-desktop-servo/servo --all-targets -- -D warnings
```

## Datos útiles

- Servo fijado en `=0.9.0`. Necesita Rust ≥ 1.88. Un solo `Servo` por proceso, hilo principal.
- `rusqlite` debe coincidir con el de Servo (hoy 0.38): solo puede enlazarse un SQLite.
- `Cargo.lock` fija `rmp = 0.8.14` porque `adblock 0.8.12` no compila con `rmp 0.8.15`.
- Linux sin pantalla: la prueba de Servo usa `SoftwareRenderingContext`, no necesita X.
  Para probar el shell con ventana: `xvfb-run -a ./target/debug/nexus-servo URL --screenshot x.png`.
- `apps/desktop-servo` usa `required-features = ["servo"]`: sin la feature no se compila,
  así `cargo check --workspace` sigue rápido.
- Servo admite una sola instancia por proceso: todas las pruebas con Servo van en una sola
  función `#[test]` que reutiliza el motor.
- Antes de mandar clics en pruebas, esperar un cuadro pintado después de la carga.
- Convención de la rueda: `dy` positivo = subir (igual que winit y Servo).
  Los deltas en líneas (rueda del ratón) se multiplican por `WHEEL_LINE_HEIGHT` = 76 px antes de
  pasarlos a Servo, como en su ejemplo oficial. Sin eso cada paso de rueda movía ~1 px.
- La lógica del navegador vive en `apps/desktop-servo/src/lib.rs` (`BrowserCore<E: WebEngine>`),
  sin winit ni Servo. `main.rs` solo maneja la ventana. Probar la lógica allí.
- La interfaz es `apps/desktop-servo/chrome/chrome.html`, servida en `https://nexus.internal`.
  Servo 0.9 **no dibuja SVG en línea**: usar texto o CSS para los íconos.
- Mensajes interfaz → núcleo: `fetch("/ipc?m=<json>")`; núcleo → interfaz: `nexus.update(...)`.
  Solo la vista privilegiada puede usar `nexus.internal`.
- `--screenshot` espera a que la interfaz confirme con `state_applied`; si no, la foto sale sin pestañas.
- CI (`.github/workflows/servo.yml`) corre en Windows y Linux en cada push a `feature/**`.
  El runner de Windows es una VM sin GPU: con WGL, Servo falla con `RequiredExtensionUnavailable`
  (surfman exige `WGL_NV_DX_interop`). Con la feature `angle` todo pasa. Ver `docs/WINDOWS_VALIDATION.md`.
- Windows + ANGLE: `libEGL.dll` y `libGLESv2.dll` (de `target/debug/build/mozangle-*/out`) van
  junto al `.exe`. Con VS 2026 y clang < 22: `BINDGEN_EXTRA_CLANG_ARGS=-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH`.
- Al cambiar el tamaño de una vista NO redimensionar su `OffscreenRenderingContext` a mano:
  basta con `webview.resize`. Si el contexto ya tiene el tamaño nuevo, Servo no actualiza el
  viewport y la parte nueva queda en blanco (`painter.rs`, `resize_rendering_context`).
- Teclado: mandar a Servo el carácter compuesto de `KeyEvent::text` (´ + a = "á"), no la tecla
  física. Los códigos Alt (Alt+164 = ñ) traen el texto al SOLTAR Alt: se manda como pulsación
  completa. En Linux el texto también llega al soltar cualquier tecla: no reenviarlo (duplica letras).
  Ver `key_action` en `apps/desktop-servo/src/main.rs`; depurar con `NEXUS_DEBUG_KEYS=1`.
- Historial: Servo avisa `UrlChanged` y `TitleChanged` en cualquier orden, y `page_title` puede
  estar desactualizado al llegar la URL. El título se guarda cuando la pareja lleva
  `TITLE_SETTLE` (300 ms) sin cambiar. En pruebas, `wait_title` espera ese tiempo (ritmo humano).
  Ver el orden de eventos con `NEXUS_DEBUG_EVENTS=1`. Repetir pruebas intermitentes ~30 veces
  con el binario de `target/debug/deps/browser-*` antes de darlas por buenas.
- Diálogos y `<select>`: llegan por `show_embedder_control` y se dibujan en la vista
  privilegiada `overlay.html` (`BrowserCore::sync_controls`, `control_rect`). Guardar el
  control hasta responder: si se suelta, Servo contesta solo (cancelar / opción actual).
- Servo 0.9 cierra la lista de un `<select>` sin foco en cuanto lo enfoca el clic. Arreglo:
  script de usuario `SELECT_FOCUS_FIX` (solo páginas). Con una lista abierta, no quitar el
  foco del sistema a la página (`set_focus`): también la cierra.
- Sin ventana, cada vista tiene su propio `SoftwareRenderingContext` (como con ventana). Si
  compartieran uno, redimensionar la vista de un diálogo achicaba la página y sus clics se perdían.
- Menú contextual, color y archivos: ver ARCHITECTURE.md. Servo 0.9 no dispara `input`/`change`
  al elegir un color: arreglo con `COLOR_TRACK_FIX` + `COLOR_EVENTS_FIX`. Con lista, menú o
  color abiertos la página conserva el foco del sistema (`keeps_page_focus`).
- Selector de archivos: `rfd` en `main.rs` (opcional, con la feature `servo`). En Linux usa el
  portal del escritorio por D-Bus; sin portal (Xvfb) devuelve "cancelado" al instante.
- Navegar justo al abrir una pestaña nueva: el núcleo guarda la navegación hasta que termine
  `about:blank` (`fresh_tabs`, `queued_navigation`); antes se perdía.
- `target=_blank`/`window.open`: `request_create_new` → `NewViewRequested` → el núcleo acepta
  o rechaza. Política de emergentes en `on_new_view_requested` (`POPUP_ACTIVATION`).
- Servo 0.9 no pide tooltips para `title` (solo `alt` de imágenes): el núcleo lo consulta con
  `query_text` cuando el ratón se queda quieto. Vista `tooltip.html`.
- Servo NO llama `request_navigation` para `webview.load` (lo que hace `navigate`): por eso
  `ServoEngine::navigate` también rechaza llevar vistas privilegiadas fuera de nexus.internal.
- Seguridad: ver "Seguridad" en ARCHITECTURE.md. El mensaje `XDG_RUNTIME_DIR is invalid` en
  las pruebas viene del portapapeles de Servo (arboard buscando Wayland) y es inofensivo.
- Rendimiento: `nexus-servo --bench` y `scripts/bench.sh debug|release`.
- Servo 0.9 no tiene anclaje de scroll (`overflow-anchor` es solo Gecko) ni carga diferida de
  imágenes: al llegar fotos encima de lo visible, la página saltaba. Arreglo: script de usuario
  `SCROLL_ANCHOR_FIX` (ancla = primer elemento que empieza en pantalla, sin contar cabeceras
  fijas). Escucha `load` en `document`, no en `window` (ahí no llegan los de los elementos).
- Si las pruebas de Servo mueren con `Illegal instruction` (SIGILL) en una VM: es Mesa
  llvmpipe generando AVX-512 que la VM anuncia pero no deja usar (`vmovw` en código JIT), no
  Nexus. Usar `GALLIUM_DRIVER=softpipe` (más lento, ~85 s la prueba completa).
- Copiar/pegar: Servo necesita `InputEvent::EditingAction(ClipboardAction)`; las teclas
  Ctrl+C/V solas no hacen nada. `BrowserCore::handle_input` las convierte.
- Cursor: sin ventana (`SoftwareRenderingContext`) Servo 0.9 solo informa `Default`; con ventana
  funciona. Para verlo: `NEXUS_DEBUG_CURSOR=1` y mover el ratón con `xdotool` dentro de Xvfb.
- Cada vista nueva empieza con cursor `Pointer` y Servo solo avisa cuando cambia.
- `focus()` desde JS no funciona si la vista no tiene foco del sistema: usar `set_focus`.
- En HTML de pruebas dentro de `format!`, terminar las líneas con `\` (continuación de Rust),
  nunca `\\`: una barra literal dentro de `<script>` rompe todo el script.
- No agregar al CI descargas de binarios de terceros sin aprobación del dueño.
  Mesa llvmpipe (aprobado el 2026-12-19) se probó y NO sirve: surfman con WGL exige
  `WGL_NV_DX_interop`, que Mesa no tiene. Se quitó. En Windows el CI usa la feature `angle`
  (Servo `no-wgl`: ANGLE sobre Direct3D 11, compilado desde el código fuente con `mozangle`).
