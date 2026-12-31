# Roadmap

Estado real a 2026-12-30. Servo es el motor obligatorio de producción.

| # | Fase | Estado |
|---|---|---|
| 0 | Prototipo Tauri (WebView del sistema, **no es Servo**) | ✅ Linux. En Windows compila y pasa pruebas en CI |
| 0b | Historial con búsqueda de texto completo (SQLite FTS5) | ✅ `nexus-storage` |
| 1 | Spike de Servo 0.9 | ✅ Ver `SERVO_INTEGRATION_RESEARCH.md` |
| 2 | Ventana con Servo (winit + `WindowRenderingContext`) | ✅ Linux/X11 (Mesa) |
| 3 | Interfaz renderizada por Servo (pestañas, barra, carga, seguridad, tema oscuro) | ✅ Linux. Composición con `OffscreenRenderingContext` |
| 4 | Pestañas (varias `WebView` en un solo Servo) | ✅ Crear, cerrar, cambiar, indicador activo, estado propio |
| 5 | Historial conectado a eventos de Servo | ✅ URL y título |
| 6 | Windows | ✅ Windows 11 real (Intel Iris Xe) con WGL; CI sin GPU con ANGLE. Pendiente: medir rendimiento en `--release` y probar ANGLE en el PC |
| 7a | Sugerencias del historial en la barra, copiar/cortar/pegar, forma del cursor | ✅ Linux (pruebas + ventana real) y Windows (release, segundo PC) |
| 7b | Acentos y ñ (teclas muertas, códigos Alt) | ✅ Linux (prueba + ventana real). Falta confirmar en Windows |
| 7c | Diálogos (`alert`/`confirm`/`prompt`) y listas `<select>` | ✅ Linux (prueba + ventana real con clic y teclado). Falta confirmar en Windows |
| 7d | Menú contextual, selector de color y de archivos | ✅ Linux (pruebas + ventana real; archivos sin portal se cancela). Falta confirmar en Windows (diálogo nativo) |
| 7e (MVP-003) | `target=_blank`, `window.open` + bloqueo de emergentes, tooltips, AltGr, navegación en pestaña nueva, volver a la pestaña de origen, seguridad de IPC y navegación, historial sin credenciales y con borrado seguro, `--bench` | ✅ Linux (pruebas automáticas, 30/30 + 10/10). Windows: compila en CI, falta prueba a mano |
| 7e.1 | Anclaje de scroll: la página ya no salta al cargar fotos (`SCROLL_ANCHOR_FIX`) | ✅ Linux (prueba que reproduce el salto de 2000 px y comprueba 0 px, con cabecera fija). Windows: falta confirmar en el PC donde se vio |
| 7f (MVP-004) | IME asiático, barra de estado con la URL del enlace, aviso visible de emergente bloqueada, interfaz para borrar historial | ⏭ Siguiente |
| 8 | Android (JNI + SurfaceView) | Pendiente |
| 9 | AdBlock EasyList (`load_web_resource`) | Pendiente |
| 10 | Privacidad (`request_navigation`) | Parcial: ya bloquea web → `file://`, páginas → `nexus.internal` y vistas privilegiadas fuera de `nexus.internal`. Falta bloqueo de rastreadores |
| 11 | Descargas (Servo 0.9 no tiene API dedicada) | Pendiente |
| 12 | Bóveda de contraseñas cifrada | Pendiente |
| 13 | Retirar el prototipo Tauri | Cuando el navegador con Servo iguale sus funciones |

## Rendimiento (MVP-003, Linux)

Medido con `scripts/bench.sh` (mediana de 5 corridas) en una VM de 2 núcleos, 7 GB, Xvfb y
Mesa por software (sin GPU), con páginas locales. Con GPU real y en Windows los números serán
otros: falta medirlos ahí.

| Caso | Debug: interfaz / todo cargado / memoria | Release: interfaz / todo cargado / memoria |
|---|---|---|
| Página pequeña, 1 pestaña | 399 ms / 400 ms / 419 MB | 258 ms / 259 ms / 339 MB |
| Página grande (2000 párrafos + tabla de 500 filas), 1 pestaña | 402 ms / 2069 ms / 473 MB | 268 ms / 359 ms / 392 MB |
| 5 pestañas (3 pequeñas, 2 grandes) | 1673 ms / 3292 ms / 631 MB | 491 ms / 547 ms / 559 MB |

Release carga la página grande 5,8 veces más rápido y 5 pestañas 6 veces más rápido que debug.
El binario release pesa 153 MB (sin símbolos de depuración, sin `strip`). Compilar release
desde cero en esta VM: ~17 min (con dependencias ya compiladas en parte).

Memoria al abrir y cerrar 20 pestañas (prueba automática, debug): +10 a +18 MB en total, sin
crecimiento por pestaña que indique una fuga.

## Funciones futuras

Ideas tomadas como referencia de producto de Madify (navegador en Rust para Windows,
cerrado y basado en WebView2; no se usa su código). Se harán con Servo, después de las fases de arriba.

| Función | Encaja en | Notas |
|---|---|---|
| Pestañas efímeras: se borran solas (historial y cookies) tras 5–60 min | `nexus-privacy` | Necesita borrar datos por sitio (`SiteDataManager`) |
| Dormir pestañas inactivas con un límite de memoria | `nexus-tabs` + `BrowserCore` | Hoy las pestañas inactivas solo se ocultan (`hide()`); dormir = cerrar la vista y restaurar la URL al volver |
| DNS cifrado (DoH) con proveedores o servidor propio | `nexus-privacy` | Revisar si Servo 0.9 permite cambiar el resolvedor |
| Gestor de descargas con velocidad, tiempo restante, pausa y reanudar | `nexus-downloads` | Ya planeado (fase 11) |
| Actualizaciones verificadas con SHA-256 (y firma) | Nuevo: actualizador | Desde la primera versión pública |
| Restaurar la sesión al abrir | `nexus-storage` + `BrowserCore` | Guardar las pestañas abiertas en SQLite |
| Marcadores | `nexus-storage` | Junto al historial |

### Ideas tomadas de Obscura

Obscura (`h4ckf0r0day/obscura`, Apache-2.0) es un navegador sin interfaz para agentes de IA,
con V8 y su propio motor de renderizado. No usa Servo, así que no se usa su código; solo ideas.

| Función | Encaja en | Notas |
|---|---|---|
| Bloqueo de rastreadores (analíticas, anuncios, telemetría, scripts de huella digital) | `nexus-adblock` + `nexus-privacy` | Con listas abiertas (EasyList, EasyPrivacy) sobre `load_web_resource` |
| Protección contra huella digital (canvas, audio, GPU, pantalla, batería) | `nexus-privacy` | Para la privacidad del usuario, no para hacerse pasar por Chrome |
| Benchmarks de carga y memoria en el CI | CI | Detectar si un cambio hace más lento a Nexus; páginas fijas en `tests/pages` |
| Control por agentes (WebDriver / MCP) | Opcional | Servo trae soporte de WebDriver |
