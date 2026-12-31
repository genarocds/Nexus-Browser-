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

 WebView "diálogos" (privilegiada, oculta si no hay ninguno)
 https://nexus.internal/overlay.html, del tamaño del diálogo o de la lista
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

## Diálogos y listas `<select>`

- Servo pide `alert`/`confirm`/`prompt` y la lista de un `<select>` con
  `show_embedder_control`. `ServoEngine` guarda el control (si se suelta, Servo responde
  solo con cancelar) y emite `EngineEvent::ControlShown` con un `Control` neutral.
- `BrowserCore` muestra el primer control de la pestaña activa en la vista `overlay.html`,
  colocada solo sobre su rectángulo (`control_rect`): los diálogos, centrados arriba de la
  página; las listas, debajo del `<select>` (o arriba si no caben). La página sigue visible.
  Los controles de otras pestañas esperan a que se activen.
- overlay.html → núcleo: `answer` (con `text` o `selected`) y `shown`. El núcleo solo acepta
  la respuesta del control que se muestra y la pasa a `WebEngine::respond_control`.
- Mientras hay un diálogo, la página no recibe ratón; un clic fuera de una lista la cierra
  sin cambiar la opción. El teclado va a overlay.html. Con una lista, la página **conserva el
  foco**: Servo cierra la lista si el `<select>` lo pierde.
- Fallo de Servo 0.9: al pulsar un `<select>` sin foco, la lista se abre en el `mousedown` y
  el `focus` que sigue la cierra. `ServoEngine` inyecta en las páginas (no en la interfaz) un
  script de usuario, `SELECT_FOCUS_FIX`, que enfoca el `<select>` en la fase de captura.
- Menú contextual: Servo manda las entradas (en inglés) y ejecuta él mismo casi todas las
  acciones; Nexus las muestra en español (`menu_label`) donde está el puntero. "Abrir en
  pestaña nueva" lo resuelve el núcleo con `open_tab` y al motor le contesta que se cerró
  el menú (Servo pediría crear otra `WebView`, que Nexus aún no atiende).
- Selector de color: paleta + código hexadecimal en overlay.html. Servo 0.9 cambia el valor
  pero no dispara `input`/`change`: el script de usuario `COLOR_TRACK_FIX` recuerda el
  `<input>` y `COLOR_EVENTS_FIX` dispara los eventos tras responder.
- Selector de archivos: no usa overlay.html. `BrowserCore::file_request` lo expone y la
  ventana (`main.rs`) abre el diálogo del sistema con `rfd` y responde con `answer_files`.
  El diálogo es modal: mientras está abierto la ventana no se redibuja.
- La página conserva el foco del sistema con lista, menú y color: Servo los cierra si su
  elemento recibe `blur`. Las teclas van igual a overlay.html (el campo del color las
  escribe él mismo).
- Aún no se dibujan: IME ni tooltips. Al soltarlos, Servo usa su respuesta por defecto.

## Ventanas nuevas y tooltips

- `target="_blank"` / `window.open`: Servo llama `request_create_new`. `ServoEngine` guarda la
  petición y emite `EngineEvent::NewViewRequested`; el núcleo decide con
  `open_requested_view` (pestaña nueva unida a su página de origen) o `deny_requested_view`
  (`window.open` devuelve `null`).
- Bloqueo de emergentes (Servo 0.9 no lo trae): solo si la pestaña recibió un clic o una tecla
  hace menos de `POPUP_ACTIVATION` (5 s); cada interacción se gasta en una ventana y se pierde
  al cargar otro documento. Las vistas privilegiadas nunca abren ventanas.
- Al cerrar una pestaña abierta así, si estaba activa, se vuelve a la de origen (`openers`).
- Tooltips: Servo 0.9 solo pide el del `alt` de las imágenes (control `Tooltip`). Para `title`,
  con el ratón quieto `TOOLTIP_DELAY` el núcleo consulta a la vista bajo el puntero con
  `query_text` (`title_query_script`). Se dibujan en la vista privilegiada `tooltip.html`, que no
  recibe ratón ni teclado.
- Pestaña vacía recién abierta: una navegación antes de que termine `about:blank` se guarda y se
  hace al terminar (o tras `FRESH_TAB_TIMEOUT`), porque la carga inicial la pisaba.

## Anclaje de scroll

Servo 0.9 no implementa el anclaje de scroll (`overflow-anchor` solo existe en Gecko) ni la
carga diferida de imágenes. En páginas con fotos, cada foto que llegaba encima de lo visible
empujaba el contenido y la página saltaba al hacer scroll. El script de usuario
`SCROLL_ANCHOR_FIX` (solo páginas) elige como ancla el primer elemento que empieza dentro de la
pantalla (saltando cabeceras `fixed`/`sticky` e imágenes sin cargar) y, cuando algo cambia de
alto (`load` de imágenes/vídeos/iframes, `ResizeObserver`, `MutationObserver`), corrige el scroll
para que el ancla no se mueva. Arriba del todo (`scrollY` = 0) no hace nada. Limitación: no
respeta `overflow-anchor: none` (Servo no entiende esa propiedad).

## Seguridad

- `nexus.internal` solo responde a vistas privilegiadas; el resto recibe 403 (también dentro de
  un `<iframe>`). El canal `/ipc` además exige que el documento que lo llama sea de
  `nexus.internal` (referrer).
- Las vistas privilegiadas no pueden navegar fuera de `https://nexus.internal` ni por
  `WebEngine::navigate` ni desde un script (`request_navigation`).
- Las páginas no pueden navegar a `nexus.internal`, y una página `http(s)` no puede llevar a
  `file://`. Lo que escribe el usuario en la barra no pasa por esa regla.
- El núcleo ignora mensajes de vistas que no sean la interfaz o la de diálogos, y solo acepta la
  respuesta del control que se muestra. Los mensajes se leen con tipos (`serde`); lo que no
  se entiende se descarta o cancela.
- Todo texto de páginas que llega a la interfaz o a los diálogos se pone con `textContent` o
  pasa por `esc()`; los datos van como JSON (`serde_json`).
- Historial: no se guardan `about:`, `data:` ni `nexus.internal`, y se quitan usuario y
  contraseña de la URL (`history_url`). `secure_delete`, `delete_url` y `clear` (con
  `wal_checkpoint`) no dejan el texto borrado en `history.db` ni en `history.db-wal`.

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
