//! Stands in for Home Assistant while no address or token is set. Everything fails, so nothing
//! is read, nothing is watered, and no invented reading reaches a real room.
use crate::{EntityState, HardwareBackend};
use anyhow::{Result, bail};
use async_trait::async_trait;

pub struct NotConnected {
    why: String,
}

impl NotConnected {
    pub fn new(why: impl Into<String>) -> Self {
        Self { why: why.into() }
    }

    fn refuse<T>(&self) -> Result<T> {
        bail!("not connected to Home Assistant: {}", self.why)
    }
}

#[async_trait]
impl HardwareBackend for NotConnected {
    fn is_demo(&self) -> bool {
        false
    }

    async fn begin_pass(&self) -> Result<()> {
        self.refuse()
    }

    async fn read_entity(&self, _entity_id: &str) -> Result<Option<EntityState>> {
        self.refuse()
    }

    async fn set_switch_with_readback(&self, _entity_id: &str, _turn_on: bool) -> Result<bool> {
        self.refuse()
    }

    async fn set_number(&self, _entity_id: &str, _value: f64) -> Result<()> {
        self.refuse()
    }

    async fn press_button(&self, _entity_id: &str) -> Result<()> {
        self.refuse()
    }

    async fn set_input_text(&self, _entity_id: &str, _value: &str) -> Result<()> {
        self.refuse()
    }

    async fn set_climate(&self, _: &str, _: &str, _: Option<f64>) -> Result<()> {
        self.refuse()
    }

    async fn set_humidifier(&self, _: &str, _: bool, _: Option<f64>) -> Result<()> {
        self.refuse()
    }

    async fn set_fan_percentage(&self, _: &str, _: u8) -> Result<()> {
        self.refuse()
    }

    async fn set_light_brightness_pct(&self, _: &str, _: bool, _: u8) -> Result<()> {
        self.refuse()
    }

    async fn search_entities(
        &self,
        _query: &str,
        _domain: Option<&str>,
        _limit: usize,
    ) -> Result<Vec<EntityState>> {
        self.refuse()
    }

    async fn notify(&self, _: Option<&str>, _: &str, _: &str) -> Result<()> {
        self.refuse()
    }

    async fn health_check(&self) -> Result<bool> {
        self.refuse()
    }
}
