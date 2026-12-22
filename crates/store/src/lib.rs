pub mod models;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{AlertSeverity, FlowVerdict, Phase, TimerProgram, ZoneParams};
use models::{
    ActiveShotRecord, AiDecision, AlertRecord, AlertRule, AppSettings, ChangeLogEntry, ControlMode,
    DecisionRecord, DosingPump, GrowPlan, GrowRun, Loaded, OpenedDevice, Room, ShotEvent,
    SpotCheckRecord, StrainRecipe, TelemetrySample, Zone,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

/// How long decisions are kept, and the most rows a room may hold.
const DECISION_KEEP: Duration = Duration::days(7);
const DECISION_KEEP_ROWS: i64 = 150_000;
/// An alert a person took down is not raised again for this long.
const DISMISSED_QUIET: Duration = Duration::minutes(30);

/// `new` laid over `current`: only what `new` changed since `base` is taken from it.
fn merge(base: &Value, new: &Value, current: Value) -> Value {
    match (base, new, current) {
        (Value::Object(b), Value::Object(n), Value::Object(mut cur)) => {
            for key in b.keys().filter(|k| !n.contains_key(*k)) {
                cur.remove(key);
            }
            for (key, value) in n {
                let old = b.get(key).unwrap_or(&Value::Null);
                if value == old {
                    continue;
                }
                let now = cur.remove(key).unwrap_or(Value::Null);
                cur.insert(key.clone(), merge(old, value, now));
            }
            Value::Object(cur)
        }
        (_, n, _) => n.clone(),
    }
}

/// Fixed-width UTC, so that text order is time order.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn row_json(conn: &Connection, sql: &str, key: impl rusqlite::Params) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(sql)?
        .query_row(key, |r| r.get(0))
        .optional()?)
}

fn parse<T: DeserializeOwned>(json: &str, what: &str) -> Result<T> {
    serde_json::from_str(json).with_context(|| format!("parse {what}"))
}

/// The stored value with the caller's changes laid over it.
fn merged<T: Serialize + DeserializeOwned>(base: &T, new: &T, current: &T) -> Result<T> {
    Ok(serde_json::from_value(merge(
        &serde_json::to_value(base)?,
        &serde_json::to_value(new)?,
        serde_json::to_value(current)?,
    ))?)
}

/// Rows as they were last read, by their text: a pass reads the same few rows over and over.
struct Parsed<T>(HashMap<String, Arc<T>>);

impl<T: DeserializeOwned> Parsed<T> {
    fn get(&mut self, json: String, what: &str) -> Result<Arc<T>> {
        if let Some(row) = self.0.get(&json) {
            return Ok(row.clone());
        }
        let row = Arc::new(parse::<T>(&json, what)?);
        if self.0.len() >= 256 {
            self.0.clear();
        }
        self.0.insert(json, row.clone());
        Ok(row)
    }
}

/// The one connection, and what was read through it.
struct Db {
    conn: Connection,
    rooms: Parsed<Room>,
    zones: Parsed<Zone>,
}

fn loaded_room(row: Arc<Room>) -> Room {
    let mut room = row.as_ref().clone();
    room.loaded = Loaded(Some(row));
    room
}

fn loaded_zone(row: Arc<Zone>) -> Zone {
    let mut zone = row.as_ref().clone();
    zone.loaded = Loaded(Some(row));
    zone
}

const ROOM_SQL: &str = "SELECT data_json FROM rooms WHERE id = ?1";
const ZONE_SQL: &str = "SELECT data_json FROM zones WHERE room_id = ?1 AND id = ?2";

fn put_room(conn: &Connection, room: &Room) -> Result<()> {
    conn.execute(
        "INSERT INTO rooms (id, data_json) VALUES (?1, ?2)
         ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
        params![room.id, serde_json::to_string(room)?],
    )?;
    Ok(())
}

fn put_zone(conn: &Connection, zone: &Zone) -> Result<()> {
    conn.execute(
        "INSERT INTO zones (room_id, id, data_json) VALUES (?1, ?2, ?3)
         ON CONFLICT(room_id, id) DO UPDATE SET data_json = excluded.data_json",
        params![zone.room_id, zone.id, serde_json::to_string(zone)?],
    )?;
    Ok(())
}

impl Deref for Db {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl DerefMut for Db {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Db>>,
}

impl Store {
    /// The same for every clone of one store, and for no other that is open.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.conn).addr()
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::over(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::over(conn)
    }

    fn over(conn: Connection) -> Result<Self> {
        let store = Self {
            conn: Arc::new(Mutex::new(Db {
                conn,
                rooms: Parsed(HashMap::new()),
                zones: Parsed(HashMap::new()),
            })),
        };
        store.migrate()?;
        Ok(store)
    }

    /// One failed write must not lock the controller out of its own database for good.
    fn lock(&self) -> MutexGuard<'_, Db> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Run `f` as one write no other holder of the database can come between.
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.write_db(|conn, _, _| f(conn))
    }

