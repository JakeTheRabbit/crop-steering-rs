use anyhow::Result;
use clap::Parser;
use crop_steering_engine::{error_code_catalog, lookup_error_code, validate_params};
use crop_steering_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "crop-steering-mcp", about = "Safe Crop Steering MCP Server (stdio JSON-RPC 2.0)")]
struct Args {
    /// Path to the Crop Steering SQLite database
    #[arg(long, env = "CROP_STEERING_DB", default_value = "data/crop-steering.db")]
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
            let zone_id = args
                .get("zone_id")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32);
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(25)
                .min(100) as usize;
            let shots = store.list_shots(room_id, zone_id, limit)?;
            Ok(json!({ "shots": shots }))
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
            let zone_id = args
                .get("zone_id")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| anyhow::anyhow!("zone_id is required"))?
                as u32;
            let zone = store
                .get_zone(room_id, zone_id)?
                .ok_or_else(|| anyhow::anyhow!("zone {zone_id} not found in {room_id}"))?;
            let mut proposed = zone.params.clone();
            if let Some(v) = args.get("p1_target").and_then(|v| v.as_f64()) {
                proposed.p1_target = v;
            }
            if let Some(v) = args.get("p2_threshold").and_then(|v| v.as_f64()) {
                proposed.p2_threshold = v;
            }
            if let Some(v) = args.get("p2_shot_size").and_then(|v| v.as_f64()) {
                proposed.p2_shot_size = v;
            }
            if let Some(v) = args.get("dryback_target").and_then(|v| v.as_f64()) {
                proposed.dryback_target = v;
            }
            if let Some(v) = args.get("ec_target_p2").and_then(|v| v.as_f64()) {
                proposed.ec_target_p2 = v;
            }
            if let Some(v) = args.get("max_daily_volume").and_then(|v| v.as_f64()) {
                proposed.max_daily_volume = v;
            }
            let validated = validate_params(&proposed);
            Ok(json!({
                "note": "Preview only — nothing was written. Apply reviewed changes in the dashboard.",
                "current": zone.params,
                "proposed_validated": validated.params,
                "warnings": validated.warnings
            }))
        }
        _ => anyhow::bail!("unknown tool: {name}"),
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let store = Store::open(&args.db)?;

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let Some(id) = req.id else {
            // Notification (e.g. notifications/initialized) — no response
            continue;
        };

        let resp = match req.method.as_str() {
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
                match call_tool(&store, tool_name, &tool_args) {
                    Ok(val) => RpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(json!({
                            "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val)? }]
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
                error: Some(json!({ "code": -32601, "message": format!("Method not found: {}", req.method) })),
            },
        };

        writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
        stdout.flush()?;
    }

    Ok(())
}
