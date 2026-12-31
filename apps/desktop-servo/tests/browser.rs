//! Pruebas del navegador completo con Servo real (sin ventana):
//! interfaz renderizada por Servo, pestañas, navegación, historial y tamaño.
//! Servo admite una sola instancia por proceso: todo va en una sola prueba.
#![cfg(feature = "servo")]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use nexus_desktop_servo::{control_rect, layout, BrowserCore, KeyboardTarget, TITLE_SETTLE};
use nexus_engine::{
    Control, InputEvent, MenuAction, MenuItem, Modifiers, MouseButton, PixelSize, Rgb, Waker,
    WebEngine,
};
use nexus_engine_servo::ServoEngine;
use nexus_storage::History;

#[derive(Clone)]
struct NoopWaker;
impl Waker for NoopWaker {
    fn wake(&self) {}
    fn clone_box(&self) -> Box<dyn Waker> {
        Box::new(self.clone())
    }
}

type Core = BrowserCore<ServoEngine>;

fn page(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/pages")
        .join(name)
        .canonicalize()
        .expect("página de prueba");
    url::Url::from_file_path(path).unwrap().to_string()
}

/// Gira el motor hasta que `cond` se cumpla (o falla a los 60 s).
fn wait(core: &mut Core, what: &str, mut cond: impl FnMut(&Core) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        core.process().expect("process");
        if cond(core) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "tiempo agotado esperando: {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn click(core: &mut Core, x: f32, y: f32) {
    click_with(core, MouseButton::Left, x, y);
}

fn click_with(core: &mut Core, button: MouseButton, x: f32, y: f32) {
    core.handle_input(InputEvent::MouseMove { x, y });
    for pressed in [true, false] {
        core.handle_input(InputEvent::MouseButton {
            button,
            pressed,
            x,
            y,
        });
        core.process().unwrap();
    }
}

/// Ejecuta `script` en la página activa y espera a que la vista de diálogos
/// muestre el control que abre.
fn open_control(core: &mut Core, script: &str) -> Control {
    let view = core.active_view().unwrap();
    core.engine_mut().evaluate_script(view, script);
    wait(core, "control dibujado", |c| c.overlay_synced());
    let (id, _) = core.shown_control().unwrap();
    let open = core.controls().iter().find(|c| c.id == id).unwrap();
    open.control.clone()
}

fn wait_no_control(core: &mut Core) {
    wait(core, "control cerrado", |c| {
        c.shown_control().is_none() && c.controls().is_empty()
    });
}

/// Servidor HTTP mínimo en 127.0.0.1 que responde siempre `body` (para probar
/// reglas que dependen de que la página venga de la web).
fn serve_http(body: String) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    format!("http://{addr}/")
}

fn active_title(core: &Core) -> String {
    core.tabs()
        .active()
        .map(|t| t.title.clone())
        .unwrap_or_default()
}

