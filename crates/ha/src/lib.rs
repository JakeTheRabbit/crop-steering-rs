pub mod client;
pub mod simulator;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityState {
    pub entity_id: String,
    pub state: String,
    pub unit_of_measurement: Option<String>,
    pub friendly_name: Option<String>,
    pub last_changed: Option<String>,
}

impl EntityState {
    pub fn as_f64(&self) -> Option<f64> {
        let s = self.state.trim();
        if s.eq_ignore_ascii_case("unknown") || s.eq_ignore_ascii_case("unavailable") || s.is_empty() {
            return None;
        }
        s.parse::<f64>().ok().filter(|v| v.is_finite())
    }

    pub fn is_on(&self) -> Option<bool> {
        match self.state.trim().to_ascii_lowercase().as_str() {
            "on" | "open" | "true" | "1" => Some(true),
            "off" | "closed" | "false" | "0" => Some(false),
            _ => None, // fail-closed: unknown/unavailable -> None
        }
    }
}

#[async_trait]
pub trait HardwareBackend: Send + Sync {
    fn is_demo(&self) -> bool;

    /// Read a single entity state. Returns `Ok(None)` if not found / unavailable.
    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>>;

    /// Switch an entity (`switch.*`, `valve.*`, `input_boolean.*`) ON or OFF and
    /// prove via readback that it reached the requested state.
    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool>;

    /// Search available HA entities by substring and optional domain.
    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>>;

    /// Send a persistent notification or alert.
    async fn notify(&self, title: &str, message: &str) -> Result<()>;

    /// Check connectivity to the backend.
    async fn health_check(&self) -> Result<bool>;
}
