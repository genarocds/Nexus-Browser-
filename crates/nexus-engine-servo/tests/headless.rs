//! Prueba real de Servo sin ventana: carga una página, espera a que termine
//! y comprueba el color de los píxeles renderizados.
#![cfg(feature = "servo")]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use nexus_engine::{EngineEvent, PixelSize, WebEngine};
use nexus_engine_servo::ServoEngine;
use servo::EventLoopWaker;

#[derive(Clone)]
struct NoopWaker;
impl EventLoopWaker for NoopWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {}
}

fn spin_until(
    engine: &mut ServoEngine,
    mut done: impl FnMut(&EngineEvent) -> bool,
) -> Vec<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs(60);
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

#[test]
fn renderiza_una_pagina_local_y_reporta_eventos() {
    let size = PixelSize {
        width: 320,
        height: 240,
    };
    let mut engine = ServoEngine::new_headless(size, Box::new(NoopWaker)).unwrap();
    let html = "data:text/html,<title>Nexus</title><body style='margin:0;background:rgb(255,0,0)'>";
    let view = engine.create_view(html).unwrap();

    let events = spin_until(&mut engine, |e| {
        matches!(e, EngineEvent::LoadFinished { .. })
    });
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
    let deadline = Instant::now() + Duration::from_secs(60);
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
}
