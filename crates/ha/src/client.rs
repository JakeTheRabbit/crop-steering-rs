use crate::{EntityState, HardwareBackend};
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tracing::warn;

/// Home Assistant as seen from inside an add-on, through the Supervisor's proxy.
pub const SUPERVISOR_URL: &str = "http://supervisor/core";

/// How long requests and readbacks may take. The defaults are the Python controller's: a plug
/// can report its new state 10 s after it took the command.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub request: Duration,
    /// The request that reads every state, or a history.
    pub bulk: Duration,
    /// Pause before the first retry; doubled for each one after.
    pub retry: Duration,
    pub first_read: Duration,
    pub poll: Duration,
    pub confirm: Duration,
    /// More time to confirm, after an OFF that did not read back is sent again.
    pub confirm_retry: Duration,
    /// A pass snapshot older than this is not used.
    pub snapshot: Duration,
    /// After a refused token, how long before Home Assistant is asked again.
    pub refused: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(8),
            bulk: Duration::from_secs(12),
            retry: Duration::from_millis(300),
            first_read: Duration::from_secs(1),
            poll: Duration::from_millis(500),
            confirm: Duration::from_secs(6),
            confirm_retry: Duration::from_secs(10),
            snapshot: Duration::from_secs(20),
            refused: Duration::from_secs(60),
        }
    }
}

const READ_TRIES: u32 = 3;
const OFF_TRIES: u32 = 4;

#[derive(Default)]
struct Pass {
    states: Option<(Instant, HashMap<String, EntityState>)>,
    /// Commanded since the snapshot, so read live.
    dirty: HashSet<String>,
    /// Counts commands: one sent while a snapshot is being read makes that snapshot unusable.
    commands: u64,
}

#[derive(Clone)]
pub struct HomeAssistantClient {
    base_url: String,
    token: String,
    http: Client,
    timing: Timing,
    pass: Arc<Mutex<Pass>>,
    refused_at: Arc<Mutex<Option<Instant>>>,
}

impl std::fmt::Debug for HomeAssistantClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HomeAssistantClient")
            .field("base_url", &self.base_url)
            .field("token", &"(hidden)")
            .finish()
    }
}

#[derive(Debug, Deserialize)]
struct HaApiState {
    entity_id: String,
    state: String,
    last_changed: Option<String>,
    last_updated: Option<String>,
    last_reported: Option<String>,
    #[serde(default)]
    attributes: Value,
}

impl From<HaApiState> for EntityState {
    fn from(s: HaApiState) -> Self {
        let text = |key: &str| {
            s.attributes
                .get(key)
                .and_then(Value::as_str)
                .map(String::from)
        };
        EntityState {
            unit_of_measurement: text("unit_of_measurement"),
            friendly_name: text("friendly_name"),
            entity_id: s.entity_id,
            state: s.state,
            last_changed: s.last_changed,
            last_updated: s.last_updated,
            last_reported: s.last_reported,
        }
    }
}

/// What a request may do again after it failed.
#[derive(Clone, Copy, PartialEq)]
enum Retry {
    /// A read, or an OFF: sending it again changes nothing.
    Any(u32),
    /// Only when it never left this machine. A late second ON or button press is not harmless.
    NotSent,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `domain.object_id` as Home Assistant writes it. Anything else could change the request's path.
pub fn valid_entity_id(entity_id: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    entity_id.len() <= 255
        && entity_id
            .split_once('.')
            .is_some_and(|(domain, object)| ok(domain) && ok(object))
}

/// The service an alert target names: `notify.my_phone`, just `my_phone`, or a script that takes a
/// title and a message. Nothing else can be called by way of an alert.
pub fn alert_service(target: &str) -> Option<(&str, &str)> {
    let (domain, service) = target.split_once('.').unwrap_or(("notify", target));
    let allowed = match domain {
        "notify" => true,
        // These act on scripts and are none themselves.
        "script" => !matches!(service, "turn_on" | "turn_off" | "toggle" | "reload"),
        _ => false,
    };
    (allowed && valid_entity_id(&format!("{domain}.{service}"))).then_some((domain, service))
}

impl HomeAssistantClient {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self> {
        Self::with_timing(base_url, token, Timing::default())
    }

