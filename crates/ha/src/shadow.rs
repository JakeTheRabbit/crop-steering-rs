//! Shadow backend: live reads, zero writes.
//!
//! Every actuation is recorded and dropped. The wrapped backend is never asked
//! to change hardware, so an operator can compare controller decisions with the
//! automations that still own the devices.

use crate::{EntityState, HardwareBackend};
use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::sync::{Arc, Mutex};
use tracing::info;

/// Oldest actions are dropped past this many, so weeks beside a live controller stay small.
const KEEP_ACTIONS: usize = 2000;

/// One actuation the controller attempted while shadow mode was swallowing writes.
#[derive(Debug, Clone, PartialEq)]
pub enum ShadowAction {
    SetSwitch {
        entity_id: String,
        turn_on: bool,
    },
    SetNumber {
        entity_id: String,
        value: f64,
    },
    PressButton {
        entity_id: String,
    },
    SetInputText {
        entity_id: String,
        value: String,
    },
    SetClimate {
        entity_id: String,
        hvac_mode: String,
        temperature_c: Option<f64>,
    },
    SetHumidifier {
        entity_id: String,
        on: bool,
        target_rh: Option<f64>,
    },
    SetFanPercentage {
        entity_id: String,
        percentage: u8,
    },
    SetLightBrightness {
        entity_id: String,
        on: bool,
        brightness_pct: u8,
    },
    Notify {
        target: Option<String>,
        title: String,
        message: String,
    },
}

impl ShadowAction {
    fn kind(&self) -> &'static str {
        match self {
            Self::SetSwitch { .. } => "set_switch",
            Self::SetNumber { .. } => "set_number",
            Self::PressButton { .. } => "press_button",
            Self::SetInputText { .. } => "set_input_text",
            Self::SetClimate { .. } => "set_climate",
            Self::SetHumidifier { .. } => "set_humidifier",
            Self::SetFanPercentage { .. } => "set_fan_percentage",
            Self::SetLightBrightness { .. } => "set_light_brightness",
            Self::Notify { .. } => "notify",
        }
    }

    fn entity_id(&self) -> Option<&str> {
        match self {
            Self::SetSwitch { entity_id, .. }
            | Self::SetNumber { entity_id, .. }
            | Self::PressButton { entity_id }
            | Self::SetInputText { entity_id, .. }
            | Self::SetClimate { entity_id, .. }
            | Self::SetHumidifier { entity_id, .. }
            | Self::SetFanPercentage { entity_id, .. }
            | Self::SetLightBrightness { entity_id, .. } => Some(entity_id),
            Self::Notify { target, .. } => target.as_deref(),
        }
    }
}

/// Wraps a [`HardwareBackend`] so reads pass through and writes never do.
pub struct ShadowBackend {
    inner: Arc<dyn HardwareBackend>,
    actions: Arc<Mutex<Vec<ShadowAction>>>,
}

impl ShadowBackend {
    pub fn new(inner: Arc<dyn HardwareBackend>) -> Self {
        Self {
            inner,
            actions: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Shared log of suppressed actuations. Still reachable after this wrapper
    /// is stored as `Arc<dyn HardwareBackend>`.
    pub fn recorded(&self) -> Arc<Mutex<Vec<ShadowAction>>> {
        Arc::clone(&self.actions)
    }

    fn record(&self, action: ShadowAction) {
        info!(
            shadow = true,
            kind = action.kind(),
            entity_id = action.entity_id().unwrap_or("-"),
            ?action,
            "shadow actuation suppressed"
        );
        let mut log = self
            .actions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if log.len() >= KEEP_ACTIONS {
            log.drain(..KEEP_ACTIONS / 2);
        }
        log.push(action);
    }
}

#[async_trait]
impl HardwareBackend for ShadowBackend {
    fn is_demo(&self) -> bool {
        self.inner.is_demo()
    }

    fn is_shadow(&self) -> bool {
        true
    }

    async fn begin_pass(&self) -> Result<()> {
        self.inner.begin_pass().await
    }

    fn end_pass(&self) {
        self.inner.end_pass();
    }

    async fn history(
        &self,
        entity_id: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        self.inner.history(entity_id, since, until).await
    }

    async fn set_switch(&self, entity_id: &str, on: bool) -> Result<()> {
        self.record(ShadowAction::SetSwitch {
            entity_id: entity_id.to_string(),
            turn_on: on,
        });
        Ok(())
    }

    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>> {
        self.inner.read_entity(entity_id).await
    }

    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool> {
        self.record(ShadowAction::SetSwitch {
            entity_id: entity_id.to_string(),
            turn_on,
        });
        // Accepted, not confirmed on hardware. Returning failure would latch a
        // fault and stop the decision loop the operator is trying to observe.
        Ok(true)
    }

    async fn set_number(&self, entity_id: &str, value: f64) -> Result<()> {
        self.record(ShadowAction::SetNumber {
            entity_id: entity_id.to_string(),
            value,
        });
        Ok(())
    }

    async fn press_button(&self, entity_id: &str) -> Result<()> {
        self.record(ShadowAction::PressButton {
            entity_id: entity_id.to_string(),
        });
        Ok(())
    }

    async fn set_input_text(&self, entity_id: &str, value: &str) -> Result<()> {
        self.record(ShadowAction::SetInputText {
            entity_id: entity_id.to_string(),
            value: value.to_string(),
        });
        Ok(())
    }

    async fn set_climate(
        &self,
        entity_id: &str,
        hvac_mode: &str,
        temperature_c: Option<f64>,
    ) -> Result<()> {
        self.record(ShadowAction::SetClimate {
            entity_id: entity_id.to_string(),
            hvac_mode: hvac_mode.to_string(),
            temperature_c,
        });
        Ok(())
    }

    async fn set_humidifier(
        &self,
        entity_id: &str,
        on: bool,
        target_rh: Option<f64>,
    ) -> Result<()> {
        self.record(ShadowAction::SetHumidifier {
            entity_id: entity_id.to_string(),
            on,
            target_rh,
        });
        Ok(())
    }

    async fn set_fan_percentage(&self, entity_id: &str, percentage: u8) -> Result<()> {
        self.record(ShadowAction::SetFanPercentage {
            entity_id: entity_id.to_string(),
            percentage,
        });
        Ok(())
    }

    async fn set_light_brightness_pct(
        &self,
        entity_id: &str,
        on: bool,
        brightness_pct: u8,
    ) -> Result<()> {
        self.record(ShadowAction::SetLightBrightness {
            entity_id: entity_id.to_string(),
            on,
            brightness_pct,
        });
        Ok(())
    }

    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>> {
        self.inner.search_entities(query, domain, limit).await
    }

    async fn notify(&self, target: Option<&str>, title: &str, message: &str) -> Result<()> {
        self.record(ShadowAction::Notify {
            target: target.map(str::to_string),
            title: title.to_string(),
            message: message.to_string(),
        });
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        self.inner.health_check().await
    }
}
