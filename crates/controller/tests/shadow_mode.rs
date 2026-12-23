//! A whole controller started in shadow, on the seeded demo rooms made to look live: it reads, decides
//! and counts a shot, and not one write of any kind reaches the hardware behind it.
use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crop_steering_controller::Controller;
use crop_steering_engine::{TimerKind, TimerProgram, TimerWindow};
use crop_steering_ha::clock::{Clock, ManualClock};
use crop_steering_ha::simulator::seed_demo_data;
use crop_steering_ha::{EntityState, HardwareBackend, ShadowBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, IrrigationMode, Room};
use std::sync::{Arc, Mutex};

const ROOM: &str = "flower-1";

/// Answers every read with something plausible and writes down everything it is asked to do.
struct Counting {
    clock: Arc<ManualClock>,
    room: Room,
    vwc: Vec<String>,
    reads: Mutex<usize>,
    writes: Mutex<Vec<String>>,
}

impl Counting {
    fn wrote(&self, what: String) {
        self.writes.lock().unwrap().push(what);
    }

    fn state(&self, e: &str) -> (&'static str, Option<&'static str>) {
        let hw = &self.room.hardware;
        let is = |m: &Option<String>| m.as_deref() == Some(e);
        if is(&hw.feed_ec_entity) {
            ("2.4", Some("mS/cm"))
        } else if is(&hw.feed_ph_entity) {
            ("5.9", Some("pH"))
        } else if is(&hw.tank_level_entity) {
            ("76", Some("%"))
        } else if is(&hw.ultrasonic_tank_entity) {
            ("400", Some("mm"))
        } else if is(&hw.air_temp_entity) {
            ("25", Some("°C"))
        } else if is(&hw.humidity_entity) {
            ("66", Some("%"))
        } else if is(&hw.co2_entity) {
            ("700", Some("ppm"))
        } else if self.vwc.iter().any(|v| v == e) {
            ("55", Some("%"))
        } else if e.starts_with("sensor.") {
            ("2.5", None)
        } else {
            ("off", None)
        }
    }
}

#[async_trait]
impl HardwareBackend for Counting {
    fn is_demo(&self) -> bool {
        false
    }
    async fn read_entity(&self, e: &str) -> Result<Option<EntityState>> {
        *self.reads.lock().unwrap() += 1;
        let (state, unit) = self.state(e);
        let now = Some(self.clock.now().to_rfc3339());
        Ok(Some(EntityState {
            entity_id: e.into(),
            state: state.into(),
            unit_of_measurement: unit.map(Into::into),
            friendly_name: None,
            last_changed: now.clone(),
            last_updated: now.clone(),
            last_reported: now,
        }))
    }
    async fn set_switch(&self, e: &str, on: bool) -> Result<()> {
        self.wrote(format!("switch {e} {on}"));
        Ok(())
    }
    async fn set_switch_with_readback(&self, e: &str, on: bool) -> Result<bool> {
        self.wrote(format!("switch {e} {on}"));
        Ok(true)
    }
    async fn history(
        &self,
        _: &str,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        Ok(Vec::new())
    }
    async fn set_number(&self, e: &str, v: f64) -> Result<()> {
        self.wrote(format!("number {e} {v}"));
        Ok(())
    }
    async fn press_button(&self, e: &str) -> Result<()> {
        self.wrote(format!("press {e}"));
        Ok(())
    }
    async fn set_input_text(&self, e: &str, v: &str) -> Result<()> {
        self.wrote(format!("text {e} {v}"));
        Ok(())
    }
    async fn set_climate(&self, e: &str, mode: &str, _: Option<f64>) -> Result<()> {
        self.wrote(format!("climate {e} {mode}"));
        Ok(())
    }
    async fn set_humidifier(&self, e: &str, on: bool, _: Option<f64>) -> Result<()> {
        self.wrote(format!("humidifier {e} {on}"));
        Ok(())
    }
    async fn set_fan_percentage(&self, e: &str, pct: u8) -> Result<()> {
        self.wrote(format!("fan {e} {pct}"));
        Ok(())
    }
    async fn set_light_brightness_pct(&self, e: &str, _: bool, pct: u8) -> Result<()> {
        self.wrote(format!("light {e} {pct}"));
        Ok(())
    }
    async fn search_entities(
        &self,
        _: &str,
        _: Option<&str>,
        _: usize,
    ) -> Result<Vec<EntityState>> {
        Ok(Vec::new())
    }
    async fn notify(&self, _: Option<&str>, title: &str, _: &str) -> Result<()> {
        self.wrote(format!("notify {title}"));
        Ok(())
    }
    async fn health_check(&self) -> Result<bool> {
        Ok(true)
    }
}