    /// The client of an add-on: the Supervisor's proxy and the token it hands the add-on.
    pub fn supervisor(token: impl Into<String>) -> Result<Self> {
        Self::new(SUPERVISOR_URL, token)
    }

    pub fn with_timing(
        base_url: impl Into<String>,
        token: impl Into<String>,
        timing: Timing,
    ) -> Result<Self> {
        let given = base_url.into();
        let trimmed = given.trim().trim_end_matches('/');
        let base_url = trimmed.strip_suffix("/api").unwrap_or(trimmed).to_string();
        let parsed = reqwest::Url::parse(&base_url)
            .map_err(|_| anyhow!("the Home Assistant address is not a URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            bail!("the Home Assistant address must start with http:// or https://");
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            bail!("the Home Assistant address must not contain a user name or password");
        }
        // No redirects and no proxy: the token goes to the configured address or nowhere.
        let http = Client::builder()
            .connect_timeout(timing.request.min(Duration::from_secs(4)))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .context("build the HTTP client")?;
        Ok(Self {
            base_url,
            token: token.into().trim().to_string(),
            http,
            timing,
            pass: Arc::default(),
            refused_at: Arc::default(),
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        retry: Retry,
    ) -> Result<reqwest::Response> {
        let url = format!("{}/api/{path}", self.base_url);
        // An error names the request without its query and never the token.
        let shown = format!("{method} /api/{}", path.split('?').next().unwrap_or(path));
        let tries = match retry {
            Retry::Any(n) => n,
            Retry::NotSent => 2,
        };
        let mut pause = self.timing.retry;
        let mut attempt = 1;
        loop {
            let mut request = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(&self.token)
                .timeout(timeout);
            if let Some(body) = body {
                request = request.json(body);
            }
            let (why, again) = match request.send().await {
                Ok(r) => {
                    let status = r.status();
                    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                        *lock(&self.refused_at) = Some(Instant::now());
                        bail!("Home Assistant refused the token: {shown} -> HTTP {status}");
                    }
                    if !status.is_server_error() {
                        *lock(&self.refused_at) = None;
                        return Ok(r);
                    }
                    (format!("HTTP {status}"), matches!(retry, Retry::Any(_)))
                }
                Err(e) => {
                    let why = if e.is_timeout() {
                        "no answer in time"
                    } else if e.is_connect() {
                        "not reachable"
                    } else {
                        "the connection failed"
                    };
                    let never_sent = e.is_connect() && !e.is_timeout();
                    (
                        why.to_string(),
                        matches!(retry, Retry::Any(_)) || never_sent,
                    )
                }
            };
            if !again || attempt >= tries {
                bail!("Home Assistant: {shown}: {why}");
            }
            tokio::time::sleep(pause).await;
            pause *= 2;
            attempt += 1;
        }
    }

    /// Home Assistant counts refused requests as failed logins and may ban this machine, so after
    /// a refusal nothing but an OFF and its readback is sent for a while.
    fn not_refused(&self) -> Result<()> {
        if self.base_url != SUPERVISOR_URL
            && lock(&self.refused_at).is_some_and(|at| at.elapsed() < self.timing.refused)
        {
            bail!("Home Assistant refused the token a moment ago; not asking again yet");
        }
        Ok(())
    }

    async fn get(&self, path: &str, timeout: Duration) -> Result<reqwest::Response> {
        self.not_refused()?;
        self.send(Method::GET, path, None, timeout, Retry::Any(READ_TRIES))
            .await
    }

    async fn get_ok(&self, path: &str, timeout: Duration) -> Result<Value> {
        let r = self.get(path, timeout).await?;
        let shown = path.split(['?', '/']).next().unwrap_or(path);
        if !r.status().is_success() {
            bail!("Home Assistant: GET /api/{shown} -> HTTP {}", r.status());
        }
        r.json()
            .await
            .map_err(|_| anyhow!("Home Assistant: GET /api/{shown} did not answer with JSON"))
    }

    /// Every state Home Assistant has, as it sent them (attributes included).
    pub async fn all_states_raw(&self) -> Result<Vec<Value>> {
        match self.get_ok("states", self.timing.bulk).await? {
            Value::Array(rows) => Ok(rows),
            _ => bail!("Home Assistant: GET /api/states did not answer with a list"),
        }
    }

    pub async fn all_states(&self) -> Result<Vec<EntityState>> {
        Ok(self
            .all_states_raw()
            .await?
            .into_iter()
            .filter_map(|row| serde_json::from_value::<HaApiState>(row).ok())
            .map(EntityState::from)
            .collect())
    }

    /// Home Assistant's own settings (its time zone, for one).
    pub async fn config(&self) -> Result<Value> {
        self.get_ok("config", self.timing.request).await
    }

    async fn read_live(&self, entity_id: &str) -> Result<Option<EntityState>> {
        if !valid_entity_id(entity_id) {
            bail!("{entity_id:?} is not an entity id");
        }
        let r = self
            .send(
                Method::GET,
                &format!("states/{entity_id}"),
                None,
                self.timing.request,
                Retry::Any(READ_TRIES),
            )
            .await?;
        if r.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !r.status().is_success() {
            bail!("Home Assistant: reading {entity_id} -> HTTP {}", r.status());
        }
        let parsed: HaApiState = r
            .json()
            .await
            .map_err(|_| anyhow!("Home Assistant: {entity_id} did not read as a state"))?;
        Ok(Some(parsed.into()))
    }

    async fn call_service(
        &self,
        domain: &str,
        service: &str,
        payload: Value,
        retry: Retry,
    ) -> Result<()> {
        {
            let mut pass = lock(&self.pass);
            pass.commands += 1;
            if let Some(id) = payload.get("entity_id").and_then(Value::as_str) {
                pass.dirty.insert(id.to_string());
            }
            // A shot is opening: what guards it (kill switch, holds, probes) is read live from here.
            if matches!(service, "turn_on" | "open_valve") {
                pass.states = None;
            }
        }
        if !matches!(service, "turn_off" | "close_valve") {
            self.not_refused()?;
        }
        let r = self
            .send(
                Method::POST,
                &format!("services/{domain}/{service}"),
                Some(&payload),
                self.timing.request,
                retry,
            )
            .await?;
        if !r.status().is_success() {
            bail!("Home Assistant: {domain}.{service} -> HTTP {}", r.status());
        }
        Ok(())
    }

    fn switch_service(entity_id: &str, on: bool) -> Result<(&str, &'static str)> {
        if !valid_entity_id(entity_id) {
            bail!("{entity_id:?} is not an entity id (CS-313)");
        }
        let domain = entity_id.split('.').next().unwrap_or("");
        match domain {
            "valve" => Ok((domain, if on { "open_valve" } else { "close_valve" })),
            "switch" | "input_boolean" | "light" | "fan" | "humidifier" | "climate" => {
                Ok((domain, if on { "turn_on" } else { "turn_off" }))
            }
            _ => bail!("{entity_id} is not something that switches on and off (CS-313)"),
        }
    }

    async fn command(&self, entity_id: &str, on: bool) -> Result<()> {
        let (domain, service) = Self::switch_service(entity_id, on)?;
        let retry = if on {
            Retry::NotSent
        } else {
            Retry::Any(OFF_TRIES)
        };
        self.call_service(domain, service, json!({ "entity_id": entity_id }), retry)
            .await
    }

    /// Poll until the entity reads `want`, or the window ends. When it read otherwise before the
    /// command, only a state that changed since then counts.
    async fn confirmed(
        &self,
        entity_id: &str,
        want: bool,
        before: Option<&EntityState>,
        window: Duration,
        first: Duration,
    ) -> bool {
        let end = Instant::now() + window;
        let mut pause = first;
        loop {
            tokio::time::sleep(pause.min(end.saturating_duration_since(Instant::now()))).await;
            let left = end.saturating_duration_since(Instant::now());
            let read =
                tokio::time::timeout(left.max(self.timing.poll), self.read_live(entity_id)).await;
            if let Ok(Ok(Some(now))) = read
                && now.is_on() == Some(want)
                && before.is_none_or(|b| {
                    b.is_on() == Some(want)
                        || b.last_changed.is_none()
                        || b.last_changed != now.last_changed
                })
            {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            pause = self.timing.poll;
        }
    }

    async fn switch_within(
        &self,
        entity_id: &str,
        on: bool,
        confirm: Duration,
        confirm_retry: Duration,
    ) -> Result<bool> {
        Self::switch_service(entity_id, on)?;
        // An OFF never waits for this read: closing comes first.
        let before = if on {
            let Some(state) = self.read_live(entity_id).await? else {
                bail!("{entity_id} does not exist in Home Assistant (CS-313)");
            };
            Some(state)
        } else {
            None
        };
        let sent = self.command(entity_id, on).await;
        if on {
            // An ON that Home Assistant did not take, or may have taken late, is the caller's to
            // undo: it is an error, never a "not confirmed yet".
            sent?;
            return Ok(self
                .confirmed(
                    entity_id,
                    true,
                    before.as_ref(),
                    confirm + confirm_retry,
                    self.timing.first_read,
                )
                .await);
        }
        if sent.is_ok()
            && self
                .confirmed(entity_id, false, None, confirm, self.timing.first_read)
                .await
        {
            return Ok(true);
        }
        warn!(
            entity_id,
            "did not read off after it was switched off; sending OFF again"
        );
        let again = self.command(entity_id, false).await;
        if self
            .confirmed(entity_id, false, None, confirm_retry, self.timing.poll)
            .await
        {
            return Ok(true);
        }
        again?;
        Ok(false)
    }

    /// Climate gear on a plain switch: confirmed in a shorter window, and an error when it is not.
    async fn switch_or_fail(&self, entity_id: &str, on: bool) -> Result<()> {
        if self
            .switch_within(entity_id, on, self.timing.confirm, Duration::ZERO)
            .await?
        {
            return Ok(());
        }
        bail!(
            "{entity_id} did not read back {}",
            if on { "on" } else { "off" }
        )
    }
}

fn domain(entity_id: &str) -> &str {
    entity_id.split('.').next().unwrap_or("")
}

fn off_or_once(on: bool) -> Retry {
    if on {
        Retry::NotSent
    } else {
        Retry::Any(OFF_TRIES)
    }
}

impl HomeAssistantClient {
    /// Every write Home Assistant recorded, with the time of the write. `history` leaves out one that
    /// repeats the state; here it counts, so a heartbeat that always reads the same can be followed.
    pub async fn writes(
        &self,
        entity_id: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        self.recorded(entity_id, since, until, "", "last_updated")
            .await
    }

    async fn recorded(
        &self,
        entity_id: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
        extra: &str,
        time: &str,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        if !valid_entity_id(entity_id) {
            bail!("{entity_id:?} is not an entity id");
        }
        let stamp = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Millis, true);
        let body = self
            .get_ok(
                &format!(
                    "history/period/{}?filter_entity_id={entity_id}&end_time={}{extra}&no_attributes&significant_changes_only=0",
                    stamp(since),
                    stamp(until)
                ),
                self.timing.bulk,
            )
            .await?;
        let Value::Array(entities) = body else {
            bail!("Home Assistant: the history of {entity_id} did not read as a list");
        };
        let mut out = Vec::new();
        for row in entities
            .first()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let state = row.get("state").and_then(Value::as_str);
            let at = [time, "last_changed", "last_updated"]
                .iter()
                .find_map(|k| row.get(*k).and_then(Value::as_str))
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
            let (Some(state), Some(at)) = (state, at) else {
                bail!(
                    "Home Assistant: the history of {entity_id} has a row without a state or time"
                );
            };
            out.push((at.with_timezone(&Utc).max(since), state.to_string()));
        }
        out.sort_by_key(|(at, _)| *at);
        Ok(out)
    }
}

#[async_trait]
impl HardwareBackend for HomeAssistantClient {
    fn is_demo(&self) -> bool {
        false
    }

