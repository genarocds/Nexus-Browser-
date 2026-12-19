# CLAUDE.md — Nexus Browser

Guía para agentes que trabajan en este repo.

## Reglas del proyecto

- **Servo es el único motor de producción.** No sustituir por WebView2, Chromium ni Gecko.
- El prototipo `apps/desktop` (Tauri, WebView del sistema) **no es Servo**. No borrarlo
  hasta que el shell de Servo lo reemplace con las mismas funciones.
- Solo `crates/nexus-engine-servo` puede depender de `servo`. La UI usa `nexus_engine`.
- Nada de implementaciones falsas: si algo no está hecho, se dice en README/ROADMAP.
- No empezar AdBlock, contraseñas ni descargas hasta validar el renderizado con Servo.
- Actualizar siempre `README.md`, `docs/ROADMAP.md` y este archivo cuando cambie el estado.
- Trabajo nuevo en ramas `feature/*`; no fusionar a `main` sin que lo pida el dueño.

## Validación antes de cada commit

```bash
cargo fmt --all --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
cargo test -p nexus-engine-servo --features servo   # si tocaste el motor
cargo clippy -p nexus-engine-servo -p nexus-desktop-servo \
  --features nexus-engine-servo/servo,nexus-desktop-servo/servo --all-targets
```

## Datos útiles

- Servo fijado en `=0.9.0`. Necesita Rust ≥ 1.88. Un solo `Servo` por proceso, hilo principal.
- `rusqlite` debe coincidir con el de Servo (hoy 0.38): solo puede enlazarse un SQLite.
- `Cargo.lock` fija `rmp = 0.8.14` porque `adblock 0.8.12` no compila con `rmp 0.8.15`.
- Linux sin pantalla: la prueba de Servo usa `SoftwareRenderingContext`, no necesita X.
  Para probar el shell con ventana: `xvfb-run -a ./target/debug/nexus-servo URL --screenshot x.png`.
- `apps/desktop-servo` usa `required-features = ["servo"]`: sin la feature no se compila,
  así `cargo check --workspace` sigue rápido.
- Servo admite una sola instancia por proceso: todas las pruebas con Servo van en una sola
  función `#[test]` que reutiliza el motor.
- Antes de mandar clics en pruebas, esperar un cuadro pintado después de la carga.
- Convención de la rueda: `dy` positivo = subir (igual que winit y Servo).
