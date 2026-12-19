//! Tipos compartidos por todos los crates.
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabId(pub u64);
#[derive(Debug, thiserror::Error)]
pub enum NexusError {
    #[error("URL inválida: {0}")]
    InvalidUrl(String),
    #[error("error de motor: {0}")]
    Engine(String),
    #[error("error de almacenamiento: {0}")]
    Storage(String),
}
pub type Result<T> = std::result::Result<T, NexusError>;