    async fn begin_pass(&self) -> Result<()> {
        let commands = {
            let mut pass = lock(&self.pass);
            pass.states = None;
            pass.dirty.clear();
            pass.commands
        };
        let at = Instant::now();
        let states: HashMap<_, _> = self
            .all_states()
            .await?
            .into_iter()
            .map(|s| (s.entity_id.clone(), s))
            .collect();
        let mut pass = lock(&self.pass);
        if pass.commands == commands {
            pass.states = Some((at, states));
        }
        Ok(())
    }

    fn end_pass(&self) {
        lock(&self.pass).states = None;
    }

    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>> {
        {
            let pass = lock(&self.pass);
            if let Some((at, states)) = &pass.states
                && at.elapsed() < self.timing.snapshot
                && !pass.dirty.contains(entity_id)
            {
                return Ok(states.get(entity_id).cloned());
            }
        }
        self.not_refused()?;
        self.read_live(entity_id).await
    }

    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool> {
        self.switch_within(
            entity_id,
            turn_on,
            self.timing.confirm,
            self.timing.confirm_retry,
        )
        .await
    }

    async fn set_switch(&self, entity_id: &str, on: bool) -> Result<()> {
        self.command(entity_id, on).await
    }

    async fn history(
        &self,
        entity_id: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        self.recorded(entity_id, since, until, "&minimal_response", "last_changed")
            .await
    }

