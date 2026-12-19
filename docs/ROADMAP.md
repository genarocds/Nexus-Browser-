# Roadmap

Estado real a 2026-12-19. Servo es el motor obligatorio de producción.

| # | Fase | Estado |
|---|---|---|
| 0 | Prototipo Tauri (WebView del sistema, **no es Servo**) | ✅ Funciona en Linux: barra de URL, atrás/adelante/recargar |
| 0b | Historial con búsqueda de texto completo (SQLite FTS5) | ✅ En `nexus-storage`, conectado al prototipo Tauri |
| 1 | Spike de Servo 0.9 | ✅ Compila y renderiza en Linux (prueba de píxeles). Ver `SERVO_INTEGRATION_RESEARCH.md` |
| 2 | Shell de escritorio con Servo (`apps/desktop-servo`: winit + `WindowRenderingContext`) | ✅ Renderiza en ventana (Linux/X11, Mesa). Reenvía ratón, rueda, teclado, tamaño y HiDPI. Sin barra de direcciones aún |
| 3 | **Interfaz del navegador renderizada por Servo** (barra de direcciones, tema oscuro premium) | ⏭ Siguiente |
| 4 | Historial conectado a los eventos de Servo | Pendiente |
| 5 | Pestañas (varias vistas en un solo Servo) | Pendiente |
| 6 | CI Linux + verificación en Windows 11 | Pendiente |
| 7 | Android (JNI + SurfaceView) | Pendiente |
| 8 | AdBlock EasyList (`load_web_resource`) | Bloqueado hasta validar el renderizado |
| 9 | Privacidad (`request_navigation`) | Bloqueado hasta validar el renderizado |
| 10 | Descargas | Bloqueado; Servo 0.9 no tiene API dedicada |
| 11 | Bóveda de contraseñas cifrada | Bloqueado hasta validar el renderizado |
| 12 | Retirar el prototipo Tauri | Cuando el shell de Servo iguale sus funciones |
