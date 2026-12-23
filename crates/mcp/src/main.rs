use anyhow::{Context, Result, bail};
use chrono::{Duration, Utc};
use clap::Parser;
use crop_steering_engine::{error_code_catalog, lookup_error_code, validate_params};
use crop_steering_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(
    name = "crop-steering-mcp",
    about = "Safe Crop Steering MCP Server (stdio JSON-RPC 2.0)"
)]
struct Args {
    /// Path to the Crop Steering SQLite database. The server makes it; this program never does
    #[arg(
        long,
        env = "CROP_STEERING_DB",
        default_value = "data/crop-steering.db"
    )]
    db: PathBuf,
}

#[derive(Debug, Deserialize)]
struct RpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

fn tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "list_rooms",
                "description": "List all configured grow rooms, their live status, watering state, and zone counts. Read-only; never switches hardware.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
            },
            {
                "name": "get_room_status",
                "description": "Read detailed live telemetry, phases (P0-P3), VWC, pore EC, daily volume, and active holds for one room.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "room_id": { "type": "string" } },
                    "required": ["room_id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "list_shots",
                "description": "Read recent irrigation shot journal entries with commanded vs metered flow verdicts.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "room_id": { "type": "string" },
                        "zone_id": { "type": "integer" },
                        "limit": { "type": "integer", "default": 25 }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "list_decisions",
                "description": "What the controller decided for each zone and why, newest first. outcome is fired, would_fire (the room is in shadow: nothing was switched), held, failed or idle. Read-only.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "room_id": { "type": "string" },
                        "zone_id": { "type": "integer" },
                        "hours": { "type": "integer", "default": 24, "maximum": 168 },
                        "limit": { "type": "integer", "default": 50, "maximum": 200 }
                    },
                    "required": ["room_id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "list_alerts",
                "description": "List active or historical CS-xxx alerts.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "only_active": { "type": "boolean", "default": true } },
                    "additionalProperties": false
                }
            },
            {
                "name": "lookup_error_code",
                "description": "Look up a CS-xxx error code (or omit code to list the catalog).",
                "inputSchema": {
                    "type": "object",
                    "properties": { "code": { "type": "string" } },
                    "additionalProperties": false
                }
            },
            {
                "name": "preview_target_changes",
                "description": "Validate and preview proposed zone target changes without writing anything. Never enables irrigation or operates hardware.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "room_id": { "type": "string" },
                        "zone_id": { "type": "integer" },
                        "p1_target": { "type": "number" },
                        "p2_threshold": { "type": "number" },
                        "p2_shot_size": { "type": "number" },
                        "dryback_target": { "type": "number" },
                        "ec_target_p2": { "type": "number" },
                        "max_daily_volume": { "type": "number" }
                    },
                    "required": ["room_id", "zone_id"],
                    "additionalProperties": false
                }
            }
        ]
    })
}

fn call_tool(store: &Store, name: &str, args: &Value) -> Result<Value> {
    match name {
        "list_rooms" => {
            let rooms = store.list_rooms()?;
            let mut summaries = Vec::new();
            for r in rooms {
                let zones = store.list_zones(&r.id)?;
                summaries.push(json!({
                    "room_id": r.id,
                    "name": r.name,
                    "active": r.active,
                    "control_mode": r.control_mode,
                    "last_pass_at": r.runtime.last_pass_at,
                    "watering_enabled": r.watering_enabled,
                    "hardware_fault_latch": r.hardware_fault_latch,
                    "substrate": r.substrate,
                    "grow_stage": r.grow_stage,
                    "grow_day": r.grow_day,
                    "zone_count": zones.len(),
                    "env": r.env
                }));
            }
            Ok(json!({ "rooms": summaries }))
        }
        "get_room_status" => {
            let room_id = args
                .get("room_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("room_id is required"))?;
            let room = store
                .get_room(room_id)?
                .ok_or_else(|| anyhow::anyhow!("room not found: {room_id}"))?;
            let zones = store.list_zones(room_id)?;
            Ok(json!({ "room": room, "zones": zones }))
        }
        "list_shots" => {
            let room_id = args.get("room_id").and_then(|v| v.as_str());
            let zone_id = zone_arg(args)?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(25)
                .min(100) as usize;
            let shots = store.list_shots(room_id, zone_id, limit)?;
            Ok(json!({ "shots": shots }))
        }
        "list_decisions" => {
            let room_id = args
                .get("room_id")
                .and_then(|v| v.as_str())
                .context("room_id is required")?;
            store
                .get_room(room_id)?
                .with_context(|| format!("room not found: {room_id}"))?;
            let whole = |key: &str, default: u64, max: u64| {
                args.get(key)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(default)
                    .clamp(1, max)
            };
            let since = Utc::now() - Duration::hours(whole("hours", 24, 168) as i64);
            let mut list = store.list_decisions(room_id, zone_arg(args)?, since, 50_000)?;
            // A pass that decided nothing new says nothing.
            list.retain(|d| d.outcome != "idle" || d.phase != d.phase_before);
            list.reverse();
            list.truncate(whole("limit", 50, 200) as usize);
            Ok(json!({ "decisions": list }))
        }
        "list_alerts" => {
            let only_active = args
                .get("only_active")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let alerts = store.list_alerts(only_active)?;
            Ok(json!({ "alerts": alerts }))
        }
        "lookup_error_code" => {
            if let Some(code) = args.get("code").and_then(|v| v.as_str()) {
                Ok(json!({ "error_code": lookup_error_code(code) }))
            } else {
                Ok(json!({ "catalog": error_code_catalog() }))
            }
        }
        "preview_target_changes" => {
            let room_id = args
                .get("room_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("room_id is required"))?;
            let zone_id = zone_arg(args)?.context("zone_id is required")?;
            let zone = store
                .get_zone(room_id, zone_id)?
                .ok_or_else(|| anyhow::anyhow!("zone {zone_id} not found in {room_id}"))?;
            let mut proposed = zone.params.clone();
            for (key, field) in [
                ("p1_target", &mut proposed.p1_target),
                ("p2_threshold", &mut proposed.p2_threshold),
                ("p2_shot_size", &mut proposed.p2_shot_size),
                ("dryback_target", &mut proposed.dryback_target),
                ("ec_target_p2", &mut proposed.ec_target_p2),
                ("max_daily_volume", &mut proposed.max_daily_volume),
            ] {
                match args.get(key) {
                    None | Some(Value::Null) => {}
                    Some(v) => {
                        *field = v
                            .as_f64()
                            .filter(|n| n.is_finite() && *n >= 0.0)
                            .with_context(|| format!("{key} must be a number of 0 or more"))?;
                    }
                }
            }
            let validated = validate_params(&proposed);
            Ok(json!({
                "note": "Preview only: nothing was written. Apply reviewed changes in the dashboard.",
                "current": zone.params,
                "proposed_validated": validated.params,
                "warnings": validated.warnings
            }))
        }
        _ => anyhow::bail!("unknown tool: {name}"),
    }
}

fn zone_arg(args: &Value) -> Result<Option<u32>> {
    match args.get("zone_id") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("zone_id must be a whole number")?,
        )),
    }
}

