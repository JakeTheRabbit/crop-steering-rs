pub mod models;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{AlertSeverity, FlowVerdict, Phase, TimerProgram, ZoneParams};
use models::{
    ActiveShotRecord, AiDecision, AlertRecord, AlertRule, AppSettings, ChangeLogEntry, DosingPump,
    GrowPlan, GrowRun, Room, ShotEvent, SpotCheckRecord, StrainRecipe, TelemetrySample, Zone,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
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
            "#,
        )?;
        Ok(())
    }

    pub fn get_settings(&self) -> Result<AppSettings> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(settings)?;
        conn.execute(
            "INSERT INTO kv_settings (key, value_json) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![json],
        )?;
        Ok(())
    }

    pub fn set_secret(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(rec)?;
        conn.execute(
            "INSERT INTO active_shots (id, room_id, zone_id, data_json) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![rec.id, rec.room_id, rec.zone_id, json],
        )?;
        Ok(())
    }

    pub fn clear_active_shot(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM active_shots WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_active_shots(&self) -> Result<Vec<ActiveShotRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT data_json FROM active_shots")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse active shot"))
            .collect()
    }

    // ---- Timer Fire Deduplication ----
    pub fn has_timer_fired(&self, fire_key: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO timer_fires (fire_key, fired_at) VALUES (?1, ?2)",
            params![fire_key, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    // ---- Rooms ----
    pub fn list_rooms(&self) -> Result<Vec<Room>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT data_json FROM rooms ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse room"))
            .collect()
    }

    pub fn get_room(&self, room_id: &str) -> Result<Option<Room>> {
        let conn = self.conn.lock().unwrap();
        let row: Option<String> = conn
            .query_row(
                "SELECT data_json FROM rooms WHERE id = ?1",
                params![room_id],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|j| serde_json::from_str(&j).context("parse room"))
            .transpose()
    }

    pub fn upsert_room(&self, room: &Room) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(room)?;
        conn.execute(
            "INSERT INTO rooms (id, data_json) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![room.id, json],
        )?;
        Ok(())
    }

    pub fn delete_room(&self, room_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM zones WHERE room_id = ?1", params![room_id])?;
        conn.execute("DELETE FROM timer_programs WHERE room_id = ?1", params![room_id])?;
        conn.execute("DELETE FROM grow_plans WHERE room_id = ?1", params![room_id])?;
        conn.execute("DELETE FROM dosing_pumps WHERE room_id = ?1", params![room_id])?;
        let n = conn.execute("DELETE FROM rooms WHERE id = ?1", params![room_id])?;
        Ok(n > 0)
    }

    // ---- Zones ----
    pub fn list_zones(&self, room_id: &str) -> Result<Vec<Zone>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT data_json FROM zones WHERE room_id = ?1 ORDER BY id")?;
        let rows = stmt
            .query_map(params![room_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse zone"))
            .collect()
    }

    pub fn get_zone(&self, room_id: &str, zone_id: u32) -> Result<Option<Zone>> {
        let conn = self.conn.lock().unwrap();
        let row: Option<String> = conn
            .query_row(
                "SELECT data_json FROM zones WHERE room_id = ?1 AND id = ?2",
                params![room_id, zone_id],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|j| serde_json::from_str(&j).context("parse zone"))
            .transpose()
    }

    pub fn upsert_zone(&self, zone: &Zone) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(zone)?;
        conn.execute(
            "INSERT INTO zones (room_id, id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(room_id, id) DO UPDATE SET data_json = excluded.data_json",
            params![zone.room_id, zone.id, json],
        )?;
        Ok(())
    }

    pub fn delete_zone(&self, room_id: &str, zone_id: u32) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "DELETE FROM zones WHERE room_id = ?1 AND id = ?2",
            params![room_id, zone_id],
        )?;
        Ok(n > 0)
    }

    // ---- Shot Events ----
    pub fn record_shot(&self, event: &ShotEvent) -> Result<()> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let rows: Vec<String> = match (room_id, zone_id) {
            (Some(r), Some(z)) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM shot_events WHERE room_id = ?1 AND zone_id = ?2 ORDER BY at DESC LIMIT ?3",
                )?;
                let res = stmt
                    .query_map(params![r, z, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                res
            }
            (Some(r), None) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM shot_events WHERE room_id = ?1 ORDER BY at DESC LIMIT ?2",
                )?;
                let res = stmt
                    .query_map(params![r, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                res
            }
            _ => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM shot_events ORDER BY at DESC LIMIT ?1",
                )?;
                let res = stmt
                    .query_map(params![limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                res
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
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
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
        let existing = self.list_alerts(true)?;
        if let Some(found) = existing
            .into_iter()
            .find(|a| a.code == code && a.room_id == room_id && a.zone_id == zone_id)
        {
            return Ok((found, false));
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
            created_at: Utc::now(),
            resolved_at: None,
        };
        let conn = self.conn.lock().unwrap();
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

    pub fn list_alerts(&self, only_active: bool) -> Result<Vec<AlertRecord>> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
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
        alert.resolved_at = Some(Utc::now());
        let updated = serde_json::to_string(&alert)?;
        conn.execute(
            "UPDATE alerts SET active = 0, data_json = ?2 WHERE id = ?1",
            params![alert_id, updated],
        )?;
        Ok(true)
    }

    pub fn list_alert_rules(&self) -> Result<Vec<AlertRule>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT data_json FROM alert_rules ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse alert rule"))
            .collect()
    }

    pub fn upsert_alert_rule(&self, rule: &AlertRule) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(rule)?;
        conn.execute(
            "INSERT INTO alert_rules (id, data_json) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![rule.id, json],
        )?;
        Ok(())
    }

    pub fn delete_alert_rule(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM alert_rules WHERE id = ?1", params![id])? > 0)
    }

    // ---- Grow Runs ----
    pub fn list_runs(&self, room_id: Option<&str>) -> Result<Vec<GrowRun>> {
        let conn = self.conn.lock().unwrap();
        let rows: Vec<String> = if let Some(r) = room_id {
            let mut stmt =
                conn.prepare("SELECT data_json FROM grow_runs WHERE room_id = ?1 ORDER BY id DESC")?;
            let res = stmt
                .query_map(params![r], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            res
        } else {
            let mut stmt = conn.prepare("SELECT data_json FROM grow_runs ORDER BY id DESC")?;
            let res = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            res
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse grow run"))
            .collect()
    }

    pub fn upsert_run(&self, run: &GrowRun) -> Result<()> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let rows: Vec<String> = match (room_id, zone_id) {
            (Some(r), Some(z)) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM spot_checks WHERE room_id = ?1 AND zone_id = ?2 ORDER BY at DESC LIMIT ?3",
                )?;
                let res = stmt
                    .query_map(params![r, z, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                res
            }
            (Some(r), None) => {
                let mut stmt = conn.prepare(
                    "SELECT data_json FROM spot_checks WHERE room_id = ?1 ORDER BY at DESC LIMIT ?2",
                )?;
                let res = stmt
                    .query_map(params![r, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                res
            }
            _ => {
                let mut stmt =
                    conn.prepare("SELECT data_json FROM spot_checks ORDER BY at DESC LIMIT ?1")?;
                let res = stmt
                    .query_map(params![limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                res
            }
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse spot check"))
            .collect()
    }

    // ---- Strain Recipe Library ----
    pub fn list_recipes(&self) -> Result<Vec<StrainRecipe>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT data_json FROM strain_recipes ORDER BY strain ASC")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse strain recipe"))
            .collect()
    }

    pub fn get_recipe(&self, recipe_id: &str) -> Result<Option<StrainRecipe>> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(recipe)?;
        conn.execute(
            "INSERT INTO strain_recipes (id, strain, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET strain = excluded.strain, data_json = excluded.data_json",
            params![recipe.id, recipe.strain, json],
        )?;
        Ok(())
    }

    pub fn delete_recipe(&self, recipe_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM strain_recipes WHERE id = ?1", params![recipe_id])? > 0)
    }

    // ---- Timers ----
    pub fn list_timers(&self, room_id: &str) -> Result<Vec<TimerProgram>> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(program)?;
        conn.execute(
            "INSERT INTO timer_programs (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![program.id, program.room_id, json],
        )?;
        Ok(())
    }

    pub fn delete_timer(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute("DELETE FROM timer_programs WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    // ---- Grow Plans ----
    pub fn get_plan(&self, room_id: &str) -> Result<Option<GrowPlan>> {
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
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
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(pump)?;
        conn.execute(
            "INSERT INTO dosing_pumps (id, room_id, data_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET data_json = excluded.data_json",
            params![pump.id, pump.room_id, json],
        )?;
        Ok(())
    }

    // ---- Change Audit Log ----
    pub fn record_change(&self, entry: &ChangeLogEntry) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(entry)?;
        conn.execute(
            "INSERT INTO change_log (id, created_at, data_json) VALUES (?1, ?2, ?3)",
            params![entry.id, entry.created_at.to_rfc3339(), json],
        )?;
        Ok(())
    }

    pub fn list_changes(&self, limit: usize) -> Result<Vec<ChangeLogEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT data_json FROM change_log ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt
            .query_map(params![limit as i64], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse change"))
            .collect()
    }

    pub fn revert_change(&self, change_id: &str) -> Result<Option<ChangeLogEntry>> {
        let entry: Option<ChangeLogEntry> = {
            let conn = self.conn.lock().unwrap();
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

        if entry.entity_type == "zone_params"
            && let (Some(room_id), Some(zone_id)) = (entry.room_id.as_deref(), entry.zone_id)
            && let Some(mut zone) = self.get_zone(room_id, zone_id)?
        {
            let prev: ZoneParams = serde_json::from_str(&entry.before_json)?;
            zone.params = prev;
            self.upsert_zone(&zone)?;
        }

        entry.reverted = true;
        let conn = self.conn.lock().unwrap();
        let updated = serde_json::to_string(&entry)?;
        conn.execute(
            "UPDATE change_log SET data_json = ?2 WHERE id = ?1",
            params![change_id, updated],
        )?;
        Ok(Some(entry))
    }

    // ---- AI Decision Ledger ----
    pub fn record_ai_decision(&self, decision: &AiDecision) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let json = serde_json::to_string(decision)?;
        conn.execute(
            "INSERT INTO ai_decisions (id, room_id, at, data_json) VALUES (?1, ?2, ?3, ?4)",
            params![decision.id, decision.room_id, decision.at.to_rfc3339(), json],
        )?;
        Ok(())
    }

    pub fn list_ai_decisions(
        &self,
        room_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AiDecision>> {
        let conn = self.conn.lock().unwrap();
        let rows: Vec<String> = if let Some(rid) = room_id {
            let mut stmt = conn.prepare(
                "SELECT data_json FROM ai_decisions WHERE room_id = ?1 ORDER BY at DESC LIMIT ?2",
            )?;
            let res = stmt
                .query_map(params![rid, limit as i64], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            res
        } else {
            let mut stmt =
                conn.prepare("SELECT data_json FROM ai_decisions ORDER BY at DESC LIMIT ?1")?;
            let res = stmt
                .query_map(params![limit as i64], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            res
        };
        rows.into_iter()
            .map(|j| serde_json::from_str(&j).context("parse ai decision"))
            .collect()
    }

    pub fn clear_all_for_reset(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "DELETE FROM rooms; DELETE FROM zones; DELETE FROM active_shots;
             DELETE FROM shot_events; DELETE FROM telemetry_samples;
             DELETE FROM alerts; DELETE FROM alert_rules;
             DELETE FROM timer_programs; DELETE FROM timer_fires;
             DELETE FROM grow_plans; DELETE FROM grow_runs;
             DELETE FROM dosing_pumps; DELETE FROM change_log;
             DELETE FROM ai_decisions; DELETE FROM spot_checks;
             DELETE FROM strain_recipes;",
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
