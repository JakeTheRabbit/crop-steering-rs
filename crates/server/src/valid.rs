//! Checks on what a caller sends. Out of range is an answer, not a silent clamp.
use axum::Json;
use axum::http::StatusCode;
use crop_steering_ha::client::valid_entity_id;
use crop_steering_store::models::HardwareMapping;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

pub type Denied = (StatusCode, Json<Value>);

pub fn bad(msg: impl Into<String>) -> Denied {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": msg.into() })),
    )
}

pub fn number(name: &str, v: f64, lo: f64, hi: f64) -> Result<f64, Denied> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(bad(format!("{name} must be a number from {lo} to {hi}")))
    }
}

pub fn whole(name: &str, v: u32, lo: u32, hi: u32) -> Result<u32, Denied> {
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(bad(format!("{name} must be from {lo} to {hi}")))
    }
}

pub fn words(name: &str, v: &str, max: usize) -> Result<String, Denied> {
    let v = v.trim();
    if v.is_empty() || v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(bad(format!("{name} must be 1 to {max} characters")));
    }
    Ok(v.to_string())
}

/// What a relay-type mapping may point at.
const SWITCHES: [&str; 3] = ["switch", "valve", "input_boolean"];
/// Mappings that water and gas run through.
const WET: [&str; 13] = [
    "pump_entity",
    "pump_power_switch_entity",
    "main_line_entity",
    "recirc_valve_entity",
    "manifold_intake_entity",
    "fill_valve_entity",
    "flush_valve_entity",
    "waste_valve_entity",
    "valve_entity",
    "co2_valve_entity",
    "power_entity",
    "other_controller_switch_entity",
    "keep_on_entities",
];

fn entity(key: &str, id: &str) -> Result<(), Denied> {
    if !valid_entity_id(id) {
        return Err(bad(format!("{key}: {id:?} is not an entity id")));
    }
    let domain = id.split('.').next().unwrap_or("");
    if WET.contains(&key) && !SWITCHES.contains(&domain) {
        return Err(bad(format!(
            "{key}: {id} is not a switch, valve or input_boolean"
        )));
    }
    Ok(())
}

fn tidy(key: &str, v: &mut Value) -> Result<(), Denied> {
    let names = key.ends_with("_entity") || key.ends_with("_entities") || key == "entity_id";
    match v {
        Value::String(s) if names => {
            let id = s.trim().to_string();
            if id.is_empty() {
                *v = Value::Null;
            } else {
                entity(key, &id)?;
                *v = Value::String(id);
            }
        }
        Value::Number(n) if n.as_f64().is_none_or(|x| !x.is_finite() || x.abs() > 1e6) => {
            return Err(bad(format!("{key} is out of range")));
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                tidy(key, item)?;
            }
            if names {
                items.retain(|i| !i.is_null());
            }
        }
        Value::Object(map) => {
            for (k, item) in map.iter_mut() {
                tidy(k, item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Every entity id in a settings block checked, an empty one taken as not mapped.
pub fn block<T: Serialize + DeserializeOwned>(settings: T) -> Result<T, Denied> {
    let mut v = serde_json::to_value(settings).map_err(|e| bad(e.to_string()))?;
    tidy("", &mut v)?;
    serde_json::from_value(v).map_err(|e| bad(e.to_string()))
}

/// One mapping as a caller sent it: None when it was not named, Some(None) to take it off.
pub fn mapping(key: &str, sent: Option<Value>) -> Result<Option<Option<String>>, Denied> {
    let Some(mut v) = sent else { return Ok(None) };
    tidy(key, &mut v)?;
    match v {
        Value::Null => Ok(Some(None)),
        Value::String(id) => Ok(Some(Some(id))),
        _ => Err(bad(format!("{key} must be an entity id or null"))),
    }
}

/// The mapping with only the named entities changed. A key this version does not know is refused: it
/// would seem saved.
pub fn patched(now: &HardwareMapping, sent: Map<String, Value>) -> Result<HardwareMapping, Denied> {
    let mut all = serde_json::to_value(now).map_err(|e| bad(e.to_string()))?;
    for (key, mut v) in sent {
        let Some(slot) = all.get_mut(&key) else {
            return Err(bad(format!("hardware: {key} is not a mapping")));
        };
        tidy(&key, &mut v)?;
        if v.is_null() && slot.is_array() {
            v = json!([]);
        }
        // An old mapping saved as "" is not a change of one sent as null.
        let mut was = slot.clone();
        if tidy(&key, &mut was).is_err() || was != v {
            *slot = v;
        }
    }
    serde_json::from_value(all).map_err(|e| bad(format!("hardware: {e}")))
}