fn open(db: &Path) -> Result<Store> {
    if !db.is_file() {
        bail!(
            "there is no database at {}: start the server first, or give its path with --db",
            db.display()
        );
    }
    Store::open(db)
}

fn answer(store: &Store, line: &str) -> Option<RpcResponse> {
    let req: RpcRequest = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(_) => {
            return Some(RpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(json!({ "code": -32700, "message": "Parse error" })),
            });
        }
    };
    // A notification (notifications/initialized) gets no answer
    let id = req.id?;

    Some(match req.method.as_str() {
        "initialize" => RpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({
                "protocolVersion": "2024-11-05",
                "serverInfo": { "name": "crop-steering-mcp", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": {} },
                "instructions": "Safe read-only & preview MCP server for Crop Steering. No tool operates pumps/valves or activates watering."
            })),
            error: None,
        },
        "tools/list" => RpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(tool_definitions()),
            error: None,
        },
        "tools/call" => {
            let tool_name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let tool_args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(store, tool_name, &tool_args) {
                Ok(val) => RpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "content": [{ "type": "text", "text": val.to_string() }]
                    })),
                    error: None,
                },
                Err(err) => RpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "isError": true,
                        "content": [{ "type": "text", "text": err.to_string() }]
                    })),
                    error: None,
                },
            }
        }
        _ => RpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(
                json!({ "code": -32601, "message": format!("Method not found: {}", req.method) }),
            ),
        },
    })
}

fn main() -> Result<()> {
    let args = Args::parse();
    let store = open(&args.db)?;

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Some(resp) = answer(&store, &line) else {
            continue;
        };
        writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
        stdout.flush()?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(store: &Store, tool: &str, arguments: Value) -> Value {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments } });
        answer(store, &line.to_string()).unwrap().result.unwrap()
    }

    #[test]
    fn a_missing_database_is_named_and_not_made() {
        let path =
            std::env::temp_dir().join(format!("crop-steering-none-{}.db", std::process::id()));
        assert!(open(&path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn no_tool_writes_or_moves_anything() {
        let tools = tool_definitions();
        for t in tools["tools"].as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            assert!(
                ["list_", "get_", "lookup_", "preview_"]
                    .iter()
                    .any(|p| name.starts_with(p)),
                "{name}"
            );
        }
    }

    #[test]
    fn bad_input_is_an_error_and_never_ends_the_server() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(
            answer(&store, "{ not json").unwrap().error.unwrap()["code"],
            -32700
        );
        assert!(answer(&store, r#"{"method":"notifications/initialized"}"#).is_none());
        for (tool, args) in [
            ("list_shots", json!({ "zone_id": 4_294_967_297_u64 })),
            ("list_decisions", json!({ "room_id": "nowhere" })),
            (
                "preview_target_changes",
                json!({ "room_id": "nowhere", "zone_id": 1 }),
            ),
            ("open_valve", json!({})),
        ] {
            assert_eq!(ask(&store, tool, args)["isError"], true, "{tool}");
        }
    }
}
