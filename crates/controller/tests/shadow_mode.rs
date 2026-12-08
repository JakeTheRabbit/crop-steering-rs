//! Shadow mode: the controller runs against live-shaped reads, and every
//! actuation is recorded on the wrapper instead of reaching the inner backend.

use chrono::{Duration, Utc};
use crop_steering_controller::Controller;
use crop_steering_engine::{TimerKind, TimerProgram, TimerWindow};
use crop_steering_ha::simulator::seed_demo_data;
use crop_steering_ha::{EntityState, HardwareBackend, ShadowAction, ShadowBackend};
use crop_steering_store::Store;
use crop_steering_store::models::IrrigationMode;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

/// Inner backend that counts every read and every write. Writes also stamp the
/// entity so a leaked actuation cannot hide behind a later "off" readback.
struct CountingBackend {
    reads: Mutex<Vec<String>>,
    writes: Mutex<Vec<String>>,
    states: Mutex<HashMap<String, String>>,
}

impl CountingBackend {
    fn new() -> Self {
        Self {
            reads: Mutex::new(Vec::new()),
            writes: Mutex::new(Vec::new()),
            states: Mutex::new(HashMap::new()),
        }
    }

    fn read_count(&self) -> usize {
        self.reads.lock().expect("read log").len()
    }

    fn write_count(&self) -> usize {
        self.writes.lock().expect("write log").len()
    }

    fn reads(&self) -> Vec<String> {
        self.reads.lock().expect("read log").clone()
    }

    fn state_of(&self, entity_id: &str) -> Option<String> {
        self.states.lock().expect("states").get(entity_id).cloned()
    }
}

fn entity(entity_id: &str, state: &str, unit: Option<&str>) -> EntityState {
    EntityState {
        entity_id: entity_id.to_string(),
        state: state.to_string(),
        unit_of_measurement: unit.map(str::to_string),
        friendly_name: Some(entity_id.to_string()),
        last_changed: Some(Utc::now().to_rfc3339()),
    }
}

fn synthetic(entity_id: &str) -> EntityState {
    if entity_id.starts_with("sensor.") {
        let (state, unit) = if entity_id.contains("_ec") {
            ("2.40", Some("mS/cm"))
        } else if entity_id.contains("ph") {
            ("5.90", Some("pH"))
        } else if entity_id.contains("tank") {
            ("76.0", Some("%"))
        } else if entity_id.contains("temp") {
            ("25.0", Some("°C"))
        } else if entity_id.contains("humidity") || entity_id.contains("vwc") {
            ("66.0", Some("%"))
        } else if entity_id.contains("co2") {
            ("1200", Some("ppm"))
        } else {
            ("1.0", None)
        };
        entity(entity_id, state, unit)
    } else if entity_id.starts_with("climate.") {
        entity(entity_id, "cool", None)
    } else {
        // Switches, valves, fans, lights, text helpers: resting / off.
        entity(entity_id, "off", None)
    }
}

fn ready<'a, T: Send + 'static>(value: T) -> Pin<Box<dyn Future<Output = T> + Send + 'a>> {
    Box::pin(std::future::ready(value))
}

// `HardwareBackend` is an `async_trait` trait. This crate does not depend on
// `async-trait`, so the impl matches the expanded early-bound lifetimes directly.
impl HardwareBackend for CountingBackend {
    fn is_demo(&self) -> bool {
        false
    }

    fn read_entity<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<EntityState>>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let entity_id = entity_id.to_string();
        self.reads.lock().expect("read log").push(entity_id.clone());
        let stored = self.states.lock().expect("states").get(&entity_id).cloned();
        ready(Ok(Some(match stored {
            Some(state) => entity(&entity_id, &state, None),
            None => synthetic(&entity_id),
        })))
    }

    fn set_switch_with_readback<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        turn_on: bool,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let entity_id = entity_id.to_string();
        self.writes
            .lock()
            .expect("write log")
            .push(format!("set_switch {entity_id} {turn_on}"));
        self.states
            .lock()
            .expect("states")
            .insert(entity_id, format!("written:{turn_on}"));
        ready(Ok(true))
    }

    fn set_number<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        value: f64,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let entity_id = entity_id.to_string();
        self.writes
            .lock()
            .expect("write log")
            .push(format!("set_number {entity_id} {value}"));
        ready(Ok(()))
    }

    fn press_button<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let entity_id = entity_id.to_string();
        self.writes
            .lock()
            .expect("write log")
            .push(format!("press_button {entity_id}"));
        ready(Ok(()))
    }

    fn set_input_text<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        value: &'life2 str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.writes
            .lock()
            .expect("write log")
            .push(format!("set_input_text {entity_id} {value}"));
        ready(Ok(()))
    }

    fn set_climate<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        hvac_mode: &'life2 str,
        temperature_c: Option<f64>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.writes.lock().expect("write log").push(format!(
            "set_climate {entity_id} {hvac_mode} {temperature_c:?}"
        ));
        ready(Ok(()))
    }

    fn set_humidifier<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        on: bool,
        target_rh: Option<f64>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.writes
            .lock()
            .expect("write log")
            .push(format!("set_humidifier {entity_id} {on} {target_rh:?}"));
        ready(Ok(()))
    }

    fn set_fan_percentage<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        percentage: u8,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.writes
            .lock()
            .expect("write log")
            .push(format!("set_fan {entity_id} {percentage}"));
        ready(Ok(()))
    }

    fn set_light_brightness_pct<'life0, 'life1, 'async_trait>(
        &'life0 self,
        entity_id: &'life1 str,
        on: bool,
        brightness_pct: u8,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.writes
            .lock()
            .expect("write log")
            .push(format!("set_light {entity_id} {on} {brightness_pct}"));
        ready(Ok(()))
    }

    fn search_entities<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        query: &'life1 str,
        domain: Option<&'life2 str>,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<EntityState>>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.reads
            .lock()
            .expect("read log")
            .push(format!("search {query} {domain:?} {limit}"));
        ready(Ok(Vec::new()))
    }

    fn notify<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        target: Option<&'life1 str>,
        title: &'life2 str,
        message: &'life3 str,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.writes
            .lock()
            .expect("write log")
            .push(format!("notify {target:?} {title} {message}"));
        ready(Ok(()))
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        self.reads.lock().expect("read log").push("health".into());
        ready(Ok(true))
    }
}

