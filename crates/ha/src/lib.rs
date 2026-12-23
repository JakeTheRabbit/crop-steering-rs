pub mod client;
pub mod clock;
pub mod offline;
pub mod recipes_seed;
pub mod shadow;
pub mod simulator;

pub use offline::NotConnected;
pub use shadow::{ShadowAction, ShadowBackend};

use anyhow::{Result, bail};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityState {
    pub entity_id: String,
    pub state: String,
    pub unit_of_measurement: Option<String>,
    pub friendly_name: Option<String>,
    pub last_changed: Option<String>,
    #[serde(default)]
    pub last_updated: Option<String>,
    /// When the entity last reported, changed or not (Home Assistant 2024.3 and later).
    #[serde(default)]
    pub last_reported: Option<String>,
}

fn stamp_age(stamp: &str, now: DateTime<Utc>) -> Option<i64> {
    let at = DateTime::parse_from_rfc3339(stamp)
        .ok()?
        .with_timezone(&Utc);
    Some((now - at).num_seconds().max(0))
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
            // A climate entity's state is its mode.
            "heat" | "cool" | "heat_cool" | "auto" | "dry" | "fan_only"
                if self.entity_id.starts_with("climate.") =>
            {
                Some(true)
            }
            _ => None, // fail-closed: unknown/unavailable -> None
        }
    }

    /// Seconds since the value last changed, or None if that is not known.
    pub fn age_seconds(&self, now: DateTime<Utc>) -> Option<i64> {
        stamp_age(self.last_changed.as_deref()?, now)
    }

    /// Seconds since the entity last reported. A probe that keeps sending the same value is
    /// fresh: its `last_changed` stands still while `last_reported` moves.
    pub fn reported_age_seconds(&self, now: DateTime<Utc>) -> Option<i64> {
        let stamp = self
            .last_reported
            .as_deref()
            .or(self.last_updated.as_deref())
            .or(self.last_changed.as_deref())?;
        stamp_age(stamp, now)
    }
}

#[async_trait]
pub trait HardwareBackend: Send + Sync {
    fn is_demo(&self) -> bool;

    /// True when every command is recorded and dropped instead of reaching hardware.
    fn is_shadow(&self) -> bool {
        false
    }

    /// Read every state once, so all reads of one control pass agree and cost one request. A
    /// command drops what it touched from the snapshot, and a switch-on ends it. An error means
    /// Home Assistant could not be read: skip the pass. Call `end_pass` when done.
    async fn begin_pass(&self) -> Result<()> {
        Ok(())
    }

    fn end_pass(&self) {}

    /// One entity's state. `Ok(None)` means Home Assistant answered that it does not exist, `Err`
    /// that it could not be asked. An unavailable entity is `Some` with `is_on()`/`as_f64()` None.
    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>>;

    /// Switch an entity (`switch.*`, `valve.*`, `input_boolean.*`) ON or OFF and
    /// prove via readback that it reached the requested state.
    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool>;

    /// Command a switch without waiting for its readback.
    async fn set_switch(&self, entity_id: &str, on: bool) -> Result<()> {
        if self.set_switch_with_readback(entity_id, on).await? {
            Ok(())
        } else {
            bail!(
                "{entity_id} did not read back {}",
                if on { "on" } else { "off" }
            )
        }
    }

    /// Every recorded state between two times, oldest first, unavailable samples included. The
    /// first sample is the state that already held at `since`.
    async fn history(
        &self,
        entity_id: &str,
        _since: DateTime<Utc>,
        _until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        bail!("this backend keeps no history ({entity_id})")
    }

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

    /// Send a persistent notification or target service (e.g. `notify.mobile_app_phone` or `script.my_alert`).
    async fn notify(&self, target: Option<&str>, title: &str, message: &str) -> Result<()>;

    /// Check connectivity to the backend.
    async fn health_check(&self) -> Result<bool>;
}
