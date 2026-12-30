# Arquitectura

```
apps/desktop          Prototipo Tauri (WebView del sistema, NO es Servo). Se mantiene
                      hasta que el navegador con Servo tenga todas sus funciones.
apps/desktop-servo    Navegador con Servo (binario `nexus-servo`). Destino de producción.
  src/lib.rs          BrowserCore<E: WebEngine>: pestañas, enrutado de entrada,
                      mensajes de la interfaz, historial. Sin Servo ni winit.
  src/main.rs         Ventana winit + atajos. Conecta BrowserCore con ServoEngine.
  chrome/chrome.html  Interfaz (pestañas + barra), renderizada por Servo.
apps/android          (planeado) JNI + SurfaceView sobre el mismo motor.

crates/
  nexus-core          Tipos y errores comunes, normalize_input (dirección o búsqueda).
  nexus-engine        Contrato neutral: ViewId, Rect, EngineEvent, InputEvent, Waker,
                      WebEngine. Sin tipos de Servo.
  nexus-engine-servo  ÚNICO crate que importa `servo` (feature "servo").
  nexus-tabs          TabStrip: estado de pestañas, independiente del motor.
  nexus-storage       SQLite: historial con búsqueda FTS5.
  nexus-privacy, nexus-adblock, nexus-downloads, nexus-vault, nexus-ui
                      Esqueletos. Se implementan con el navegador ya funcional.
```

## Cómo se dibuja una ventana

```
              WindowRenderingContext (OpenGL de la ventana)
                 ▲                      ▲
   blit (render_to_parent_callback)     │ blit
                 │                      │
 OffscreenRenderingContext       OffscreenRenderingContext (uno por pestaña)
        ▲                               ▲
 WebView "interfaz" (privilegiada)  WebView de la pestaña activa
 https://nexus.internal/chrome.html  (las demás pestañas: ocultas)
```

- Un solo `Servo` por proceso, en el hilo principal. Cada pestaña es una `WebView`.
- Cada vista dibuja en su propio `OffscreenRenderingContext`. `present()` copia cada
  vista visible a su rectángulo de la ventana y muestra el cuadro.
- Sin ventana (pruebas) todas las vistas comparten un `SoftwareRenderingContext`.

## Interfaz ↔ núcleo

- La interfaz se sirve desde `https://nexus.internal/chrome.html`. Ese host nunca sale
  a la red: `load_web_resource` lo intercepta y responde desde memoria.
- Interfaz → núcleo: `fetch("/ipc?m=<json>")` → `EngineEvent::Message`.
  Mensajes: `navigate`, `back`, `forward`, `reload`, `new_tab`, `close_tab`,
  `switch_tab`, `focus_content`, `state_applied`, `suggest`, `panel`.
- Sugerencias: la interfaz manda `suggest` con lo escrito, el núcleo busca en el historial y
  responde con `nexus.suggestions([...])`. La interfaz pide la altura del panel con `panel`, y
  el núcleo agranda la vista de la interfaz **encima** del contenido (las vistas privilegiadas
  se componen al final).
- Núcleo → interfaz: `evaluate_script("nexus.update(<estado>)")`.
- Solo la vista privilegiada puede usar `nexus.internal`. Las páginas normales reciben 403,
  y el núcleo ignora los mensajes que no vengan de la interfaz.

## Entrada

`BrowserCore::handle_input` manda el ratón a la vista que está bajo el puntero
(traduciendo coordenadas) y el teclado a la vista que tuvo el último clic
(interfaz o página). Ctrl+L pone el teclado en la barra.
Ctrl+C / Ctrl+X / Ctrl+V se convierten en `InputEvent::Clipboard`: Servo no copia ni pega con
las teclas solas, necesita `EditingAction(ClipboardAction)`. El portapapeles del sistema lo
maneja Servo (`arboard`).
El cursor llega como `EngineEvent::CursorChanged` y la ventana usa el de la vista bajo el puntero.

## Historial

`UrlChanged` → `History::record_visit` al instante. El título se guarda con
`History::update_title` cuando la pareja (URL, título) de la pestaña lleva `TITLE_SETTLE`
(300 ms) sin cambiar: Servo avisa la URL y el título en cualquier orden, sobre todo al ir
atrás/adelante, y guardarlos al llegar ponía títulos en la página equivocada. Si se navega
otra vez antes de 300 ms, la página anterior puede quedar sin título, pero nunca con uno ajeno.
Solo `http`, `https` y `file`; nunca `nexus.internal`, `about:` ni `data:`.

## Reglas

1. Ningún crate fuera de `nexus-engine-servo` depende de `servo`.
2. La interfaz es HTML/CSS renderizado por Servo: un solo motor.
3. AdBlock y privacidad se conectan a `load_web_resource` y `request_navigation`.

Detalles: `docs/SERVO_INTEGRATION_RESEARCH.md`, `docs/WINDOWS_VALIDATION.md`.