    async fn set_number(&self, entity_id: &str, value: f64) -> Result<()> {
        if !value.is_finite() {
            bail!("{entity_id}: {value} is not a number that can be set");
        }
        let domain = domain(entity_id);
        if !matches!(domain, "number" | "input_number") || !valid_entity_id(entity_id) {
            bail!("unsupported number entity: {entity_id}");
        }
        self.call_service(
            domain,
            "set_value",
            json!({ "entity_id": entity_id, "value": value }),
            Retry::NotSent,
        )
        .await
    }

    async fn press_button(&self, entity_id: &str) -> Result<()> {
        let domain = domain(entity_id);
        let service = match domain {
            "button" | "input_button" => "press",
            "script" => "turn_on",
            _ => bail!("unsupported trigger entity: {entity_id}"),
        };
        self.call_service(
            domain,
            service,
            json!({ "entity_id": entity_id }),
            Retry::NotSent,
        )
        .await
    }

    async fn set_input_text(&self, entity_id: &str, value: &str) -> Result<()> {
        if domain(entity_id) != "input_text" {
            bail!("unsupported text entity: {entity_id}");
        }
        // Home Assistant's limit. A cut-off watchdog note would read as garbage, so it is refused.
        if value.chars().count() > 255 {
            bail!("{entity_id}: the text is longer than the 255 characters Home Assistant keeps");
        }
        self.call_service(
            "input_text",
            "set_value",
            json!({ "entity_id": entity_id, "value": value }),
            Retry::Any(2),
        )
        .await
    }