fn wait_title(core: &mut Core, title: &str) {
    let t = title.to_string();
    wait(core, &format!("título {title}"), move |c| {
        active_title(c) == t && !c.tabs().active().unwrap().loading
    });
    // Ritmo humano: dejar que URL y título se asienten y se guarden (TITLE_SETTLE)
    // antes de la siguiente navegación.
    let settled = Instant::now() + TITLE_SETTLE + Duration::from_millis(100);
    while Instant::now() < settled {
        core.process().expect("process");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn press(core: &mut Core, key: &str, code: &str) {
    for pressed in [true, false] {
        core.handle_input(InputEvent::Key {
            key: key.into(),
            code: code.into(),
            pressed,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        core.process().unwrap();
    }
}

#[test]
fn navegador_completo_con_servo() {
    let size = PixelSize {
        width: 900,
        height: 600,
    };
    let engine = ServoEngine::new_headless(size, Box::new(NoopWaker)).unwrap();
    let history = History::open_in_memory().unwrap();
    let mut core = BrowserCore::new(engine, Some(history), size, 1.0, &page("a.html")).unwrap();

    // Interfaz renderizada por Servo + primera pestaña.
    wait(&mut core, "interfaz lista", |c| c.chrome_ready());
    wait_title(&mut core, "Página A");
    assert_eq!(core.tabs().len(), 1);
    // La interfaz confirma que pintó el estado (pestaña, URL).
    wait(&mut core, "interfaz sincronizada", |c| c.chrome_synced());

    // --- Navegación ---
    core.navigate(&page("b.html")).unwrap();
    wait_title(&mut core, "Página B");
    let view = core.active_view().unwrap();
    wait(&mut core, "puede ir atrás", |c| {
        c.engine().can_go_back(view)
    });
    core.go_back();
    wait_title(&mut core, "Página A");
    wait(&mut core, "puede ir adelante", |c| {
        c.engine().can_go_forward(view)
    });
    core.go_forward();
    wait_title(&mut core, "Página B");

    // --- Historial ---
    // URL y título se guardan juntos cuando dejan de cambiar (TITLE_SETTLE).
    wait(&mut core, "historial con cada página y su título", |c| {
        let all = c.history().unwrap().search("", 10).unwrap();
        all.len() == 2
            && all.iter().all(|e| {
                let letter = e.url.rsplit('/').next().unwrap().trim_end_matches(".html");
                e.title == format!("Página {}", letter.to_uppercase())
            })
    });
    let h = core.history().unwrap();
    let found = h.search("Página B", 10).unwrap();
    assert!(
        found.iter().any(|e| e.url.ends_with("b.html")),
        "búsqueda sin la página B: {found:?}"
    );
    let all = h.search("", 10).unwrap();
    let a = all.iter().find(|e| e.url.ends_with("a.html")).unwrap();
    assert_eq!(a.visit_count, 2, "A se visitó dos veces (inicio + atrás)");
    assert!(h.search("nexus.internal", 10).unwrap().is_empty());

    // --- Sugerencias del historial en la barra ---
    let chrome = core.chrome_view();
    let base_chrome = layout(size, 1.0).0;
    core.focus_address_bar();
    core.engine_mut().evaluate_script(
        chrome,
        "const u = document.getElementById('url'); u.value = 'Página'; \
         u.dispatchEvent(new Event('input'));",
    );
    wait(&mut core, "sugerencias del historial", |c| {
        c.suggestions().len() >= 2
            && c.suggestions()
                .iter()
                .all(|s| s.title.starts_with("Página"))
            && c.chrome_rect().height > base_chrome.height
    });
    // El panel abierto agranda la vista de la interfaz (queda encima del contenido).
    assert_eq!(core.engine().view_rect(chrome), Some(core.chrome_rect()));
    let suggested = core.suggestions()[0].url.clone();
    press(&mut core, "ArrowDown", "ArrowDown");
    press(&mut core, "Enter", "Enter");
    wait(
        &mut core,
        "navegar a la sugerencia y cerrar el panel",
        |c| {
            c.tabs()
                .active()
                .is_some_and(|t| t.url == suggested && !t.loading)
                && c.chrome_rect().height == base_chrome.height
        },
    );
    // Volver a B para seguir con el resto de la prueba.
    core.navigate(&page("b.html")).unwrap();
    wait_title(&mut core, "Página B");

    // --- Varias pestañas con estado propio ---
    let first = core.tabs().active().unwrap().id;
    let second = core.open_tab(&page("c.html")).unwrap();
    wait_title(&mut core, "Página C");
    assert_eq!(core.tabs().len(), 2);
    assert_eq!(core.tabs().active().unwrap().id, second);
    let first_view = core.tabs().get(first).unwrap().view;
    let second_view = core.tabs().get(second).unwrap().view;
    assert_ne!(first_view, second_view, "cada pestaña tiene su vista");
    assert!(core.tabs().get(first).unwrap().url.ends_with("b.html"));
    assert!(!core.engine().can_go_back(second_view), "historial propio");

    // --- Cambiar de pestaña ---
    core.switch_tab(first);
    assert_eq!(core.active_view(), Some(first_view));
    assert_eq!(active_title(&core), "Página B");

    // --- Interacción con la interfaz (código real de chrome.html) ---
    // 1. Botón "+" de la interfaz → mensaje IPC → pestaña nueva.
    core.engine_mut()
        .evaluate_script(chrome, "document.getElementById('new-tab').click()");
    wait(&mut core, "pestaña nueva desde la interfaz", |c| {
        c.tabs().len() == 3
    });
    assert_eq!(core.keyboard_target(), KeyboardTarget::Chrome);
    // 2. Escribir en la barra y pulsar Enter con teclas reales.
    let target = page("a.html");
    core.engine_mut().evaluate_script(
        chrome,
        &format!("document.getElementById('url').value = {target:?}"),
    );
    // Dejar que el script corra antes de las teclas.
    for _ in 0..50 {
        core.process().unwrap();
    }
    press(&mut core, "Enter", "Enter");
    wait_title(&mut core, "Página A");
    assert_eq!(core.tabs().len(), 3);
    assert_eq!(core.keyboard_target(), KeyboardTarget::Content);
    // 3. Clic en la "x" de la pestaña activa desde la interfaz.
    let active = core.tabs().active().unwrap().id.0;
    core.engine_mut().evaluate_script(
        chrome,
        &format!(
            "document.querySelector('[data-close=\"{active}\"]')\
             .dispatchEvent(new MouseEvent('mousedown', {{bubbles: true}}))"
        ),
    );
    wait(&mut core, "pestaña cerrada desde la interfaz", |c| {
        c.tabs().len() == 2
    });

    // --- Cerrar pestañas ---
    core.close_tab(second).unwrap();
    assert_eq!(core.tabs().len(), 1);
    assert_eq!(core.active_view(), Some(first_view));
    // Cerrar la última abre una vacía: nunca queda la ventana sin pestañas.
    core.close_tab(first).unwrap();
    assert_eq!(core.tabs().len(), 1);
    assert_ne!(core.active_view(), Some(first_view));

    // --- Diálogos de la página y listas de <select> (overlay.html real) ---
    // Navegar en seguida en la pestaña vacía recién abierta: antes se perdía
    // porque la carga inicial de about:blank la pisaba (ahora se guarda y se hace al terminar).
    assert!(core.tabs().active().unwrap().url == "about:blank");
    core.navigate(&page("controls.html")).unwrap();
    wait_title(&mut core, "Controles");
    let (_, content) = layout(size, 1.0);
    let overlay = core.overlay_view();
    // confirm(): el diálogo queda centrado sobre la página y recibe el teclado.
    let control = open_control(
        &mut core,
        "setTimeout(() => document.title = 'c:' + confirm('¿Seguro?'), 0)",
    );
    assert_eq!(
        control,
        Control::Confirm {
            message: "¿Seguro?".into()
        }
    );
    let rect = core.shown_control().unwrap().1;
    assert_eq!(rect, control_rect(&control, content, size, 1.0));
    assert_eq!(core.engine().view_rect(overlay), Some(rect));
    assert_eq!(core.keyboard_target(), KeyboardTarget::Overlay);
    // La página bajo el diálogo no recibe clics.
    click(&mut core, 20.0, 560.0);
    assert!(
        core.shown_control().is_some(),
        "un clic fuera no cierra un confirm"
    );
    // Clic real en "Aceptar" (abajo a la derecha del diálogo).
    click(&mut core, rect.x as f32 + 377.0, rect.y as f32 + 149.0);
    wait_title(&mut core, "c:true");
    wait_no_control(&mut core);
    assert_eq!(core.keyboard_target(), KeyboardTarget::Content);

    // prompt(): escribir con teclas reales reemplaza el valor por defecto y Enter acepta.
    let control = open_control(
        &mut core,
        "setTimeout(() => document.title = 'p:' + prompt('Nombre', 'Ana'), 0)",
    );
    assert_eq!(
        control,
        Control::Prompt {
            message: "Nombre".into(),
            default: "Ana".into()
        }
    );
    press(&mut core, "B", "KeyB");
    press(&mut core, "Enter", "Enter");
    wait_title(&mut core, "p:B");
    wait_no_control(&mut core);

    // alert(): Escape lo cierra y el script de la página sigue.
    open_control(
        &mut core,
        "setTimeout(() => { alert('hola\\nmundo'); document.title = 'a:ok'; }, 0)",
    );
    press(&mut core, "Escape", "Escape");
    wait_title(&mut core, "a:ok");
    wait_no_control(&mut core);

    // <select>: un clic en la página lo abre; la lista sale debajo, con su grupo.
    let select_x = content.x as f32 + 120.0;
    let select_y = content.y as f32 + 35.0;
    // Sin foco previo: Servo 0.9 cerraría la lista sola (ver SELECT_FOCUS_FIX).
    click(&mut core, select_x, select_y);
    wait(&mut core, "lista del select", |c| c.overlay_synced());
    let id = core.shown_control().unwrap().0;
    let control = core
        .controls()
        .iter()
        .find(|c| c.id == id)
        .unwrap()
        .control
        .clone();
    let Control::Select {
        rect: select_rect,
        options,
        selected,
        multiple,
    } = &control
    else {
        panic!("se esperaba un select: {control:?}");
    };
    assert!(!multiple);
    assert_eq!(selected, &vec![0]);
    let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["Uno", "Dos", "Tres", "Cuatro"]);
    assert_eq!(options[2].group.as_deref(), Some("Más"));
    assert!(options[3].disabled);
    assert_eq!((select_rect.x, select_rect.y), (20, 20));
    let rect = core.shown_control().unwrap().1;
    assert_eq!(
        rect.y,
        content.y + 50,
        "la lista va justo debajo del select"
    );
    // Flechas + Enter eligen "Tres" (salta el encabezado del grupo).
    press(&mut core, "ArrowDown", "ArrowDown");
    press(&mut core, "ArrowDown", "ArrowDown");
    press(&mut core, "Enter", "Enter");
    wait_title(&mut core, "sel:Tres");
    wait_no_control(&mut core);
    // Un clic fuera de la lista la cierra sin cambiar la opción.
    click(&mut core, select_x, select_y);
    wait(&mut core, "lista abierta otra vez", |c| c.overlay_synced());
    click(&mut core, 600.0, 500.0);
    wait_no_control(&mut core);
    for _ in 0..50 {
        core.process().unwrap();
    }
    assert_eq!(active_title(&core), "sel:Tres");

    // --- Menú contextual (clic derecho) ---
    // En una zona vacía: atrás/adelante/recargar; Escape lo cierra.
    let (px, py) = (content.x as f32 + 400.0, content.y as f32 + 100.0);
    click_with(&mut core, MouseButton::Right, px, py);
    wait(&mut core, "menú contextual", |c| c.overlay_synced());
    let (id, rect) = core.shown_control().unwrap();
    let control = core
        .controls()
        .iter()
        .find(|c| c.id == id)
        .unwrap()
        .control
        .clone();
    let Control::ContextMenu {
        items, link_url, ..
    } = &control
    else {
        panic!("se esperaba un menú: {control:?}");
    };
    assert!(link_url.is_none());
    assert!(items.contains(&MenuItem::Action {
        action: MenuAction::Reload,
        enabled: true
    }));
    assert_eq!(
        (rect.x, rect.y),
        (px as i32, py as i32),
        "el menú sale en el puntero"
    );
    assert_eq!(core.keyboard_target(), KeyboardTarget::Overlay);
    press(&mut core, "Escape", "Escape");
    wait_no_control(&mut core);
    // Sobre un enlace: "Abrir enlace en pestaña nueva" abre una pestaña de Nexus.
    let tabs_before = core.tabs().len();
    let controls_tab = core.tabs().active().unwrap().id;
    click_with(
        &mut core,
        MouseButton::Right,
        content.x as f32 + 40.0,
        content.y as f32 + 92.0,
    );
    wait(&mut core, "menú del enlace", |c| c.overlay_synced());
    let id = core.shown_control().unwrap().0;
    let control = core
        .controls()
        .iter()
        .find(|c| c.id == id)
        .unwrap()
        .control
        .clone();
    let Control::ContextMenu {
        items, link_url, ..
    } = &control
    else {
        panic!("se esperaba un menú: {control:?}");
    };
    assert!(
        link_url.as_deref().is_some_and(|u| u.ends_with("/a.html")),
        "{link_url:?}"
    );
    assert_eq!(
        items.first(),
        Some(&MenuItem::Action {
            action: MenuAction::OpenLinkInNewTab,
            enabled: true
        })
    );
    press(&mut core, "ArrowDown", "ArrowDown");
    press(&mut core, "Enter", "Enter");
    wait_no_control(&mut core);
    assert_eq!(core.tabs().len(), tabs_before + 1);
    wait_title(&mut core, "Página A");
    let new_tab = core.tabs().active().unwrap().id;
    core.close_tab(new_tab).unwrap();
    core.switch_tab(controls_tab);
    wait_title(&mut core, "sel:Tres");

    // --- Selector de color ---
    click(&mut core, content.x as f32 + 50.0, content.y as f32 + 145.0);
    wait(&mut core, "selector de color", |c| c.overlay_synced());
    let id = core.shown_control().unwrap().0;
    let control = core
        .controls()
        .iter()
        .find(|c| c.id == id)
        .unwrap()
        .control
        .clone();
    assert!(
        matches!(
            control,
            Control::ColorPicker {
                current: Some(Rgb {
                    r: 0x33,
                    g: 0x66,
                    b: 0x99
                }),
                ..
            }
        ),
        "{control:?}"
    );
    // El campo hexadecimal tiene el foco y su texto seleccionado: escribir lo reemplaza.
    for (k, code) in [
        ("f", "KeyF"),
        ("f", "KeyF"),
        ("0", "Digit0"),
        ("0", "Digit0"),
        ("0", "Digit0"),
        ("0", "Digit0"),
    ] {
        press(&mut core, k, code);
    }
    press(&mut core, "Enter", "Enter");
    wait_title(&mut core, "col:#ff0000");
    wait_no_control(&mut core);

    // --- Selector de archivos (la ventana abre el diálogo del sistema) ---
    click(&mut core, content.x as f32 + 40.0, content.y as f32 + 202.0);
    wait(&mut core, "pedido de archivos", |c| {
        c.file_request().is_some()
    });
    assert!(
        core.shown_control().is_none(),
        "no usa la vista de diálogos"
    );
    let (id, control) = core.file_request().map(|(i, c)| (i, c.clone())).unwrap();
    assert!(matches!(
        control,
        Control::FilePicker {
            multiple: false,
            directory: false,
            ..
        }
    ));
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/a.html");
    core.answer_files(id, vec![file.canonicalize().unwrap()]);
    wait_title(&mut core, "file:a.html");
    assert!(core.controls().is_empty());
    // Cancelar deja el archivo que ya tenía.
    click(&mut core, content.x as f32 + 40.0, content.y as f32 + 202.0);
    wait(&mut core, "pedido de archivos otra vez", |c| {
        c.file_request().is_some()
    });
    let id = core.file_request().unwrap().0;
    core.answer_files(id, Vec::new());
    for _ in 0..50 {
        core.process().unwrap();
    }
    assert!(core.controls().is_empty());
    assert_eq!(active_title(&core), "file:a.html");

    // --- target="_blank", window.open y bloqueo de ventanas emergentes ---
    core.navigate(&page("popup.html")).unwrap();
    wait_title(&mut core, "Ventanas");
    let opener_tab = core.tabs().active().unwrap().id;
    let opener = core.active_view().unwrap();
    let tabs_before = core.tabs().len();
    // Sin clic ni tecla del usuario: bloqueada, y la página recibe null.
    core.engine_mut().evaluate_script(
        opener,
        "setTimeout(() => document.title = 'sin gesto:' + (window.open('a.html') ? 'ventana' : 'null'), 0)",
    );
    wait_title(&mut core, "sin gesto:null");
    assert_eq!(core.tabs().len(), tabs_before);
    assert_eq!(core.blocked_popups(opener), 1);
    // Clic en un enlace target="_blank": pestaña nueva de Nexus, activa, con su propio historial.
    click(&mut core, content.x as f32 + 60.0, content.y as f32 + 32.0);
    wait(&mut core, "pestaña del enlace", |c| {
        c.tabs().len() == tabs_before + 1
    });
    wait_title(&mut core, "Página B");
    let popup = core.tabs().active().unwrap().clone();
    assert!(popup.url.ends_with("/b.html"), "{}", popup.url);
    assert_ne!(popup.view, opener);
    assert!(
        !core.engine().can_go_back(popup.view),
        "la pestaña nueva no hereda historial"
    );
    core.close_tab(popup.id).unwrap();
    // Al cerrar la pestaña nueva se vuelve a la que la abrió (no a la vecina).
    assert_eq!(core.tabs().active().unwrap().id, opener_tab);
    wait_title(&mut core, "sin gesto:null");
    // window.open dentro de un clic: se permite.
    click(&mut core, content.x as f32 + 100.0, content.y as f32 + 85.0);
    wait(&mut core, "pestaña de window.open", |c| {
        c.tabs().len() == tabs_before + 1
    });
    wait_title(&mut core, "Página A");
    let popup = core.tabs().active().unwrap().id;
    core.close_tab(popup).unwrap();
    assert_eq!(core.tabs().active().unwrap().id, opener_tab);
    wait_title(&mut core, "w:ventana");
    // Un clic vale para una sola ventana: la segunda se bloquea.
    click(
        &mut core,
        content.x as f32 + 100.0,
        content.y as f32 + 135.0,
    );
    wait(&mut core, "una sola pestaña nueva", |c| {
        c.tabs().len() == tabs_before + 1
    });
    wait_title(&mut core, "Página A");
    for _ in 0..50 {
        core.process().unwrap();
    }
    assert_eq!(core.tabs().len(), tabs_before + 1);
    assert_eq!(core.blocked_popups(opener), 2);
    let popup = core.tabs().active().unwrap().id;
    core.close_tab(popup).unwrap();
    core.switch_tab(opener_tab);
    wait_title(&mut core, "dos:si,no");

    // --- Seguridad: las páginas no llegan a nexus.internal ---
    let page_view = core.active_view().unwrap();
    let tabs_before = core.tabs().len();
    // fetch al canal IPC desde una página normal: 403 (o error de red), sin mensaje.
    core.engine_mut().evaluate_script(
        page_view,
        "fetch('https://nexus.internal/ipc?m=' + encodeURIComponent('{\\\"type\\\":\\\"new_tab\\\"}'))\
           .then(r => document.title = 'ipc:' + r.status, () => document.title = 'ipc:bloqueado')",
    );
    wait(&mut core, "respuesta del fetch", |c| {
        active_title(c).starts_with("ipc:")
    });
    let title = active_title(&core);
    assert!(title == "ipc:403" || title == "ipc:bloqueado", "{title}");
    // La interfaz dentro de un <iframe> de la página tampoco carga ni manda nada.
    core.engine_mut().evaluate_script(
        page_view,
        "var f = document.createElement('iframe'); f.src = 'https://nexus.internal/chrome.html';\
         document.body.appendChild(f); document.title = 'iframe:puesto';",
    );
    wait_title(&mut core, "iframe:puesto");
    for _ in 0..200 {
        core.process().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(core.tabs().len(), tabs_before, "nada abrió pestañas");
    // Una vista privilegiada no puede navegar fuera de nexus.internal.
    let chrome = core.chrome_view();
    let chrome_title = core.engine().page_title(chrome);
    assert!(core.engine_mut().navigate(chrome, &page("a.html")).is_err());
    // Ni desde un script dentro de la interfaz (location / enlaces).
    core.engine_mut()
        .evaluate_script(chrome, &format!("location.href = {:?}", page("a.html")));
    for _ in 0..200 {
        core.process().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        core.engine().page_title(chrome),
        chrome_title,
        "la interfaz no se fue a otra página"
    );
    // Una página web no puede llevar a un archivo local.
    let web = serve_http(
        "<!DOCTYPE html><html><head><meta charset=utf-8><title>Web</title></head><body>web</body></html>"
            .into(),
    );
    core.navigate(&web).unwrap();
    wait_title(&mut core, "Web");
    let web_view = core.active_view().unwrap();
    core.engine_mut()
        .evaluate_script(web_view, &format!("location.href = {:?}", page("a.html")));
    for _ in 0..300 {
        core.process().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        active_title(&core),
        "Web",
        "la web no pudo abrir un archivo local"
    );
    assert!(core
        .tabs()
        .active()
        .unwrap()
        .url
        .starts_with("http://127.0.0.1"));
    // Y la interfaz sigue funcionando (sus mensajes llegan).
    core.navigate(&page("popup.html")).unwrap();
    wait_title(&mut core, "Ventanas");

    // --- Tooltips (title) ---
    core.handle_input(InputEvent::MouseMove {
        x: content.x as f32 + 60.0,
        y: content.y as f32 + 200.0,
    });
    wait(&mut core, "tooltip", |c| c.shown_tooltip().is_some());
    let (text, rect) = core.shown_tooltip().unwrap();
    assert_eq!(text, "Ayuda de prueba: ñandú");
    assert!(
        rect.x > content.x + 60 && rect.y > content.y + 200,
        "debajo y a la derecha del puntero"
    );
    assert_eq!(core.engine().view_rect(core.tooltip_view()), Some(rect));
    // Al mover el ratón se quita; donde no hay title no vuelve a salir.
    core.handle_input(InputEvent::MouseMove {
        x: content.x as f32 + 600.0,
        y: content.y as f32 + 400.0,
    });
    assert!(core.shown_tooltip().is_none());
    let until = Instant::now() + Duration::from_millis(900);
    while Instant::now() < until {
        core.process().unwrap();
        assert!(core.shown_tooltip().is_none(), "sin title no hay tooltip");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Los botones de la interfaz también tienen el suyo (Atrás, en la barra).
    core.handle_input(InputEvent::MouseMove { x: 22.0, y: 61.0 });
    wait(&mut core, "tooltip de la interfaz", |c| {
        c.shown_tooltip().is_some()
    });
    assert_eq!(core.shown_tooltip().unwrap().0, "Atrás (Alt+←)");
    core.handle_input(InputEvent::MouseMove {
        x: content.x as f32 + 600.0,
        y: content.y as f32 + 400.0,
    });

    // --- Las pestañas inactivas no reciben teclas ---
    click(
        &mut core,
        content.x as f32 + 100.0,
        content.y as f32 + 255.0,
    );
    press(&mut core, "x", "KeyX");
    wait_title(&mut core, "k:x");
    core.open_tab(&page("a.html")).unwrap();
    wait_title(&mut core, "Página A");
    press(&mut core, "y", "KeyY");
    press(&mut core, "z", "KeyZ");
    let other = core.tabs().active().unwrap().id;
    core.close_tab(other).unwrap();
    core.switch_tab(opener_tab);
    wait_title(&mut core, "k:x");
    // Texto en español como lo entrega el sistema (tecla muerta ya compuesta, AltGr).
    for ch in ["ñ", "á", "Ü", "€", "@", "¿"] {
        press(&mut core, ch, "Unidentified");
    }
    wait_title(&mut core, "k:xñáÜ€@¿");

    // --- Abrir y cerrar pestañas no debe acumular memoria sin límite ---
    let rss = || {
        let statm = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        let pages: u64 = statm
            .split_whitespace()
            .nth(1)
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        pages * 4096 / (1024 * 1024)
    };
    let cycle = |core: &mut Core, n: usize| {
        for _ in 0..n {
            let id = core.open_tab(&page("a.html")).unwrap();
            wait_title(core, "Página A");
            core.close_tab(id).unwrap();
        }
        core.switch_tab(opener_tab);
        for _ in 0..100 {
            core.process().unwrap();
        }
    };
    cycle(&mut core, 5); // calentar cachés
    let before = rss();
    cycle(&mut core, 20);
    let after = rss();
    eprintln!("[memoria] 20 pestañas abiertas y cerradas: {before} MB -> {after} MB");
    if cfg!(target_os = "linux") {
        assert!(
            after < before + 150,
            "la memoria creció demasiado: {before} MB -> {after} MB"
        );
    }

    // --- Fotos que cargan tarde no mueven lo que se está viendo (anclaje de scroll) ---
    // Servo 0.9 no tiene anclaje de scroll (overflow-anchor solo existe en Gecko):
    // sin el arreglo, el ancla bajaría 2000 px al llegar las 10 fotos de 200 px.
    core.navigate(&page("scroll-anchor.html")).unwrap();
    wait_title(&mut core, "Fotos");
    let view = core.active_view().unwrap();
    core.engine_mut().evaluate_script(
        view,
        "var m = document.getElementById('marker'); scrollTo(0, m.offsetTop - 50);\
         setTimeout(medir, 100);",
    );
    wait_title(&mut core, "top:50");
    core.engine_mut()
        .evaluate_script(view, "cargarFotos(); setTimeout(medir, 600);");
    wait(&mut core, "medida tras cargar las fotos", |c| {
        active_title(c).starts_with("top:") && active_title(c) != "top:50"
            || c.tabs().active().unwrap().title == "top:50" && c.engine().page_title(view).is_some()
    });
    let settle = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < settle {
        core.process().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    core.engine_mut().evaluate_script(view, "medir()");
    let settle = Instant::now() + Duration::from_millis(400);
    while Instant::now() < settle {
        core.process().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let top: i32 = active_title(&core)
        .trim_start_matches("top:")
        .parse()
        .unwrap_or(i32::MAX);
    assert!(
        (top - 50).abs() <= 2,
        "el ancla se movió: top={top} (esperado 50)"
    );

    // --- Cambio de tamaño ---
    let new_size = PixelSize {
        width: 1100,
        height: 700,
    };
    core.resize(new_size);
    let (chrome_rect, content_rect) = layout(new_size, 1.0);
    assert_eq!(core.engine().view_rect(chrome), Some(chrome_rect));
    let active = core.active_view().unwrap();
    assert_eq!(core.engine().view_rect(active), Some(content_rect));
    core.set_scale_factor(2.0);
    let (_, content_2x) = layout(new_size, 2.0);
    assert_eq!(core.engine().view_rect(active), Some(content_2x));

    // El ratón sobre la interfaz no llega a la página (y al revés).
    core.handle_input(InputEvent::MouseButton {
        button: nexus_engine::MouseButton::Left,
        pressed: true,
        x: 50.0,
        y: 10.0,
    });
    assert_eq!(core.keyboard_target(), KeyboardTarget::Chrome);
    core.handle_input(InputEvent::MouseButton {
        button: nexus_engine::MouseButton::Left,
        pressed: true,
        x: 50.0,
        y: 400.0,
    });
    assert_eq!(core.keyboard_target(), KeyboardTarget::Content);
}
