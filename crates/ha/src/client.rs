use crate::{EntityState, HardwareBackend};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone)]
pub struct HomeAssistantClient {
    base_url: String,
    token: String,
    http: Client,
}

#[derive(Debug, Deserialize)]
struct HaApiState {
    entity_id: String,
    state: String,
    last_changed: Option<String>,
    #[serde(default)]
    attributes: serde_json::Value,
}

impl From<HaApiState> for EntityState {
    fn from(s: HaApiState) -> Self {
        let unit = s
            .attributes
            .get("unit_of_measurement")
            .and_then(|v| v.as_str())
            .map(String::from);
        let friendly = s
            .attributes
            .get("friendly_name")
            .and_then(|v| v.as_str())
            .map(String::from);
        EntityState {
            entity_id: s.entity_id,
            state: s.state,
            unit_of_measurement: unit,
            friendly_name: friendly,
            last_changed: s.last_changed,
        }
    }
}

impl HomeAssistantClient {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self> {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let http = Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .context("build reqwest client")?;
        Ok(Self {
            base_url,
            token: token.into(),
            http,
        })
    }

    fn domain_of(entity_id: &str) -> Result<&str> {
        let domain = entity_id.split('.').next().unwrap_or("");
        if matches!(domain, "switch" | "valve" | "input_boolean" | "light") {
            Ok(domain)
        } else {
            bail!("unsupported switchable entity domain: {entity_id} (CS-313)")
        }
    }

    async fn call_service(
        &self,
        domain: &str,
        service: &str,
        payload: serde_json::Value,
    ) -> Result<()> {
        let url = format!("{}/api/services/{}/{}", self.base_url, domain, service);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(&payload)
            .send()
            .await
            .with_context(|| format!("POST {url}"))?;
        if !resp.status().is_success() {
            bail!("HA service {domain}.{service} failed ({})", resp.status());
        }
        Ok(())
    }
}