    fn write_db<T>(
        &self,
        f: impl FnOnce(&Connection, &mut Parsed<Room>, &mut Parsed<Zone>) -> Result<T>,
    ) -> Result<T> {
        let mut db = self.lock();
        let Db { conn, rooms, zones } = &mut *db;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx, rooms, zones)?;
        tx.commit()?;
        Ok(out)
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.lock();
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS kv_settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS rooms (
                id TEXT PRIMARY KEY,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS zones (
                room_id TEXT NOT NULL,
                id INTEGER NOT NULL,
                data_json TEXT NOT NULL,
                PRIMARY KEY (room_id, id)
            );
            CREATE TABLE IF NOT EXISTS active_shots (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                zone_id INTEGER NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS active_sequences (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS runtime_state (
                key TEXT PRIMARY KEY,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS shot_events (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                zone_id INTEGER NOT NULL,
                at TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_shots_room_at ON shot_events(room_id, at DESC);
            CREATE TABLE IF NOT EXISTS telemetry_samples (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                room_id TEXT NOT NULL,
                zone_id INTEGER NOT NULL,
                at TEXT NOT NULL,
                vwc REAL,
                ec REAL,
                feed_ec REAL,
                phase TEXT NOT NULL,
                lights_on INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_telemetry_zone_at ON telemetry_samples(room_id, zone_id, at DESC);
            CREATE TABLE IF NOT EXISTS alerts (
                id TEXT PRIMARY KEY,
                code TEXT NOT NULL,
                room_id TEXT,
                zone_id INTEGER,
                active INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS alert_rules (
                id TEXT PRIMARY KEY,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS timer_programs (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS timer_fires (
                fire_key TEXT PRIMARY KEY,
                fired_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS grow_plans (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS grow_runs (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS dosing_pumps (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS change_log (
                id TEXT PRIMARY KEY,
                created_at TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS ai_decisions (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                at TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_decisions_room_at ON ai_decisions(room_id, at DESC);
            CREATE TABLE IF NOT EXISTS spot_checks (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                zone_id INTEGER NOT NULL,
                at TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_spot_checks_room_at ON spot_checks(room_id, at DESC);
            CREATE TABLE IF NOT EXISTS strain_recipes (
                id TEXT PRIMARY KEY,
                strain TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS decision_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                room_id TEXT NOT NULL,
                zone_id INTEGER NOT NULL,
                at TEXT NOT NULL,
                data_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_decisions_room ON decision_log(room_id, id);
            CREATE TABLE IF NOT EXISTS opened_devices (
                entity_id TEXT PRIMARY KEY,
                data_json TEXT NOT NULL
            );
            "#,
        )?;
        Ok(())
    }

    pub fn get_settings(&self) -> Result<AppSettings> {
        let conn = self.lock();
        let row: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'app_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match row {
            Some(json) => Ok(serde_json::from_str(&json)?),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(settings)?;
        conn.execute(
            "INSERT INTO kv_settings (key, value_json) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![json],
        )?;
        Ok(())
    }

    /// Change the settings as they are now. A copy read earlier would undo an operator's edit.
    pub fn update_settings(&self, f: impl FnOnce(&mut AppSettings)) -> Result<AppSettings> {
        self.write(|conn| {
            let row = row_json(
                conn,
                "SELECT value_json FROM kv_settings WHERE key = 'app_settings'",
                [],
            )?;
            let mut settings = match row {
                Some(json) => parse(&json, "settings")?,
                None => AppSettings::default(),
            };
            f(&mut settings);
            conn.execute(
                "INSERT INTO kv_settings (key, value_json) VALUES ('app_settings', ?1)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![serde_json::to_string(&settings)?],
            )?;
            Ok(settings)
        })
    }

    pub fn set_secret(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock();
        let row: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(row.filter(|s| !s.is_empty()))
    }

    pub fn set_ha_token(&self, token: &str) -> Result<()> {
        self.set_secret("ha_token", token)
    }

    pub fn get_ha_token(&self) -> Result<Option<String>> {
        self.get_secret("ha_token")
    }

    pub fn set_ai_key(&self, key: &str) -> Result<()> {
        self.set_secret("ai_api_key", key)
    }

    pub fn get_ai_key(&self) -> Result<Option<String>> {
        self.get_secret("ai_api_key")
    }

    // ---- Crash-Safe Active Shots (CS-308 / CS-309) ----
    pub fn record_active_shot(&self, rec: &ActiveShotRecord) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(rec)?;
        conn.execute(
            "INSERT INTO active_shots (id, room_id, zone_id, data_json) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![rec.id, rec.room_id, rec.zone_id, json],
        )?;
        Ok(())
    }

    pub fn clear_active_shot(&self, id: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM active_shots WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_active_shots(&self) -> Result<Vec<ActiveShotRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT data_json FROM active_shots")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse active shot"))
            .collect()
    }

    // ---- Crash-safe dosing and manifold runs (CS-803) ----
    pub fn record_active_sequence(&self, rec: &models::ActiveSequenceRecord) -> Result<()> {
        let json = serde_json::to_string(rec)?;
        self.lock().execute(
            "INSERT INTO active_sequences (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![rec.id, rec.room_id, json],
        )?;
        Ok(())
    }

    pub fn clear_active_sequence(&self, id: &str) -> Result<()> {
        self.lock()
            .execute("DELETE FROM active_sequences WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Every run recorded. One that cannot be read comes back as kind "sweep" with nothing listed:
    /// what it had on is not known, so its room's whole manifold must be switched off.
    pub fn list_active_sequences(&self) -> Result<Vec<models::ActiveSequenceRecord>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT id, room_id, data_json FROM active_sequences ORDER BY rowid")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .map(|(id, room_id, json)| {
                serde_json::from_str(&json).unwrap_or_else(|_| models::ActiveSequenceRecord {
                    held_rooms: vec![room_id.clone()],
                    id,
                    room_id,
                    kind: "sweep".into(),
                    label: "a run whose record cannot be read".into(),
                    started_at: Utc::now(),
                    deadline_at: None,
                    boot_id: String::new(),
                    off: Vec::new(),
                    opened: None,
                    watering_at_start: false,
                    restore: Vec::new(),
                    left: Vec::new(),
                    alerted_at: None,
                    solenoid: None,
                    zone_id: None,
                })
            })
            .collect())
    }

    // ---- Small controller state that must survive a restart ----
    pub fn get_runtime_state<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>> {
        let conn = self.lock();
        let row: Option<String> = conn
            .query_row(
                "SELECT data_json FROM runtime_state WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|j| serde_json::from_str(&j).with_context(|| format!("parse runtime state {key}")))
            .transpose()
    }

    pub fn put_runtime_state<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let json = serde_json::to_string(value)?;
        self.lock().execute(
            "INSERT INTO runtime_state (key, data_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET data_json = excluded.data_json",
            params![key, json],
        )?;
        Ok(())
    }

    /// Change a runtime state as it is now, in one step. -> what was stored.
    pub fn update_runtime_state<T: Serialize + DeserializeOwned>(
        &self,
        key: &str,
        f: impl FnOnce(Option<T>) -> T,
    ) -> Result<T> {
        self.write_db(|conn, _, _| {
            let sql = "SELECT data_json FROM runtime_state WHERE key = ?1";
            let current = row_json(conn, sql, params![key])?
                .map(|j| parse(&j, &format!("runtime state {key}")))
                .transpose()?;
            let next = f(current);
            conn.execute(
                "INSERT INTO runtime_state (key, data_json) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET data_json = excluded.data_json",
                params![key, serde_json::to_string(&next)?],
            )?;
            Ok(next)
        })
    }

    // ---- Devices this controller switched on (closed after a crash) ----
    pub fn note_opened(&self, device: &OpenedDevice) -> Result<()> {
        self.lock().execute(
            "INSERT INTO opened_devices (entity_id, data_json) VALUES (?1, ?2)
             ON CONFLICT(entity_id) DO UPDATE SET data_json = excluded.data_json",
            params![device.entity_id, serde_json::to_string(device)?],
        )?;
        Ok(())
    }

    pub fn clear_opened(&self, entity_id: &str) -> Result<()> {
        self.lock().execute(
            "DELETE FROM opened_devices WHERE entity_id = ?1",
            params![entity_id],
        )?;
        Ok(())
    }

    pub fn list_opened(&self) -> Result<Vec<OpenedDevice>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT data_json FROM opened_devices ORDER BY entity_id")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.iter().map(|j| parse(j, "opened device")).collect()
    }

    // ---- Decision log ----
    /// Keep one pass's decisions, and drop what is past the log's bounds now and then.
    pub fn log_decisions(&self, records: &[DecisionRecord]) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        self.write(|conn| {
            let mut last = 0;
            for r in records {
                conn.prepare_cached(
                    "INSERT INTO decision_log (room_id, zone_id, at, data_json) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![r.room_id, r.zone_id, stamp(r.at), serde_json::to_string(r)?])?;
                last = conn.last_insert_rowid();
            }
            if last % 500 < records.len() as i64 {
                let r = &records[0];
                conn.execute(
                    "DELETE FROM decision_log WHERE room_id = ?1 AND at < ?2",
                    params![r.room_id, stamp(r.at - DECISION_KEEP)],
                )?;
                conn.execute(
                    "DELETE FROM decision_log WHERE room_id = ?1 AND id <= (
                         SELECT id FROM decision_log WHERE room_id = ?1
                         ORDER BY id DESC LIMIT 1 OFFSET ?2)",
                    params![r.room_id, DECISION_KEEP_ROWS],
                )?;
            }
            Ok(())
        })
    }

    /// A room's decisions at or after `since`, oldest first.
    pub fn list_decisions(
        &self,
        room_id: &str,
        zone_id: Option<u32>,
        since: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<DecisionRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT data_json FROM decision_log
             WHERE room_id = ?1 AND at >= ?2 AND (?3 IS NULL OR zone_id = ?3)
             ORDER BY id LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(params![room_id, stamp(since), zone_id, limit as i64], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.iter().map(|j| parse(j, "decision")).collect()
    }

    // ---- Timer Fire Deduplication ----
    pub fn has_timer_fired(&self, fire_key: &str) -> Result<bool> {
        let conn = self.lock();
        let row: Option<String> = conn
            .query_row(
                "SELECT fire_key FROM timer_fires WHERE fire_key = ?1",
                params![fire_key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(row.is_some())
    }

    pub fn mark_timer_fired(&self, fire_key: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR IGNORE INTO timer_fires (fire_key, fired_at) VALUES (?1, ?2)",
            params![fire_key, Utc::now().to_rfc3339()],
        )?;
        conn.execute(
            "DELETE FROM timer_fires WHERE fired_at < ?1",
            params![(Utc::now() - Duration::days(7)).to_rfc3339()],
        )?;
        Ok(())
    }

    // ---- Rooms ----
    pub fn list_rooms(&self) -> Result<Vec<Room>> {
        let mut db = self.lock();
        let rows = db
            .prepare_cached("SELECT data_json FROM rooms ORDER BY id")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| Ok(loaded_room(db.rooms.get(j, "room")?)))
            .collect()
    }

    pub fn get_room(&self, room_id: &str) -> Result<Option<Room>> {
        let mut db = self.lock();
        let row = row_json(&db, ROOM_SQL, params![room_id])?;
        row.map(|j| Ok(loaded_room(db.rooms.get(j, "room")?)))
            .transpose()
    }

    /// Every room's id, without reading the rooms: one damaged row must not hide the others.
    pub fn room_ids(&self) -> Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT id FROM rooms ORDER BY id")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Save a room. A copy read from the store writes only the fields changed on it since, so a
    /// slow holder never undoes what an operator did meanwhile. Never changes `control_mode`.
    pub fn upsert_room(&self, room: &Room) -> Result<()> {
        self.write_db(|conn, rooms, _| {
            let current = row_json(conn, ROOM_SQL, params![room.id])?
                .map(|j| rooms.get(j, "room"))
                .transpose()?;
            let mut out = match (&current, &room.loaded.0) {
                (Some(cur), Some(base)) if !Arc::ptr_eq(cur, base) => {
                    merged(base.as_ref(), room, cur)?
                }
                _ => room.clone(),
            };
            out.control_mode = current.map_or(ControlMode::Shadow, |c| c.control_mode);
            put_room(conn, &out)
        })
    }

    /// Change a room as it is now, in one step, so a write never carries back a stale copy of its
    /// other fields. Never changes `control_mode`.
    pub fn update_room(&self, room_id: &str, f: impl FnOnce(&mut Room)) -> Result<Room> {
        self.write_db(|conn, rooms, _| {
            let json = row_json(conn, ROOM_SQL, params![room_id])?
                .with_context(|| format!("room {room_id} not found"))?;
            let mut room = rooms.get(json, "room")?.as_ref().clone();
            let mode = room.control_mode;
            f(&mut room);
            room.control_mode = mode;
            room.loaded = Loaded::default();
            put_room(conn, &room)?;
            room.loaded = Loaded(Some(Arc::new(room.clone())));
            Ok(room)
        })
    }

    /// The one way a room goes live or back to shadow.
    pub fn set_control_mode(&self, room_id: &str, mode: ControlMode, note: &str) -> Result<Room> {
        self.write_db(|conn, rooms, _| {
            let json = row_json(conn, ROOM_SQL, params![room_id])?
                .with_context(|| format!("room {room_id} not found"))?;
            let mut room = rooms.get(json, "room")?.as_ref().clone();
            room.control_mode = mode;
            room.runtime.control_note = note.to_string();
            put_room(conn, &room)?;
            room.loaded = Loaded(Some(Arc::new(room.clone())));
            Ok(room)
        })
    }

    pub fn delete_room(&self, room_id: &str) -> Result<bool> {
        let conn = self.lock();
        conn.execute("DELETE FROM zones WHERE room_id = ?1", params![room_id])?;
        conn.execute(
            "DELETE FROM timer_programs WHERE room_id = ?1",
            params![room_id],
        )?;
        conn.execute(
            "DELETE FROM grow_plans WHERE room_id = ?1",
            params![room_id],
        )?;
        conn.execute(
            "DELETE FROM dosing_pumps WHERE room_id = ?1",
            params![room_id],
        )?;
        let n = conn.execute("DELETE FROM rooms WHERE id = ?1", params![room_id])?;
        Ok(n > 0)
    }

    // ---- Zones ----
    pub fn list_zones(&self, room_id: &str) -> Result<Vec<Zone>> {
        let mut db = self.lock();
        let rows = db
            .prepare_cached("SELECT data_json FROM zones WHERE room_id = ?1 ORDER BY id")?
            .query_map(params![room_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| Ok(loaded_zone(db.zones.get(j, "zone")?)))
            .collect()
    }

    pub fn get_zone(&self, room_id: &str, zone_id: u32) -> Result<Option<Zone>> {
        let mut db = self.lock();
        let row = row_json(&db, ZONE_SQL, params![room_id, zone_id])?;
        row.map(|j| Ok(loaded_zone(db.zones.get(j, "zone")?)))
            .transpose()
    }

    /// Save a zone; a copy read from the store writes only what changed on it (`upsert_room`).
    pub fn upsert_zone(&self, zone: &Zone) -> Result<()> {
        self.write_db(|conn, _, zones| {
            let current = row_json(conn, ZONE_SQL, params![zone.room_id, zone.id])?
                .map(|j| zones.get(j, "zone"))
                .transpose()?;
            match (&current, &zone.loaded.0) {
                (Some(cur), Some(base)) if !Arc::ptr_eq(cur, base) => {
                    put_zone(conn, &merged(base.as_ref(), zone, cur)?)
                }
                _ => put_zone(conn, zone),
            }
        })
    }

    /// Change a zone as it is now, in one step.
    pub fn update_zone(
        &self,
        room_id: &str,
        zone_id: u32,
        f: impl FnOnce(&mut Zone),
    ) -> Result<Zone> {
        self.write_db(|conn, _, zones| {
            let json = row_json(conn, ZONE_SQL, params![room_id, zone_id])?
                .with_context(|| format!("zone {zone_id} not found in {room_id}"))?;
            let mut zone = zones.get(json, "zone")?.as_ref().clone();
            f(&mut zone);
            zone.loaded = Loaded::default();
            put_zone(conn, &zone)?;
            zone.loaded = Loaded(Some(Arc::new(zone.clone())));
            Ok(zone)
        })
    }

    /// Count a shot's water into its zone and, in the same step, save its record as `rec` now is, or drop it
    /// once nothing it opened is left on (`done`). Both or neither: water is never counted twice, and a
    /// shot whose water is not counted is never forgotten.
    pub fn count_shot(
        &self,
        rec: &ActiveShotRecord,
        done: bool,
        f: impl FnOnce(&mut Zone),
    ) -> Result<Zone> {
        let record = serde_json::to_string(rec)?;
        self.write_db(|conn, _, zones| {
            let json = row_json(conn, ZONE_SQL, params![rec.room_id, rec.zone_id])?
                .with_context(|| format!("zone {} not found in {}", rec.zone_id, rec.room_id))?;
            let mut zone = zones.get(json, "zone")?.as_ref().clone();
            f(&mut zone);
            zone.loaded = Loaded::default();
            put_zone(conn, &zone)?;
            if done {
                conn.execute("DELETE FROM active_shots WHERE id = ?1", params![rec.id])?;
            } else {
                conn.execute(
                    "UPDATE active_shots SET data_json = ?2 WHERE id = ?1",
                    params![rec.id, record],
                )?;
            }
            zone.loaded = Loaded(Some(Arc::new(zone.clone())));
            Ok(zone)
        })
    }

    pub fn delete_zone(&self, room_id: &str, zone_id: u32) -> Result<bool> {
        let conn = self.lock();
        let n = conn.execute(
            "DELETE FROM zones WHERE room_id = ?1 AND id = ?2",
            params![room_id, zone_id],
        )?;
        Ok(n > 0)
    }

    // ---- Shot Events ----
    pub fn record_shot(&self, event: &ShotEvent) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(event)?;
        conn.execute(
            "INSERT INTO shot_events (id, room_id, zone_id, at, data_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                event.id,
                event.room_id,
                event.zone_id,
                event.at.to_rfc3339(),
                json
            ],
        )?;
        Ok(())
    }

    pub fn list_shots(
        &self,
        room_id: Option<&str>,
        zone_id: Option<u32>,
        limit: usize,
    ) -> Result<Vec<ShotEvent>> {
        let conn = self.lock();
        let rows: Vec<String> = match (room_id, zone_id) {
            (Some(r), Some(z)) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM shot_events WHERE room_id = ?1 AND zone_id = ?2 ORDER BY at DESC LIMIT ?3",
                )?;
                stmt.query_map(params![r, z, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            }
            (Some(r), None) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM shot_events WHERE room_id = ?1 ORDER BY at DESC LIMIT ?2",
                )?;
                stmt.query_map(params![r, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            }
            _ => {
                let mut stmt =
                    conn.prepare("SELECT data_json FROM shot_events ORDER BY at DESC LIMIT ?1")?;
                stmt.query_map(params![limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            }
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse shot"))
            .collect()
    }

    // ---- Telemetry ----
    #[allow(clippy::too_many_arguments)]
    pub fn append_telemetry(
        &self,
        room_id: &str,
        zone_id: u32,
        at: DateTime<Utc>,
        vwc: Option<f64>,
        ec: Option<f64>,
        feed_ec: Option<f64>,
        phase: Phase,
        lights_on: bool,
    ) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO telemetry_samples (room_id, zone_id, at, vwc, ec, feed_ec, phase, lights_on)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                room_id,
                zone_id,
                at.to_rfc3339(),
                vwc,
                ec,
                feed_ec,
                phase.to_string(),
                if lights_on { 1 } else { 0 }
            ],
        )?;
        Ok(())
    }

    pub fn list_telemetry(
        &self,
        room_id: &str,
        zone_id: u32,
        hours: i64,
    ) -> Result<Vec<TelemetrySample>> {
        let conn = self.lock();
        let since = (Utc::now() - Duration::hours(hours)).to_rfc3339();
        let mut stmt = conn.prepare(
            "SELECT id, room_id, zone_id, at, vwc, ec, feed_ec, phase, lights_on
             FROM telemetry_samples
             WHERE room_id = ?1 AND zone_id = ?2 AND at >= ?3
             ORDER BY at ASC",
        )?;
        let rows = stmt
            .query_map(params![room_id, zone_id, since], |r| {
                let at_s: String = r.get(3)?;
                let phase_s: String = r.get(7)?;
                let lights_i: i32 = r.get(8)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u32>(2)?,
                    at_s,
                    r.get::<_, Option<f64>>(4)?,
                    r.get::<_, Option<f64>>(5)?,
                    r.get::<_, Option<f64>>(6)?,
                    phase_s,
                    lights_i != 0,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut out = Vec::with_capacity(rows.len());
        for (id, room_id, zone_id, at_s, vwc, ec, feed_ec, phase_s, lights_on) in rows {
            let at = DateTime::parse_from_rfc3339(&at_s)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            let phase = match phase_s.as_str() {
                "P0" => Phase::P0,
                "P1" => Phase::P1,
                "P2" => Phase::P2,
                _ => Phase::P3,
            };
            out.push(TelemetrySample {
                id,
                room_id,
                zone_id,
                at,
                vwc,
                ec,
                feed_ec,
                phase,
                lights_on,
            });
        }
        Ok(out)
    }

    // ---- Alerts & Alert Rules ----
    pub fn raise_alert(
        &self,
        code: &str,
        severity: AlertSeverity,
        room_id: Option<String>,
        zone_id: Option<u32>,
        title: impl Into<String>,
        message: impl Into<String>,
    ) -> Result<(AlertRecord, bool)> {
        self.raise_alert_at(Utc::now(), code, severity, room_id, zone_id, title, message)
    }

    /// Raise an alert, or bring the one already up for this code, room and zone up to date. One a
    /// person just took down stays down for `DISMISSED_QUIET`.
    #[allow(clippy::too_many_arguments)]
    pub fn raise_alert_at(
        &self,
        at: DateTime<Utc>,
        code: &str,
        severity: AlertSeverity,
        room_id: Option<String>,
        zone_id: Option<u32>,
        title: impl Into<String>,
        message: impl Into<String>,
    ) -> Result<(AlertRecord, bool)> {
        let conn = self.lock();
        if let Some(json) = row_json(
            &conn,
            "SELECT data_json FROM alerts
             WHERE active = 1 AND code = ?1 AND room_id IS ?2 AND zone_id IS ?3 LIMIT 1",
            params![code, room_id, zone_id],
        )? {
            let mut alert: AlertRecord = parse(&json, "alert")?;
            let (title, message) = (title.into(), message.into());
            if (&alert.title, &alert.message) != (&title, &message) || alert.severity != severity {
                (alert.title, alert.message, alert.severity) = (title, message, severity);
                conn.execute(
                    "UPDATE alerts SET data_json = ?2 WHERE id = ?1",
                    params![alert.id, serde_json::to_string(&alert)?],
                )?;
            }
            return Ok((alert, false));
        }
        if let Some(json) = row_json(
            &conn,
            "SELECT data_json FROM alerts
             WHERE active = 0 AND code = ?1 AND room_id IS ?2 AND zone_id IS ?3
             ORDER BY rowid DESC LIMIT 1",
            params![code, room_id, zone_id],
        )? {
            let last: AlertRecord = parse(&json, "alert")?;
            if last.dismissed
                && last
                    .resolved_at
                    .is_some_and(|t| t <= at && at - t < DISMISSED_QUIET)
            {
                return Ok((last, false));
            }
        }
        let alert = AlertRecord {
            id: Uuid::new_v4().to_string(),
            code: code.into(),
            severity,
            room_id: room_id.clone(),
            zone_id,
            title: title.into(),
            message: message.into(),
            active: true,
            created_at: at,
            resolved_at: None,
            pushed_at: None,
            dismissed: false,
        };
        let json = serde_json::to_string(&alert)?;
        conn.execute(
            "INSERT INTO alerts (id, code, room_id, zone_id, active, created_at, data_json)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
            params![
                alert.id,
                alert.code,
                alert.room_id,
                alert.zone_id,
                alert.created_at.to_rfc3339(),
                json
            ],
        )?;
        Ok((alert, true))
    }

    /// Note that an alert went out as a notification.
    pub fn alert_pushed(&self, alert_id: &str, at: DateTime<Utc>) -> Result<()> {
        let conn = self.lock();
        let Some(json) = row_json(
            &conn,
            "SELECT data_json FROM alerts WHERE id = ?1",
            params![alert_id],
        )?
        else {
            return Ok(());
        };
        let mut alert: AlertRecord = parse(&json, "alert")?;
        alert.pushed_at = Some(at);
        conn.execute(
            "UPDATE alerts SET data_json = ?2 WHERE id = ?1",
            params![alert_id, serde_json::to_string(&alert)?],
        )?;
        Ok(())
    }

    /// The condition behind an alert is over: take it down. True when one was up.
    pub fn clear_alert(
        &self,
        at: DateTime<Utc>,
        code: &str,
        room_id: Option<&str>,
        zone_id: Option<u32>,
    ) -> Result<bool> {
        let conn = self.lock();
        let Some(json) = row_json(
            &conn,
            "SELECT data_json FROM alerts
             WHERE active = 1 AND code = ?1 AND room_id IS ?2 AND zone_id IS ?3 LIMIT 1",
            params![code, room_id, zone_id],
        )?
        else {
            return Ok(false);
        };
        let mut alert: AlertRecord = parse(&json, "alert")?;
        alert.active = false;
        alert.resolved_at = Some(at);
        conn.execute(
            "UPDATE alerts SET active = 0, data_json = ?2 WHERE id = ?1",
            params![alert.id, serde_json::to_string(&alert)?],
        )?;
        Ok(true)
    }

    pub fn list_alerts(&self, only_active: bool) -> Result<Vec<AlertRecord>> {
        let conn = self.lock();
        let sql = if only_active {
            "SELECT data_json FROM alerts WHERE active = 1 ORDER BY created_at DESC"
        } else {
            "SELECT data_json FROM alerts ORDER BY created_at DESC LIMIT 200"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse alert"))
            .collect()
    }

    pub fn dismiss_alert(&self, alert_id: &str) -> Result<bool> {
        let alert = {
            let conn = self.lock();
            let row: Option<String> = conn
                .query_row(
                    "SELECT data_json FROM alerts WHERE id = ?1",
                    params![alert_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(json) = row else {
                return Ok(false);
            };
            let mut alert: AlertRecord = serde_json::from_str(&json)?;
            alert.active = false;
            alert.dismissed = true;
            alert.resolved_at = Some(Utc::now());
            let updated = serde_json::to_string(&alert)?;
            conn.execute(
                "UPDATE alerts SET active = 0, data_json = ?2 WHERE id = ?1",
                params![alert_id, updated],
            )?;
            alert
        };
        // A person who takes this one down lets the zone water again.
        if alert.code == "CS-312"
            && let (Some(room), Some(zone)) = (&alert.room_id, alert.zone_id)
            && self.get_zone(room, zone)?.is_some()
        {
            self.update_zone(room, zone, |z| {
                z.live.max_run_latched_at = None;
                z.live.capped_in_a_row = 0;
            })?;
        }
        Ok(true)
    }

    pub fn list_alert_rules(&self) -> Result<Vec<AlertRule>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT data_json FROM alert_rules ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse alert rule"))
            .collect()
    }

    pub fn upsert_alert_rule(&self, rule: &AlertRule) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(rule)?;
        conn.execute(
            "INSERT INTO alert_rules (id, data_json) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![rule.id, json],
        )?;
        Ok(())
    }

    pub fn delete_alert_rule(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute("DELETE FROM alert_rules WHERE id = ?1", params![id])? > 0)
    }

    // ---- Grow Runs ----
    pub fn list_runs(&self, room_id: Option<&str>) -> Result<Vec<GrowRun>> {
        let conn = self.lock();
        let rows: Vec<String> = if let Some(r) = room_id {
            let mut stmt = conn
                .prepare("SELECT data_json FROM grow_runs WHERE room_id = ?1 ORDER BY id DESC")?;
            stmt.query_map(params![r], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare("SELECT data_json FROM grow_runs ORDER BY id DESC")?;
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse grow run"))
            .collect()
    }

    pub fn upsert_run(&self, run: &GrowRun) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(run)?;
        conn.execute(
            "INSERT INTO grow_runs (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![run.id, run.room_id, json],
        )?;
        Ok(())
    }

    pub fn set_golden_run(&self, run_id: &str) -> Result<Option<GrowRun>> {
        let all = self.list_runs(None)?;
        let Some(target) = all.iter().find(|r| r.id == run_id).cloned() else {
            return Ok(None);
        };
        let mut updated_target = None;
        for mut r in all {
            if r.room_id == target.room_id {
                let should_be_golden = r.id == run_id;
                if r.is_golden != should_be_golden {
                    r.is_golden = should_be_golden;
                    self.upsert_run(&r)?;
                }
                if should_be_golden {
                    updated_target = Some(r);
                }
            }
        }
        Ok(updated_target.or(Some(target)))
    }

    // ---- Floor Mode Spot Checks ----
    pub fn record_spot_check(&self, rec: &SpotCheckRecord) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(rec)?;
        conn.execute(
            "INSERT INTO spot_checks (id, room_id, zone_id, at, data_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![rec.id, rec.room_id, rec.zone_id, rec.at.to_rfc3339(), json],
        )?;
        Ok(())
    }

    pub fn list_spot_checks(
        &self,
        room_id: Option<&str>,
        zone_id: Option<u32>,
        limit: usize,
    ) -> Result<Vec<SpotCheckRecord>> {
        let conn = self.lock();
        let rows: Vec<String> = match (room_id, zone_id) {
            (Some(r), Some(z)) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM spot_checks WHERE room_id = ?1 AND zone_id = ?2 ORDER BY at DESC LIMIT ?3",
                )?;
                stmt.query_map(params![r, z, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            }
            (Some(r), None) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM spot_checks WHERE room_id = ?1 ORDER BY at DESC LIMIT ?2",
                )?;
                stmt.query_map(params![r, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            }
            _ => {
                let mut stmt =
                    conn.prepare("SELECT data_json FROM spot_checks ORDER BY at DESC LIMIT ?1")?;
                stmt.query_map(params![limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            }
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse spot check"))
            .collect()
    }

    // ---- Strain Recipe Library ----
    pub fn list_recipes(&self) -> Result<Vec<StrainRecipe>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT data_json FROM strain_recipes ORDER BY strain ASC")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse strain recipe"))
            .collect()
    }

    pub fn get_recipe(&self, recipe_id: &str) -> Result<Option<StrainRecipe>> {
        let conn = self.lock();
        let row: Option<String> = conn
            .query_row(
                "SELECT data_json FROM strain_recipes WHERE id = ?1",
                params![recipe_id],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|j| serde_json::from_str(&j).context("parse strain recipe"))
            .transpose()
    }

    pub fn upsert_recipe(&self, recipe: &StrainRecipe) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(recipe)?;
        conn.execute(
            "INSERT INTO strain_recipes (id, strain, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET strain = excluded.strain, data_json = excluded.data_json",
            params![recipe.id, recipe.strain, json],
        )?;
        Ok(())
    }

    pub fn delete_recipe(&self, recipe_id: &str) -> Result<bool> {
        let conn = self.lock();
        Ok(conn.execute(
            "DELETE FROM strain_recipes WHERE id = ?1",
            params![recipe_id],
        )? > 0)
    }

    // ---- Timers ----
    pub fn list_timers(&self, room_id: &str) -> Result<Vec<TimerProgram>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT data_json FROM timer_programs WHERE room_id = ?1 ORDER BY id")?;
        let rows = stmt
            .query_map(params![room_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse timer"))
            .collect()
    }

    pub fn upsert_timer(&self, program: &TimerProgram) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(program)?;
        conn.execute(
            "INSERT INTO timer_programs (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![program.id, program.room_id, json],
        )?;
        Ok(())
    }

    pub fn delete_timer(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        let changed = conn.execute("DELETE FROM timer_programs WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    // ---- Grow Plans ----
    pub fn get_plan(&self, room_id: &str) -> Result<Option<GrowPlan>> {
        let conn = self.lock();
        let row: Option<String> = conn
            .query_row(
                "SELECT data_json FROM grow_plans WHERE room_id = ?1 LIMIT 1",
                params![room_id],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|j| serde_json::from_str(&j).context("parse plan"))
            .transpose()
    }

    pub fn upsert_plan(&self, plan: &GrowPlan) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(plan)?;
        conn.execute(
            "INSERT INTO grow_plans (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![plan.id, plan.room_id, json],
        )?;
        Ok(())
    }

    // ---- Dosing Pumps ----
    pub fn list_dosing_pumps(&self, room_id: &str) -> Result<Vec<DosingPump>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT data_json FROM dosing_pumps WHERE room_id = ?1 ORDER BY id")?;
        let rows = stmt
            .query_map(params![room_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse dosing pump"))
            .collect()
    }

    pub fn upsert_dosing_pump(&self, pump: &DosingPump) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(pump)?;
        conn.execute(
            "INSERT INTO dosing_pumps (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![pump.id, pump.room_id, json],
        )?;
        Ok(())
    }

    pub fn delete_dosing_pump(&self, room_id: &str, pump_id: &str) -> Result<bool> {
        let n = self.lock().execute(
            "DELETE FROM dosing_pumps WHERE room_id = ?1 AND id = ?2",
            params![room_id, pump_id],
        )?;
        Ok(n > 0)
    }

    // ---- Change Audit Log ----
    pub fn record_change(&self, entry: &ChangeLogEntry) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(entry)?;
        conn.execute(
            "INSERT INTO change_log (id, created_at, data_json) VALUES (?1, ?2, ?3)",
            params![entry.id, entry.created_at.to_rfc3339(), json],
        )?;
        Ok(())
    }

    pub fn list_changes(&self, limit: usize) -> Result<Vec<ChangeLogEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT data_json FROM change_log ORDER BY created_at DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse change"))
            .collect()
    }

    pub fn revert_change(&self, change_id: &str) -> Result<Option<ChangeLogEntry>> {
        let entry: Option<ChangeLogEntry> = {
            let conn = self.lock();
            let row: Option<String> = conn
                .query_row(
                    "SELECT data_json FROM change_log WHERE id = ?1",
                    params![change_id],
                    |r| r.get(0),
                )
                .optional()?;
            row.map(|j| serde_json::from_str(&j)).transpose()?
        };
        let Some(mut entry) = entry else {
            return Ok(None);
        };
        if entry.reverted {
            return Ok(Some(entry));
        }

        if entry.entity_type != "zone_params" {
            bail!("a change of a {} cannot be undone here", entry.entity_type);
        }
        let (Some(room_id), Some(zone_id)) = (entry.room_id.as_deref(), entry.zone_id) else {
            bail!("the change names no zone, so it cannot be undone");
        };
        if self.get_zone(room_id, zone_id)?.is_none() {
            bail!("zone {zone_id} is gone, so its change cannot be undone");
        }
        // Only what this change moved goes back: a later edit of something else stays.
        let before: ZoneParams = parse(&entry.before_json, "change")?;
        let after: ZoneParams = parse(&entry.after_json, "change")?;
        let mut undone = Ok(());
        self.update_zone(room_id, zone_id, |z| {
            match merged(&after, &before, &z.params) {
                Ok(p) => z.params = p,
                Err(e) => undone = Err(e),
            }
        })?;
        undone?;

        entry.reverted = true;
        let conn = self.lock();
        let updated = serde_json::to_string(&entry)?;
        conn.execute(
            "UPDATE change_log SET data_json = ?2 WHERE id = ?1",
            params![change_id, updated],
        )?;
        Ok(Some(entry))
    }

    // ---- AI Decision Ledger ----
    pub fn record_ai_decision(&self, decision: &AiDecision) -> Result<()> {
        let conn = self.lock();
        let json = serde_json::to_string(decision)?;
        conn.execute(
            "INSERT INTO ai_decisions (id, room_id, at, data_json) VALUES (?1, ?2, ?3, ?4)",
            params![
                decision.id,
                decision.room_id,
                decision.at.to_rfc3339(),
                json
            ],
        )?;
        Ok(())
    }

    pub fn list_ai_decisions(
        &self,
        room_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AiDecision>> {
        let conn = self.lock();
        let rows: Vec<String> = if let Some(rid) = room_id {
            let mut stmt = conn.prepare(
                "SELECT data_json FROM ai_decisions WHERE room_id = ?1 ORDER BY at DESC LIMIT ?2",
            )?;
            stmt.query_map(params![rid, limit as i64], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt =
                conn.prepare("SELECT data_json FROM ai_decisions ORDER BY at DESC LIMIT ?1")?;
            stmt.query_map(params![limit as i64], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse ai decision"))
            .collect()
    }

    pub fn clear_all_for_reset(&self) -> Result<()> {
        let conn = self.lock();
        conn.execute_batch(
            "DELETE FROM rooms; DELETE FROM zones; DELETE FROM active_shots;
             DELETE FROM shot_events; DELETE FROM telemetry_samples;
             DELETE FROM alerts; DELETE FROM alert_rules;
             DELETE FROM timer_programs; DELETE FROM timer_fires;
             DELETE FROM grow_plans; DELETE FROM grow_runs;
             DELETE FROM dosing_pumps; DELETE FROM change_log;
             DELETE FROM ai_decisions; DELETE FROM spot_checks;
             DELETE FROM strain_recipes; DELETE FROM decision_log;",
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_shot_event(
        room_id: &str,
        zone: &Zone,
        kind: &str,
        status: &str,
        reason: &str,
        size_pct: f64,
        duration_s: u64,
        commanded_l: f64,
        metered_l: Option<f64>,
        flow_verdict: FlowVerdict,
    ) -> ShotEvent {
        ShotEvent {
            id: Uuid::new_v4().to_string(),
            room_id: room_id.to_string(),
            zone_id: zone.id,
            zone_name: zone.name.clone(),
            at: Utc::now(),
            phase: zone.live.phase,
            kind: kind.to_string(),
            status: status.to_string(),
            reason: reason.to_string(),
            size_pct,
            duration_s,
            commanded_l: (commanded_l * 100.0).round() / 100.0,
            metered_l: metered_l.map(|v| (v * 100.0).round() / 100.0),
            flow_verdict,
            vwc_before: zone.live.vwc,
            vwc_after: None,
            ec_before: zone.live.ec,
        }
    }
}
