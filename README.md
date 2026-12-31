# Nexus Browser

Navegador web escrito en Rust con **Servo** como motor de renderizado.
Objetivo: Windows 11 y Linux, luego Android. Interfaz oscura premium, AdBlock,
privacidad, pestañas, descargas y bóveda de contraseñas cifrada.

![Nexus con Servo en Linux: tres pestañas, barra de direcciones y página](docs/img/servo-browser-linux.png)

## Estado actual (honesto)

| Parte | Estado |
|---|---|
| Navegador con Servo (`apps/desktop-servo`, binario `nexus-servo`) | ✅ **Linux**: ventana, interfaz renderizada por Servo, pestañas, navegación, historial |
| Windows | ✅ **Windows 11 real** (Intel Iris Xe): pruebas y ventana pasan con WGL. En el CI sin GPU funciona con la feature `angle`. Ver `docs/WINDOWS_VALIDATION.md` |
| Prototipo Tauri (`apps/desktop`) | Usa el WebView del sistema, **no Servo**. Se mantiene hasta reemplazarlo |
| Android, AdBlock, privacidad, descargas, bóveda | Pendientes (esqueletos) |

Lo que ya hace el navegador con Servo:

- La interfaz (pestañas + barra) es HTML/CSS renderizado **por Servo** en su propia vista,
  compuesta con la página usando `OffscreenRenderingContext`.
- Barra de direcciones: escribe una dirección o una búsqueda (DuckDuckGo).
- Atrás, adelante, recargar, indicador de carga e indicador de seguridad (HTTPS / HTTP / local).
- Pestañas: crear, cerrar, cambiar, pestaña activa resaltada, historial propio por pestaña.
- Historial en SQLite con búsqueda de texto completo (se guardan URL y título).
- **Sugerencias del historial** en la barra mientras escribes (sin importar acentos), con ↑ ↓ y Enter.
- **Copiar, cortar y pegar** (Ctrl+C / Ctrl+X / Ctrl+V) en la barra y en las páginas.
- **Cursor correcto**: mano sobre enlaces, barra de texto, cruz, etc., según la página.
- Diseño responsivo y HiDPI.

Atajos: `Ctrl+T` pestaña nueva · `Ctrl+W` cerrar · `Ctrl+Tab` / `Ctrl+Shift+Tab` cambiar ·
`Ctrl+L` barra · `Alt+←` / `Alt+→` · `F5` / `Ctrl+R`.

- **Acentos y ñ**: teclas muertas (´ + a = á) y códigos Alt (Alt+164 = ñ).
- **Diálogos de las páginas** (`alert`, `confirm`, `prompt`): se dibujan encima de la página
  sin taparla toda y dicen de dónde viene el texto ("ejemplo.com dice:"). Enter acepta y Escape cancela.
- **Listas `<select>`**: se abren debajo del control, con grupos (`<optgroup>`), opciones
  desactivadas, selección múltiple, flechas, Enter y Escape. Un clic fuera las cierra.

- **Menú de clic derecho** en las páginas, en español: abrir o copiar enlaces e imágenes,
  cortar, copiar, pegar, seleccionar todo, atrás, adelante y recargar. "Abrir en pestaña
  nueva" abre una pestaña de Nexus.
- **Selector de color** (`<input type=color>`): paleta, vista previa y código hexadecimal
  que se puede escribir.
- **Selector de archivos** (`<input type=file>`): el diálogo nativo del sistema (Windows; en
  Linux, el portal del escritorio). Si el sistema no tiene portal, se cancela sin colgarse.

- **Enlaces `target="_blank"` y `window.open`**: abren una pestaña de Nexus. Bloqueador de
  ventanas emergentes: solo se abren si hubo un clic o una tecla del usuario en la página hace
  menos de 5 s, y cada interacción vale para una sola ventana. Al cerrar esa pestaña se vuelve
  a la que la abrió.