#[tokio::test]
async fn shadow_mode_records_irrigation_shot_and_writes_nothing() {
    let store = Store::open_in_memory().unwrap();
    seed_demo_data(&store).unwrap();

    // One known shot on flower-1. Veg's seeded lights-on timer is 45s and would
    // otherwise run for real wall time once is_demo() is false.
    let mut veg = store.get_room("veg-1").unwrap().unwrap();
    veg.active = false;
    veg.watering_enabled = false;
    veg.climate.enabled = false;
    store.upsert_room(&veg).unwrap();
    for mut timer in store.list_timers("veg-1").unwrap() {
        timer.active = false;
        store.upsert_timer(&timer).unwrap();
    }

    let mut flower = store.get_room("flower-1").unwrap().unwrap();
    flower.pump_prime_s = 0.0;
    flower.main_line_lead_s = 0.0;
    store.upsert_room(&flower).unwrap();
    for mut zone in store.list_zones("flower-1").unwrap() {
        zone.irrigation_mode = IrrigationMode::Timer;
        store.upsert_zone(&zone).unwrap();
    }
    let shots_before = store
        .get_zone("flower-1", 1)
        .unwrap()
        .unwrap()
        .live
        .shot_count_today;

    store
        .upsert_timer(&TimerProgram {
            id: "shadow-shot".into(),
            room_id: "flower-1".into(),
            name: "Shadow irrigation shot".into(),
            kind: TimerKind::OneOff,
            zones: vec![1],
            duration_s: 5.0,
            active: true,
            window: TimerWindow::All,
            sync_time: None,
            interval_min: None,
            frequency_per_day: None,
            start_at: Some(Utc::now() - Duration::seconds(10)),
        })
        .unwrap();

    let inner = Arc::new(CountingBackend::new());
    let shadow = ShadowBackend::new(Arc::clone(&inner) as Arc<dyn HardwareBackend>);
    let recorded = shadow.recorded();
    let ctrl = Controller::new(store.clone(), Arc::new(shadow));

    // Three ticks: the one-off shot lands on the first, and the later ticks must
    // not fire it again. Five seconds is the shortest live shot the controller will run.
    for _ in 0..3 {
        ctrl.tick_all_rooms(1.0).await.unwrap();
    }

    assert_eq!(
        inner.write_count(),
        0,
        "shadow mode forwarded a write: {:?}",
        inner.writes.lock().unwrap()
    );
    assert!(
        inner.read_count() > 0,
        "controller never read the inner backend"
    );
    let reads = inner.reads();
    assert!(
        reads.iter().any(|id| id == "sensor.f1_feed_ec"),
        "live feed EC was not read: {reads:?}"
    );
    assert!(
        reads.iter().any(|id| id == "switch.f1_waste_valve"),
        "waste-valve guard did not read hardware: {reads:?}"
    );
    assert_eq!(
        inner.state_of("switch.f1_zone_1_valve"),
        None,
        "zone valve state changed on the inner backend"
    );
    assert_eq!(
        inner
            .read_entity("switch.f1_zone_1_valve")
            .await
            .unwrap()
            .unwrap()
            .state,
        "off"
    );

    let actions = recorded.lock().expect("shadow log").clone();
    let pump_on = actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                ShadowAction::SetSwitch { entity_id, turn_on: true }
                    if entity_id == "switch.f1_irrigation_pump"
            )
        })
        .count();
    assert_eq!(pump_on, 1, "expected one pump-on decision, got {actions:?}");

    let valve_open = actions.iter().position(|action| {
        matches!(
            action,
            ShadowAction::SetSwitch { entity_id, turn_on: true }
                if entity_id == "switch.f1_zone_1_valve"
        )
    });
    let valve_close = actions.iter().position(|action| {
        matches!(
            action,
            ShadowAction::SetSwitch { entity_id, turn_on: false }
                if entity_id == "switch.f1_zone_1_valve"
        )
    });
    assert!(
        valve_open.is_some() && valve_close.is_some() && valve_open < valve_close,
        "zone valve was not opened then closed: {actions:?}"
    );
    assert!(
        actions.iter().any(|action| matches!(
            action,
            ShadowAction::SetSwitch { entity_id, turn_on: true }
                if entity_id == "switch.f1_mainline_valve"
        )),
        "main line was not commanded on: {actions:?}"
    );
    assert!(
        actions.iter().any(|action| matches!(
            action,
            ShadowAction::SetInputText { entity_id, value }
                if entity_id == "input_text.f1_active_shot"
                    && value.contains("switch.f1_zone_1_valve")
        )),
        "watchdog payload was not recorded: {actions:?}"
    );
    assert!(
        actions.iter().any(|action| matches!(
            action,
            ShadowAction::SetClimate { entity_id, hvac_mode, temperature_c }
                if entity_id == "climate.f1_mini_split_ac"
                    && !hvac_mode.is_empty()
                    && temperature_c.is_some()
        )),
        "climate decision was not recorded: {actions:?}"
    );

    let shots_after = store
        .get_zone("flower-1", 1)
        .unwrap()
        .unwrap()
        .live
        .shot_count_today;
    assert_eq!(shots_after, shots_before + 1);
}