#[tokio::test]
async fn shadow_mode_records_a_shot_and_writes_nothing() {
    // A room in shadow behind a live connection, and a room marked live in a process that was itself
    // started in shadow.
    for (mode, wrapped) in [
        (ControlMode::Shadow, false),
        (ControlMode::Shadow, true),
        (ControlMode::Live, true),
    ] {
        let what = format!("{mode:?}, whole process in shadow: {wrapped}");
        let store = Store::open_in_memory().unwrap();
        seed_demo_data(&store).unwrap();
        for id in store.room_ids().unwrap() {
            store.set_control_mode(&id, mode, "test").unwrap();
        }
        let zones = store.list_zones(ROOM).unwrap();
        for z in &zones {
            store
                .update_zone(ROOM, z.id, |z| z.irrigation_mode = IrrigationMode::Timer)
                .unwrap();
        }
        let clock = Arc::new(ManualClock::new(Utc::now()));
        let counting = Arc::new(Counting {
            clock: clock.clone(),
            room: store.get_room(ROOM).unwrap().unwrap(),
            vwc: (zones.iter().flat_map(|z| &z.probes))
                .filter(|p| p.kind == "vwc")
                .map(|p| p.entity_id.clone())
                .collect(),
            reads: Mutex::default(),
            writes: Mutex::default(),
        });
        let backend: Arc<dyn HardwareBackend> = if wrapped {
            Arc::new(ShadowBackend::new(counting.clone()))
        } else {
            counting.clone()
        };
        let ctl = Controller::with_clock(store.clone(), backend, clock.clone());
        ctl.tick_all_rooms(1.0).await.unwrap();
        let shots = || {
            let z = store.get_zone(ROOM, 1).unwrap().unwrap();
            (z.live.shot_count_today, z.live.daily_vol_l)
        };
        let before = shots();
        clock.advance(std::time::Duration::from_secs(30));
        store
            .upsert_timer(&TimerProgram {
                id: "now".into(),
                room_id: ROOM.into(),
                name: "Once".into(),
                kind: TimerKind::OneOff,
                zones: vec![1],
                duration_s: 5.0,
                active: true,
                window: TimerWindow::All,
                sync_time: None,
                interval_min: None,
                frequency_per_day: None,
                start_at: Some(clock.now()),
            })
            .unwrap();
        for _ in 0..3 {
            clock.advance(std::time::Duration::from_secs(60));
            ctl.tick_all_rooms(1.0).await.unwrap();
        }
        assert_eq!(shots().0, before.0 + 1, "{what}: the shot is counted");
        assert!(shots().1 > before.1, "{what}");
        let rows =
            store.list_decisions(ROOM, Some(1), clock.now() - chrono::Duration::hours(1), 100);
        let fired: Vec<_> = (rows.unwrap().into_iter())
            .filter(|r| r.outcome == "would_fire")
            .collect();
        assert_eq!(fired.len(), 1, "{what}");
        assert!(*counting.reads.lock().unwrap() > 20, "{what}: it reads");
        // STOP ALL and the hand switches write nothing there either.
        ctl.stop_all(ROOM).await.unwrap();
        let _ = ctl.toggle_solenoid(ROOM, "recirc", true, None).await;
        let _ = ctl.set_pump_prime(ROOM, None, false).await;
        assert_eq!(
            *counting.writes.lock().unwrap(),
            Vec::<String>::new(),
            "{what}"
        );
    }
}
