//! Motor de renderizado de Nexus basado en Servo 0.9.
//!
//! Todo el código que toca la API de Servo vive aquí. El resto del proyecto
//! habla con este crate solo a través de `nexus_engine::WebEngine`.
//!
//! Sin la feature `servo` este crate compila vacío (ver Cargo.toml).

#[cfg(feature = "servo")]
mod engine;
#[cfg(feature = "servo")]
pub use engine::ServoEngine;
