//! A tiny Home Assistant in this process: states, services, history, and the ways it goes wrong.
#![allow(dead_code)]
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

pub const TOKEN: &str = "fake-token-that-must-never-be-shown";

#[derive(Default)]
pub struct Inner {
    pub states: BTreeMap<String, Value>,
    pub history: HashMap<String, Vec<(DateTime<Utc>, String)>>,
    /// "GET /api/states", "POST switch.turn_on switch.demo_pump", in order.
    pub log: Vec<String>,
    /// Answers for the next requests instead of the real one.
    pub fail: VecDeque<u16>,
    /// Takes commands and never changes.
    pub stuck: HashSet<String>,
    /// Takes this many commands before it changes.
    pub ignores: HashMap<String, u32>,
    /// Changes this long after the command.
    pub lag: Option<std::time::Duration>,
    pub hang: bool,
    pub redirect_to: Option<String>,
    pub refuse_token: bool,
}

#[derive(Clone)]
pub struct FakeHa {
    pub url: String,
    pub inner: Arc<Mutex<Inner>>,
}

pub fn row(entity_id: &str, state: &str, attributes: Value) -> Value {
    let at = (Utc::now() - Duration::hours(1)).to_rfc3339();
    json!({ "entity_id": entity_id, "state": state, "attributes": attributes,
            "last_changed": at, "last_updated": at, "last_reported": Utc::now().to_rfc3339() })
}

impl FakeHa {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let inner = Arc::new(Mutex::new(Inner::default()));
        let app = Router::new()
            .route(
                "/api/",
                get(|| async { Json(json!({ "message": "API running." })) }),
            )
            .route(
                "/api/config",
                get(|| async { Json(json!({ "time_zone": "Pacific/Auckland" })) }),
            )
            .route("/api/states", get(states))
            .route("/api/states/{id}", get(state))
            .route("/api/services/{domain}/{service}", post(service))
            .route("/api/history/period/{since}", get(history))
            .layer(middleware::from_fn_with_state(inner.clone(), gate))
            .with_state(inner.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, inner }
    }

    pub fn set(&self, entity_id: &str, state: &str) {
        self.set_with(entity_id, state, json!({}));
    }

    pub fn set_with(&self, entity_id: &str, state: &str, attributes: Value) {
        self.with(|i| {
            i.states
                .insert(entity_id.into(), row(entity_id, state, attributes))
        });
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        f(&mut self.inner.lock().unwrap())
    }

    pub fn log(&self) -> Vec<String> {
        self.with(|i| i.log.clone())
    }

    pub fn commands(&self) -> Vec<String> {
        self.log()
            .into_iter()
            .filter(|l| l.starts_with("POST"))
            .collect()
    }

    pub fn count(&self, line: &str) -> usize {
        self.log().iter().filter(|l| *l == line).count()
    }

    pub fn state_of(&self, entity_id: &str) -> String {
        self.with(|i| i.states[entity_id]["state"].as_str().unwrap().to_string())
    }
}

type Shared = State<Arc<Mutex<Inner>>>;

async fn gate(State(inner): Shared, request: Request, next: Next) -> Response {
    let (hang, redirect, refused, failure) = {
        let mut i = inner.lock().unwrap();
        if !request.uri().path().starts_with("/api/services/") {
            let line = format!("{} {}", request.method(), request.uri().path());
            i.log.push(line);
        }
        let good = request
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            == Some(&format!("Bearer {TOKEN}"));
        (
            i.hang,
            i.redirect_to.clone(),
            i.refuse_token || !good,
            i.fail.pop_front(),
        )
    };
    if hang {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
    if let Some(to) = redirect {
        return (StatusCode::TEMPORARY_REDIRECT, [("location", to)]).into_response();
    }
    if refused {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(status) = failure {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    next.run(request).await
}

async fn states(State(inner): Shared) -> Json<Value> {
    Json(inner.lock().unwrap().states.values().cloned().collect())
}

async fn state(State(inner): Shared, Path(id): Path<String>) -> Response {
    match inner.lock().unwrap().states.get(&id) {
        Some(row) => Json(row.clone()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn service(
    State(inner): Shared,
    Path((domain, service)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let id = body["entity_id"].as_str().unwrap_or("-").to_string();
    let to = match (domain.as_str(), service.as_str()) {
        (_, "turn_on") => Some("on".to_string()),
        (_, "turn_off") => Some("off".to_string()),
        ("valve", "open_valve") => Some("open".to_string()),
        ("valve", "close_valve") => Some("closed".to_string()),
        ("climate", "set_hvac_mode") => body["hvac_mode"].as_str().map(String::from),
        (_, "set_value") => Some(body["value"].to_string().trim_matches('"').to_string()),
        _ => None,
    };
    let (lag, moves) = {
        let mut i = inner.lock().unwrap();
        i.log.push(format!("POST {domain}.{service} {id}"));
        let ignored = i.ignores.get_mut(&id).is_some_and(|n| {
            let left = *n > 0;
            *n = n.saturating_sub(1);
            left
        });
        (
            i.lag,
            !ignored && !i.stuck.contains(&id) && i.states.contains_key(&id),
        )
    };
    if let Some(to) = to.filter(|_| moves) {
        let change = move || {
            let mut i = inner.lock().unwrap();
            let row = i.states.get_mut(&id).unwrap();
            let now = Utc::now().to_rfc3339();
            if row["state"] != json!(to) {
                row["state"] = json!(to);
                row["last_changed"] = json!(now);
            }
            row["last_updated"] = json!(now);
            row["last_reported"] = json!(now);
        };
        match lag {
            Some(lag) => {
                tokio::spawn(async move {
                    tokio::time::sleep(lag).await;
                    change();
                });
            }
            None => change(),
        }
    }
    Json(json!([]))
}

async fn history(
    State(inner): Shared,
    Path(since): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<Value> {
    // What Home Assistant leaves out of the answer unless it is asked not to.
    assert_eq!(
        q.get("significant_changes_only").map(String::as_str),
        Some("0")
    );
    let minimal = q.contains_key("minimal_response");
    let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
    let (since, until) = (at(&since), at(&q["end_time"]));
    let i = inner.lock().unwrap();
    let Some(all) = i.history.get(&q["filter_entity_id"]) else {
        return Json(json!([]));
    };
    let first = all
        .iter()
        .rfind(|(t, _)| *t <= since)
        .map(|(_, s)| (since, s.clone()));
    let later = all
        .iter()
        .filter(|(t, _)| *t > since && *t <= until)
        .cloned();
    let mut rows: Vec<Value> = Vec::new();
    let mut held: Option<(DateTime<Utc>, String)> = None;
    for (t, s) in first.into_iter().chain(later) {
        let since = match &held {
            Some((since, state)) if *state == s => *since,
            _ => t,
        };
        // A write of the state it had: the short answer leaves it out, the full one shows the change
        // time as it was.
        if minimal && since != t {
            continue;
        }
        let mut row = json!({ "state": s, "last_changed": since.to_rfc3339() });
        if !minimal {
            row["last_updated"] = json!(t.to_rfc3339());
        }
        rows.push(row);
        held = Some((since, s));
    }
    Json(json!([rows]))
}