#[async_trait]
impl HardwareBackend for HomeAssistantClient {
    fn is_demo(&self) -> bool {
        false
    }

    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>> {
        let url = format!("{}/api/states/{}", self.base_url, entity_id);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.token)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        if !resp.status().is_success() {
            bail!("HA state read failed ({}): {}", resp.status(), entity_id);
        }
        let parsed: HaApiState = resp.json().await?;
        Ok(Some(parsed.into()))
    }

    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool> {
        let domain = Self::domain_of(entity_id)?;
        let service = match (domain, turn_on) {
            ("valve", true) => "open_valve",
            ("valve", false) => "close_valve",
            (_, true) => "turn_on",
            (_, false) => "turn_off",
        };
        self.call_service(domain, service, serde_json::json!({ "entity_id": entity_id }))
            .await?;

        // Readback verification with bounded retry
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(350)).await;
            if let Ok(Some(st)) = self.read_entity(entity_id).await
                && st.is_on() == Some(turn_on)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn set_number(&self, entity_id: &str, value: f64) -> Result<()> {
        let domain = entity_id.split('.').next().unwrap_or("number");
        if !matches!(domain, "number" | "input_number") {
            bail!("unsupported number entity: {entity_id}");
        }
        self.call_service(
            domain,
            "set_value",
            serde_json::json!({ "entity_id": entity_id, "value": value }),
        )
        .await
    }

    async fn press_button(&self, entity_id: &str) -> Result<()> {
        let domain = entity_id.split('.').next().unwrap_or("button");
        let service = match domain {
            "button" | "input_button" => "press",
            "script" => "turn_on",
            _ => bail!("unsupported trigger entity: {entity_id}"),
        };
        self.call_service(domain, service, serde_json::json!({ "entity_id": entity_id }))
            .await
    }

    async fn set_input_text(&self, entity_id: &str, value: &str) -> Result<()> {
        let truncated: String = value.chars().take(255).collect();
        self.call_service(
            "input_text",
            "set_value",
            serde_json::json!({ "entity_id": entity_id, "value": truncated }),
        )
        .await
    }

    async fn set_climate(
        &self,
        entity_id: &str,
        hvac_mode: &str,
        temperature_c: Option<f64>,
    ) -> Result<()> {
        let domain = entity_id.split('.').next().unwrap_or("");
        if domain == "climate" {
            self.call_service(
                "climate",
                "set_hvac_mode",
                serde_json::json!({ "entity_id": entity_id, "hvac_mode": hvac_mode }),
            )
            .await?;
            if let Some(t) = temperature_c
                && hvac_mode != "off"
            {
                self.call_service(
                    "climate",
                    "set_temperature",
                    serde_json::json!({ "entity_id": entity_id, "temperature": t }),
                )
                .await?;
            }
            Ok(())
        } else {
            let _ = self
                .set_switch_with_readback(entity_id, hvac_mode != "off")
                .await?;
            Ok(())
        }
    }

    async fn set_humidifier(
        &self,
        entity_id: &str,
        on: bool,
        target_rh: Option<f64>,
    ) -> Result<()> {
        let domain = entity_id.split('.').next().unwrap_or("");
        if domain == "humidifier" {
            self.call_service(
                "humidifier",
                if on { "turn_on" } else { "turn_off" },
                serde_json::json!({ "entity_id": entity_id }),
            )
            .await?;
            if let Some(rh) = target_rh
                && on
            {
                let _ = self
                    .call_service(
                        "humidifier",
                        "set_humidity",
                        serde_json::json!({ "entity_id": entity_id, "humidity": rh.round() }),
                    )
                    .await;
            }
            Ok(())
        } else {
            let _ = self.set_switch_with_readback(entity_id, on).await?;
            Ok(())
        }
    }

    async fn set_fan_percentage(&self, entity_id: &str, percentage: u8) -> Result<()> {
        let pct = percentage.min(100);
        let domain = entity_id.split('.').next().unwrap_or("");
        match domain {
            "fan" => {
                if pct == 0 {
                    self.call_service("fan", "turn_off", serde_json::json!({ "entity_id": entity_id }))
                        .await
                } else {
                    self.call_service(
                        "fan",
                        "set_percentage",
                        serde_json::json!({ "entity_id": entity_id, "percentage": pct }),
                    )
                    .await
                }
            }
            "number" | "input_number" => self.set_number(entity_id, pct as f64).await,
            _ => {
                let _ = self.set_switch_with_readback(entity_id, pct > 0).await?;
                Ok(())
            }
        }
    }

    async fn set_light_brightness_pct(
        &self,
        entity_id: &str,
        on: bool,
        brightness_pct: u8,
    ) -> Result<()> {
        let pct = brightness_pct.min(100);
        let domain = entity_id.split('.').next().unwrap_or("");
        match domain {
            "light" => {
                if !on || pct == 0 {
                    self.call_service(
                        "light",
                        "turn_off",
                        serde_json::json!({ "entity_id": entity_id }),
                    )
                    .await
                } else {
                    self.call_service(
                        "light",
                        "turn_on",
                        serde_json::json!({ "entity_id": entity_id, "brightness_pct": pct }),
                    )
                    .await
                }
            }
            "number" | "input_number" => {
                self.set_number(entity_id, if on { pct as f64 } else { 0.0 })
                    .await
            }
            _ => {
                let _ = self.set_switch_with_readback(entity_id, on && pct > 0).await?;
                Ok(())
            }
        }
    }

    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>> {
        let url = format!("{}/api/states", self.base_url);
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        if !resp.status().is_success() {
            bail!("HA states list failed ({})", resp.status());
        }
        let all: Vec<HaApiState> = resp.json().await?;
        let q = query.trim().to_ascii_lowercase();
        let filtered = all
            .into_iter()
            .map(EntityState::from)
            .filter(|e| {
                if let Some(d) = domain
                    && !e.entity_id.starts_with(&format!("{d}."))
                {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                e.entity_id.to_ascii_lowercase().contains(&q)
                    || e.friendly_name
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&q)
            })
            .take(limit)
            .collect();
        Ok(filtered)
    }

    async fn notify(&self, target: Option<&str>, title: &str, message: &str) -> Result<()> {
        if let Some(tgt) = target.filter(|t| !t.trim().is_empty()) {
            let service = tgt.strip_prefix("notify.").unwrap_or(tgt);
            let _ = self
                .call_service(
                    "notify",
                    service,
                    serde_json::json!({ "title": title, "message": message }),
                )
                .await;
        }
        let _ = self
            .call_service(
                "persistent_notification",
                "create",
                serde_json::json!({ "title": title, "message": message }),
            )
            .await;
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        let url = format!("{}/api/", self.base_url);
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        Ok(resp.status().is_success())
    }
}
