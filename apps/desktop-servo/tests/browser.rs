//! Pruebas del navegador completo con Servo real (sin ventana):
//! interfaz renderizada por Servo, pestañas, navegación, historial y tamaño.
//! Servo admite una sola instancia por proceso: todo va en una sola prueba.
#![cfg(feature = "servo")]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use nexus_desktop_servo::{control_rect, layout, BrowserCore, KeyboardTarget, TITLE_SETTLE};
use nexus_engine::{Control, InputEvent, Modifiers, MouseButton, PixelSize, Waker, WebEngine};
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
    core.handle_input(InputEvent::MouseMove { x, y });
    for pressed in [true, false] {
        core.handle_input(InputEvent::MouseButton {
            button: MouseButton::Left,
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
    // La pestaña vacía recién abierta debe terminar de cargar about:blank antes.
    let settle = Instant::now() + Duration::from_millis(500);
    while Instant::now() < settle {
        core.process().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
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
    // Un clic dentro del diálogo llega a overlay.html en sus coordenadas.
    // (Sin ventana todas las vistas comparten un contexto de dibujo y overlay.html
    // se maqueta al tamaño de la página, así que sus botones no quedan donde en la
    // ventana real: aquí se comprueba el enrutado del clic y se acepta con Enter.)
    core.engine_mut().evaluate_script(
        overlay,
        "document.addEventListener('mousedown', \
         e => document.title = 'md:' + e.clientX + ',' + e.clientY, true)",
    );
    for _ in 0..50 {
        core.process().unwrap();
    }
    click(&mut core, rect.x as f32 + 377.0, rect.y as f32 + 149.0);
    wait(&mut core, "clic dentro del diálogo", |c| {
        c.engine().page_title(overlay).as_deref() == Some("md:377,149")
    });
    assert_eq!(core.keyboard_target(), KeyboardTarget::Overlay);
    press(&mut core, "Enter", "Enter");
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