    async fn set_climate(
        &self,
        entity_id: &str,
        hvac_mode: &str,
        temperature_c: Option<f64>,
    ) -> Result<()> {
        let on = hvac_mode != "off";
        if domain(entity_id) != "climate" {
            return self.switch_or_fail(entity_id, on).await;
        }
        self.call_service(
            "climate",
            "set_hvac_mode",
            json!({ "entity_id": entity_id, "hvac_mode": hvac_mode }),
            off_or_once(on),
        )
        .await?;
        if let Some(t) = temperature_c.filter(|t| on && t.is_finite()) {
            self.call_service(
                "climate",
                "set_temperature",
                json!({ "entity_id": entity_id, "temperature": t }),
                Retry::NotSent,
            )
            .await?;
        }
        Ok(())
    }

    async fn set_humidifier(
        &self,
        entity_id: &str,
        on: bool,
        target_rh: Option<f64>,
    ) -> Result<()> {
        if domain(entity_id) != "humidifier" {
            return self.switch_or_fail(entity_id, on).await;
        }
        self.command(entity_id, on).await?;
        if let Some(rh) = target_rh.filter(|rh| on && rh.is_finite()) {
            self.call_service(
                "humidifier",
                "set_humidity",
                json!({ "entity_id": entity_id, "humidity": rh.round() }),
                Retry::NotSent,
            )
            .await?;
        }
        Ok(())
    }