- **Tooltips**: el texto `title` de páginas y botones de la interfaz (al dejar el ratón quieto
  medio segundo) y el `alt` de las imágenes.
- **Scroll estable en páginas con fotos**: Servo 0.9 no tiene anclaje de scroll; Nexus lo
  suple con un script para que lo que estás viendo no salte cuando cargan fotos encima.
- **Teclado español**: teclas muertas, ñ, códigos Alt y AltGr (`@ # € [ ] { } \ | ~`), que
  nunca disparan atajos.

### Estado por función (Linux / Windows)

| Función | Linux | Windows |
|---|---|---|
| Pestañas, navegación, historial con búsqueda, sugerencias | ✅ Probado (automático + ventana real) | ✅ Probado a mano (2 PCs) |
| Copiar/pegar, cursor, rueda | ✅ Probado | ✅ Probado a mano |
| Acentos, ñ, códigos Alt, AltGr | ✅ Probado (automático) | ⚠️ Compila en CI; falta prueba a mano |
| Diálogos, `<select>`, menú contextual, color | ✅ Probado (automático + ventana real) | ⚠️ Compila en CI; falta prueba a mano |
| Selector de archivos | ✅ Probado (automático); diálogo real depende del portal | ⚠️ Diálogo nativo sin probar a mano |
| `target="_blank"`, `window.open`, bloqueo de emergentes | ✅ Probado (automático) | ⚠️ Falta prueba a mano |
| Tooltips | ✅ Probado (automático) | ⚠️ Falta prueba a mano |
| Seguridad de `nexus.internal` y navegación | ✅ Probado (automático) | — (mismo código) |
| IME asiático, barra de estado (URL del enlace), descargas, AdBlock | ❌ Pendiente | ❌ Pendiente |

Rendimiento medido (Linux, Xvfb, sin GPU): ver `docs/ROADMAP.md` → "Rendimiento".
Para repetirlo: `scripts/bench.sh debug|release [corridas]`.

![Diálogo confirm()](docs/img/servo-dialog-linux.png)
![Lista select abierta y opción elegida](docs/img/servo-select-linux.png)
![Menú de clic derecho y selector de color](docs/img/servo-menu-color-linux.png)

![Sugerencias del historial en la barra](docs/img/servo-suggestions-linux.png)

## Requisitos

- Rust ≥ 1.88 (probado con 1.97 en Linux y 1.100 en Windows).
- Linux: `clang`, `libxkbcommon-x11-0`, Mesa/OpenGL. Para el prototipo Tauri además
  `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev`.
- Windows: Visual Studio 2022+ Build Tools con MSVC (C++), Windows SDK, **Python 3** y Git. CI usa VS 2026 + clang 20.
  Para usarlo, compilar con `--release`: en debug Servo es mucho más lento.

## Comandos

```bash
cargo check --workspace                       # rápido, no compila Servo
cargo test --workspace

# Navegador con Servo (primera compilación ~10 min; SpiderMonkey viene precompilado)
cargo run -p nexus-desktop-servo --features servo -- https://servo.org
cargo run -p nexus-desktop-servo --features servo -- URL1 URL2 --screenshot ventana.png
cargo run -p nexus-desktop-servo --features servo -- URL --bench   # mide arranque/carga/memoria
scripts/bench.sh release 5                                         # mediana de 5 corridas
cargo test -p nexus-engine-servo -p nexus-desktop-servo \
  --features nexus-engine-servo/servo,nexus-desktop-servo/servo

# Windows: con ANGLE (Direct3D 11). Copia libEGL.dll y libGLESv2.dll junto al .exe
cargo run -p nexus-desktop-servo --features angle -- https://servo.org

cargo run -p nexus-desktop                    # prototipo Tauri (no es Servo)
```

Documentación: `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`,
`docs/SERVO_INTEGRATION_RESEARCH.md`, `docs/WINDOWS_VALIDATION.md`.

## Licencia

GPL-3.0-or-later. Servo es MPL-2.0.
