# Roadmap

Estado real a 2026-12-19. Servo es el motor obligatorio de producción.

| # | Fase | Estado |
|---|---|---|
| 0 | Prototipo Tauri (WebView del sistema, **no es Servo**) | ✅ Linux. En Windows compila y pasa pruebas en CI |
| 0b | Historial con búsqueda de texto completo (SQLite FTS5) | ✅ `nexus-storage` |
| 1 | Spike de Servo 0.9 | ✅ Ver `SERVO_INTEGRATION_RESEARCH.md` |
| 2 | Ventana con Servo (winit + `WindowRenderingContext`) | ✅ Linux/X11 (Mesa) |
| 3 | Interfaz renderizada por Servo (pestañas, barra, carga, seguridad, tema oscuro) | ✅ Linux. Composición con `OffscreenRenderingContext` |
| 4 | Pestañas (varias `WebView` en un solo Servo) | ✅ Crear, cerrar, cambiar, indicador activo, estado propio |
| 5 | Historial conectado a eventos de Servo | ✅ URL y título |
| 6 | Windows | 🟡 Con ANGLE: compila, renderiza y pasa todas las pruebas en CI (Windows Server 2025). Falta un Windows 11 real y decidir WGL o ANGLE |
| 7 | Sugerencias del historial en la barra, menú contextual, diálogos, `<select>`, IME | ⏭ Siguiente |
| 8 | Android (JNI + SurfaceView) | Pendiente |
| 9 | AdBlock EasyList (`load_web_resource`) | Pendiente |
| 10 | Privacidad (`request_navigation`) | Pendiente |
| 11 | Descargas (Servo 0.9 no tiene API dedicada) | Pendiente |
| 12 | Bóveda de contraseñas cifrada | Pendiente |
| 13 | Retirar el prototipo Tauri | Cuando el navegador con Servo iguale sus funciones |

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
