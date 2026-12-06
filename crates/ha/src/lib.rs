pub mod client;
pub mod recipes_seed;
pub mod shadow;
pub mod simulator;

pub use shadow::{ShadowAction, ShadowBackend};

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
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
        if s.eq_ignore_ascii_case("unknown")
            || s.eq_ignore_ascii_case("unavailable")
            || s.is_empty()
        {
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

    /// Age of this reading in seconds based on `last_changed`, or None if unparseable.
    pub fn age_seconds(&self, now: DateTime<Utc>) -> Option<i64> {
        let ts = DateTime::parse_from_rfc3339(self.last_changed.as_deref()?)
            .ok()?
            .with_timezone(&Utc);
        Some((now - ts).num_seconds().max(0))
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

    /// Set a `number.*` or `input_number.*` entity value (e.g. dosing pump volume in mL).
    async fn set_number(&self, entity_id: &str, value: f64) -> Result<()>;

    /// Trigger a `button.*`, `input_button.*`, or `script.*` entity (e.g. start dosing pump).
    async fn press_button(&self, entity_id: &str) -> Result<()>;

    /// Write a string to an `input_text.*` helper (used for the external HA CS-617 dead-man watchdog).
    async fn set_input_text(&self, entity_id: &str, value: &str) -> Result<()>;

    /// Control a Home Assistant `climate.*` AC / HVAC entity (hvac_mode + optional target °C).
    async fn set_climate(
        &self,
        _entity_id: &str,
        _hvac_mode: &str,
        _temperature_c: Option<f64>,
    ) -> Result<()> {
        Ok(())
    }

    /// Control a Home Assistant `humidifier.*` / dehumidifier or `switch.*` entity.
    async fn set_humidifier(
        &self,
        _entity_id: &str,
        _on: bool,
        _target_rh: Option<f64>,
    ) -> Result<()> {
        Ok(())
    }

    /// Control a Home Assistant `fan.*`, `number.*`, or `switch.*` ventilation / circulation fan (0..=100%).
    async fn set_fan_percentage(&self, _entity_id: &str, _percentage: u8) -> Result<()> {
        Ok(())
    }

    /// Control a Home Assistant `light.*` or `number.*` canopy fixture (on/off + brightness 0..=100%).
    async fn set_light_brightness_pct(
        &self,
        _entity_id: &str,
        _on: bool,
        _brightness_pct: u8,
    ) -> Result<()> {
        Ok(())
    }

    /// Search available HA entities by substring and optional domain.
    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>>;

    /// Send a persistent notification or target service (e.g. `notify.mobile_app_phone`).
    async fn notify(&self, target: Option<&str>, title: &str, message: &str) -> Result<()>;

    /// Check connectivity to the backend.
    async fn health_check(&self) -> Result<bool>;
}