    async fn set_fan_percentage(&self, entity_id: &str, percentage: u8) -> Result<()> {
        let pct = percentage.min(100);
        match domain(entity_id) {
            "fan" if pct == 0 => self.command(entity_id, false).await,
            "fan" => {
                self.call_service(
                    "fan",
                    "set_percentage",
                    json!({ "entity_id": entity_id, "percentage": pct }),
                    Retry::NotSent,
                )
                .await
            }
            "number" | "input_number" => self.set_number(entity_id, f64::from(pct)).await,
            _ => self.switch_or_fail(entity_id, pct > 0).await,
        }
    }

    async fn set_light_brightness_pct(
        &self,
        entity_id: &str,
        on: bool,
        brightness_pct: u8,
    ) -> Result<()> {
        let pct = if on { brightness_pct.min(100) } else { 0 };
        match domain(entity_id) {
            "light" if pct == 0 => self.command(entity_id, false).await,
            "light" => {
                self.call_service(
                    "light",
                    "turn_on",
                    json!({ "entity_id": entity_id, "brightness_pct": pct }),
                    Retry::NotSent,
                )
                .await
            }
            "number" | "input_number" => self.set_number(entity_id, f64::from(pct)).await,
            _ => self.switch_or_fail(entity_id, pct > 0).await,
        }
    }

    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>> {
        let q = query.trim().to_ascii_lowercase();
        let prefix = domain.map(|d| format!("{d}."));
        Ok(self
            .all_states()
            .await?
            .into_iter()
            .filter(|e| {
                prefix.as_ref().is_none_or(|p| e.entity_id.starts_with(p))
                    && (e.entity_id.contains(&q)
                        || e.friendly_name
                            .as_deref()
                            .is_some_and(|n| n.to_ascii_lowercase().contains(&q)))
            })
            .take(limit)
            .collect())
    }

    async fn notify(&self, target: Option<&str>, title: &str, message: &str) -> Result<()> {
        let mut sent = Ok(());
        if let Some(target) = target.map(str::trim).filter(|t| !t.is_empty()) {
            sent = match alert_service(target) {
                Some((domain, service)) => {
                    self.call_service(
                        domain,
                        service,
                        json!({ "title": title, "message": message }),
                        Retry::NotSent,
                    )
                    .await
                }
                None => Err(anyhow!("{target:?} is not a notify service or a script")),
            };
        }
        // One card per title: the same alert again replaces its card.
        let id: String = title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .take(100)
            .collect();
        let card = self
            .call_service(
                "persistent_notification",
                "create",
                json!({ "title": title, "message": message,
                        "notification_id": format!("crop_steering_{id}") }),
                Retry::NotSent,
            )
            .await;
        sent.and(card)
    }

    /// `Ok(false)`: something answers, but not Home Assistant to this token. `Err`: nothing does.
    async fn health_check(&self) -> Result<bool> {
        self.not_refused()?;
        let r = self
            .send(Method::GET, "", None, self.timing.request, Retry::Any(1))
            .await;
        match r {
            Ok(r) => Ok(r.status().is_success()
                && r.json::<Value>()
                    .await
                    .is_ok_and(|b| b.get("message").is_some())),
            Err(_) if lock(&self.refused_at).is_some() => Ok(false),
            Err(e) => Err(e),
        }
    }
}
