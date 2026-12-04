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
        let url = format!("{}/api/services/{}/{}", self.base_url, domain, service);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(&serde_json::json!({ "entity_id": entity_id }))
            .send()
            .await
            .with_context(|| format!("POST {url}"))?;
        if !resp.status().is_success() {
            bail!("HA service call failed ({}): {entity_id}", resp.status());
        }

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

    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>> {
        let url = format!("{}/api/states", self.base_url);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.token)
            .send()
            .await?;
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

    async fn notify(&self, title: &str, message: &str) -> Result<()> {
        let url = format!("{}/api/services/persistent_notification/create", self.base_url);
        let _ = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(&serde_json::json!({ "title": title, "message": message }))
            .send()
            .await;
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        let url = format!("{}/api/", self.base_url);
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        Ok(resp.status().is_success())
    }
}
