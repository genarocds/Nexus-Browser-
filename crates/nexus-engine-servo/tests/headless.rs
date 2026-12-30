//! Pruebas reales de Servo sin ventana. Servo admite una sola instancia por
//! proceso, así que todo va en una prueba que reutiliza el mismo motor.
#![cfg(feature = "servo")]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use nexus_engine::{
    ClipboardAction, EngineEvent, InputEvent, Modifiers, MouseButton, PixelSize, Rect, ViewId,
    Waker, WebEngine,
};
use nexus_engine_servo::ServoEngine;

#[derive(Clone)]
struct NoopWaker;
impl Waker for NoopWaker {
    fn clone_box(&self) -> Box<dyn Waker> {
        Box::new(self.clone())
    }
    fn wake(&self) {}
}

const RECT: Rect = Rect {
    x: 0,
    y: 0,
    width: 320,
    height: 240,
};

const TIMEOUT: Duration = Duration::from_secs(60);

fn spin_until(
    engine: &mut ServoEngine,
    mut done: impl FnMut(&EngineEvent) -> bool,
) -> Vec<EngineEvent> {
    let deadline = Instant::now() + TIMEOUT;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        engine.spin();
        for e in engine.drain_events() {
            let stop = done(&e);
            seen.push(e);
            if stop {
                return seen;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("Servo no terminó a tiempo. Eventos: {seen:?}");
}

fn wait_title(engine: &mut ServoEngine, view: ViewId, want: &str) {
    spin_until(
        engine,
        |e| matches!(e, EngineEvent::TitleChanged { view: v, title: Some(t) } if *v == view && t == want),
    );
}

/// Espera a que termine la carga y a que llegue un cuadro pintado después,
/// para que Servo pueda resolver en qué elemento cae cada clic.
/// La página debe cambiar algo en `onload` (ver `READY`).
fn load_and_wait_frame(engine: &mut ServoEngine) {
    let mut loaded = false;
    spin_until(engine, |e| {
        if matches!(e, EngineEvent::LoadFinished { .. }) {
            loaded = true;
        }
        loaded && matches!(e, EngineEvent::FrameReady { .. })
    });
}

const READY: &str =
    "onload='requestAnimationFrame(()=>document.body.style.background=`rgb(1,2,3)`)'";

fn key(engine: &mut ServoEngine, view: ViewId, k: &str, code: &str) {
    for pressed in [true, false] {
        engine.handle_input(
            view,
            InputEvent::Key {
                key: k.into(),
                code: code.into(),
                pressed,
                repeat: false,
                modifiers: Modifiers::default(),
            },
        );
        engine.spin();
    }
}

/// Espera a que el título actual de la página sea `want` (mira el estado, no los eventos).
fn wait_page_title(engine: &mut ServoEngine, view: ViewId, want: &str) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        engine.spin();
        engine.drain_events();
        let title = engine.servo_view(view).and_then(|v| v.page_title());
        if title.as_deref() == Some(want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "título {want:?} no llegó; quedó {title:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn clipboard(engine: &mut ServoEngine, view: ViewId, action: ClipboardAction) {
    engine.handle_input(view, InputEvent::Clipboard(action));
    engine.spin();
}

fn check_clipboard(engine: &mut ServoEngine) {
    // Copiar de #a, pegar en #b, cortar de #b y volver a pegar.
    // El título muestra el contenido de #b.
    let html = format!(
        "data:text/html,<title>listo</title><body style='margin:0' {READY}>\
        <input id=a value=hola><input id=b>\
        <script>const a=document.getElementById('a'),b=document.getElementById('b');\
        a.addEventListener('copy',()=>{{document.title='copiado';setTimeout(()=>b.focus())}});\
        b.addEventListener('input',()=>document.title='b:'+b.value);\
        addEventListener('load',()=>{{a.focus();a.select();}});\
        </script>"
    );
    let view = engine.create_view(&html, RECT).unwrap();
    engine.set_focus(view, true);
    load_and_wait_frame(engine);
    engine.evaluate_script(
        view,
        "document.getElementById('a').focus(); document.getElementById('a').select()",
    );
    clipboard(engine, view, ClipboardAction::Copy);
    wait_page_title(engine, view, "copiado");
    for _ in 0..50 {
        engine.spin();
        std::thread::sleep(Duration::from_millis(2));
    }
    clipboard(engine, view, ClipboardAction::Paste);
    wait_page_title(engine, view, "b:hola");
    engine.evaluate_script(view, "document.getElementById('b').select()");
    for _ in 0..50 {
        engine.spin();
        std::thread::sleep(Duration::from_millis(2));
    }
    clipboard(engine, view, ClipboardAction::Cut);
    wait_page_title(engine, view, "b:");
    clipboard(engine, view, ClipboardAction::Paste);
    wait_page_title(engine, view, "b:hola");
    engine.close_view(view);
}

fn check_cursor(engine: &mut ServoEngine) {
    // Al mover el ratón sobre la página, Servo informa el cursor y llega como
    // `EngineEvent::CursorChanged`. Sin ventana (SoftwareRenderingContext) Servo 0.9
    // solo informó `Default`, incluso con `cursor:crosshair`; la forma real se
    // verifica con ventana (ver docs/ROADMAP.md).
    let html = format!(
        "data:text/html,<title>c</title><body style='margin:0' {READY}>\
        <div style='height:200px;cursor:crosshair'>cruz</div>"
    );
    let view = engine.create_view(&html, RECT).unwrap();
    load_and_wait_frame(engine);
    let deadline = Instant::now() + TIMEOUT;
    let mut step = 0.0;
    loop {
        engine.handle_input(
            view,
            InputEvent::MouseMove {
                x: 50.0 + step,
                y: 50.0,
            },
        );
        step = 1.0 - step;
        engine.spin();
        let got = engine
            .drain_events()
            .into_iter()
            .any(|e| matches!(e, EngineEvent::CursorChanged { view: v, .. } if v == view));
        if got {
            break;
        }
        assert!(Instant::now() < deadline, "no llegó ningún CursorChanged");
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.close_view(view);
}

fn check_render(engine: &mut ServoEngine) {
    let html = "data:text/html,<title>Nexus</title><body style='margin:0;background:rgb(255,0,0)'>";
    let view = engine.create_view(html, RECT).unwrap();
    let events = spin_until(engine, |e| matches!(e, EngineEvent::LoadFinished { .. }));
    assert!(events
        .iter()
        .any(|e| matches!(e, EngineEvent::UrlChanged { .. })));

    let shot: Rc<RefCell<Option<servo::RgbaImage>>> = Rc::default();
    let slot = shot.clone();
    engine
        .servo_view(view)
        .unwrap()
        .take_screenshot(None, move |r| {
            *slot.borrow_mut() = Some(r.expect("captura"))
        });
    let deadline = Instant::now() + TIMEOUT;
    while shot.borrow().is_none() {
        assert!(Instant::now() < deadline, "la captura no llegó");
        engine.spin();
        std::thread::sleep(Duration::from_millis(2));
    }
    let image = shot.borrow_mut().take().unwrap();
    let px = image.get_pixel(image.width() / 2, image.height() / 2).0;
    assert_eq!(
        &px[..3],
        &[255, 0, 0],
        "se esperaba fondo rojo, llegó {px:?}"
    );
    let title = engine.servo_view(view).unwrap().page_title();
    assert_eq!(title.as_deref(), Some("Nexus"));
    engine.close_view(view);
}

fn check_click_and_typing(engine: &mut ServoEngine) {
    // Un campo que ocupa toda la página; el título refleja lo que se escribe.
    let html = format!(
        "data:text/html,<title>listo</title><body style='margin:0' {READY}>\
        <input id=i style='position:absolute;inset:0;width:100%;height:100%;font-size:40px' \
        oninput='document.title=\"t:\"+this.value'>"
    );
    let view = engine.create_view(&html, RECT).unwrap();
    load_and_wait_frame(engine);

    engine.handle_input(view, InputEvent::MouseMove { x: 100.0, y: 100.0 });
    for pressed in [true, false] {
        engine.handle_input(
            view,
            InputEvent::MouseButton {
                button: MouseButton::Left,
                pressed,
                x: 100.0,
                y: 100.0,
            },
        );
        engine.spin();
    }
    key(engine, view, "h", "KeyH");
    key(engine, view, "i", "KeyI");
    wait_title(engine, view, "t:hi");
    key(engine, view, "Backspace", "Backspace");
    wait_title(engine, view, "t:h");
    // Caracteres compuestos (´ + a, Alt+164): llegan como carácter, sin tecla física.
    key(engine, view, "ñ", "Unidentified");
    key(engine, view, "á", "Unidentified");
    wait_title(engine, view, "t:hñá");
    engine.close_view(view);
}

fn check_wheel(engine: &mut ServoEngine) {
    // El título refleja cuánto bajó la página.
    let html = format!(
        "data:text/html,<title>y:0</title><body style='margin:0;height:20000px' {READY}>\\
        <script>addEventListener('scroll',()=>document.title='y:'+Math.round(scrollY))</script>"
    );
    let view = engine.create_view(&html, RECT).unwrap();
    load_and_wait_frame(engine);
    engine.handle_input(view, InputEvent::MouseMove { x: 100.0, y: 100.0 });

    let scroll_y = |e: &EngineEvent| match e {
        EngineEvent::TitleChanged { title: Some(t), .. } => {
            t.strip_prefix("y:").and_then(|n| n.parse::<f64>().ok())
        }
        _ => None,
    };
    let wheel = |engine: &mut ServoEngine, dy: f64, lines: bool| {
        engine.handle_input(
            view,
            InputEvent::Wheel {
                dx: 0.0,
                dy,
                lines,
                x: 100.0,
                y: 100.0,
                modifiers: Modifiers::default(),
            },
        );
    };

    // Píxeles: dy negativo = bajar (convención de Servo y winit).
    wheel(engine, -300.0, false);
    let mut px = 0.0;
    spin_until(engine, |e| {
        px = scroll_y(e).unwrap_or(px);
        px >= 300.0
    });

    // Rueda de ratón: 3 líneas deben bajar al menos 3 × 76 px más
    // (antes de la corrección bajaban 3 px).
    wheel(engine, -3.0, true);
    let target = px + 3.0 * 76.0;
    let mut y = px;
    spin_until(engine, |e| {
        y = scroll_y(e).unwrap_or(y);
        y >= target
    });
    engine.close_view(view);
}

#[test]
fn servo_renderiza_y_recibe_entrada() {
    let size = PixelSize {
        width: 320,
        height: 240,
    };
    let mut engine = ServoEngine::new_headless(size, Box::new(NoopWaker)).unwrap();
    check_render(&mut engine);
    check_click_and_typing(&mut engine);
    check_wheel(&mut engine);
    check_clipboard(&mut engine);
    check_cursor(&mut engine);
}
