//! Adding, changing, calibrating and removing a dosing pump of a live room.
mod fake;
use crop_steering_controller::Controller;
use crop_steering_ha::clock::Clock;
use crop_steering_store::models::{ControlMode, DosingPump};
use fake::*;
use std::sync::Arc;

fn live() -> (Rig, Controller) {
    let r = Rig::new();
    r.store
        .set_control_mode(&r.room, ControlMode::Live, "test")
        .unwrap();
    let hw: Arc<Fake> = r.hw.clone();
    let clock: Arc<dyn Clock> = r.clock.clone();
    let ctl = Controller::with_clock(r.store.clone(), hw, clock);
    (r, ctl)
}

/// A pump as a person sets it up: controls only.
fn new_pump() -> DosingPump {
    let mut p = dosing_pump("", "grow", "grow", 0.0);
    p.id = String::new();
    p.calibrated_ml_per_s = 0.0;
    (p.setup.dosing_entity, p.setup.flow_entity, p.setup.max_ml) = (None, None, None);
    p
}

fn wire(r: &Rig) {
    r.hw.lock().dosers.insert(
        "grow",
        Doser {
            id: "grow",
            runs: 1.0,
            ph_move: None,
        },
    );
    r.hw.set_unit(&volume_of("grow"), "25", "mL");
    r.hw.set(&dosing_of("grow"), "off");
    r.hw.set(&power_of("grow"), "off");
    r.hw.set(&start_of("grow"), "unknown");
}

#[test]
fn a_new_pump_doses_only_once_it_is_set_up_and_calibrated() {
    let (r, ctl) = live();
    wire(&r);
    let mut p = ctl.upsert_dosing_pump(&r.room, new_pump()).unwrap();
    assert!(!p.id.is_empty() && p.room_id == r.room);
    let id = p.id.clone();
    let refused = |why: &str| {
        let e = run_dose(&ctl, &r, &id).unwrap_err();
        assert!(e.contains(why), "{e}");
        assert!(r.hw.on_now().is_empty());
        let pressed = |c: &String| c.contains(&start_of("grow"));
        assert!(!r.hw.calls().iter().any(pressed), "{why}: pressed");
    };
    refused("dosing sensor");
    p.setup.dosing_entity = Some(dosing_of("grow"));
    p = ctl.upsert_dosing_pump(&r.room, p).unwrap();
    refused("largest dose");
    p.setup.max_ml = Some(50.0);
    p = ctl.upsert_dosing_pump(&r.room, p).unwrap();
    refused("not calibrated");
    // Its own flow number is no measurement either.
    r.hw.set_unit(&flow_of("grow"), "10", "mL/s");
    p.setup.flow_entity = Some(flow_of("grow"));
    p = ctl.upsert_dosing_pump(&r.room, p).unwrap();
    refused("not calibrated");
    // A flow typed in without its date is not taken.
    p.calibrated_ml_per_s = 10.0;
    assert!(ctl.upsert_dosing_pump(&r.room, p.clone()).is_err());
    assert!(ctl.calibrate_dosing_pump(&r.room, &id, 0.0, 30.0).is_err());
    assert!(ctl.calibrate_dosing_pump(&r.room, &id, 300.0, 1.0).is_err());
    let done = ctl
        .calibrate_dosing_pump(&r.room, &id, 300.0, 30.0)
        .unwrap();
    assert_eq!(done.calibrated_ml_per_s, 10.0);
    assert_eq!(done.setup.calibrated_at, Some(r.clock.now()));
    run_dose(&ctl, &r, &id).unwrap();
    assert!(r.hw.on_now().is_empty());
}

fn run_dose(ctl: &Controller, r: &Rig, id: &str) -> Result<(), String> {
    RT.block_on(ctl.run_dose(&r.room, id, 20.0, false))
        .map(|_| ())
        .map_err(|e| format!("{e:#}"))
}

static RT: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
});

#[test]
fn an_edit_keeps_what_happened_and_other_controls_end_the_calibration() {
    let (r, ctl) = live();
    let get = || {
        let pumps = r.store.list_dosing_pumps(&r.room).unwrap();
        pumps.into_iter().find(|p| p.id == "core").unwrap()
    };
    ctl.calibrate_dosing_pump(&r.room, "core", 90.0, 10.0)
        .unwrap();
    let at = r.clock.now();
    r.pump("core", |p| p.last_dose_at = Some(at));
    let mut p = get();
    (p.last_dose_at, p.name) = (None, "Other name".into());
    ctl.upsert_dosing_pump(&r.room, p).unwrap();
    let p = get();
    assert_eq!((p.last_dose_at, p.calibrated_ml_per_s), (Some(at), 9.0));
    let mut moved = p.clone();
    moved.start_entity = Some("button.demo_other_start".into());
    let moved = ctl.upsert_dosing_pump(&r.room, moved).unwrap();
    assert_eq!(
        (moved.calibrated_ml_per_s, moved.setup.calibrated_at),
        (0.0, None)
    );
    // An old pump with a flow and no date may be renamed.
    let pumps = r.store.list_dosing_pumps(&r.room).unwrap();
    let mut old = pumps.into_iter().find(|p| p.id == "bloom").unwrap();
    old.name = "Renamed".into();
    assert_eq!(
        ctl.upsert_dosing_pump(&r.room, old)
            .unwrap()
            .calibrated_ml_per_s,
        10.0
    );
}

#[test]
fn a_control_that_is_something_else_or_makes_no_sense_is_refused() {
    let (r, ctl) = live();
    let n = r.store.list_dosing_pumps(&r.room).unwrap().len();
    type Edit = fn(&mut DosingPump);
    for (what, edit) in [
        ("no name", (|p| p.name = "  ".into()) as Edit),
        ("the main pump", |p| p.power_entity = Some(PUMP.into())),
        ("a zone valve", |p| p.power_entity = Some(VALVE.into())),
        ("another pump's switch", |p| {
            p.power_entity = Some(power_of("core"))
        }),
        ("another pump's button", |p| {
            p.start_entity = Some(start_of("core"))
        }),
        ("a hold", |p| p.power_entity = Some(HOLD.into())),
        ("a light", |p| p.power_entity = Some("light.demo".into())),
        ("a switch as a button", |p| {
            p.start_entity = Some("switch.demo_x".into())
        }),
        ("no flow", |p| p.calibrated_ml_per_s = f64::NAN),
        ("a dose of nothing", |p| p.setup.max_ml = Some(-1.0)),
        ("a date to come", |p| {
            p.setup.calibrated_at = Some(t0() + chrono::Duration::days(3))
        }),
    ] {
        let mut p = new_pump();
        edit(&mut p);
        assert!(ctl.upsert_dosing_pump(&r.room, p).is_err(), "{what}");
    }
    assert!(ctl.upsert_dosing_pump("nowhere", new_pump()).is_err());
    assert_eq!(r.store.list_dosing_pumps(&r.room).unwrap().len(), n);
}

#[test]
fn a_pump_that_may_be_running_is_not_changed_or_removed() {
    let (r, ctl) = live();
    let pump = r.store.list_dosing_pumps(&r.room).unwrap().remove(0);
    let power = pump.power_entity.clone().unwrap();
    // It hangs: its power stays on past the end of the prime.
    r.hw.fault(&power, Fault::WontClose);
    let _ = RT.block_on(ctl.set_pump_prime(&r.room, Some(&pump.id), true));
    assert!(r.hw.is_on(&power));
    assert!(ctl.remove_dosing_pump(&r.room, &pump.id).is_err());
    assert!(ctl.upsert_dosing_pump(&r.room, pump.clone()).is_err());
    r.hw.mend();
    RT.block_on(ctl.set_pump_prime(&r.room, Some(&pump.id), false))
        .unwrap();
    assert!(ctl.remove_dosing_pump(&r.room, &pump.id).unwrap());
    assert!(!ctl.remove_dosing_pump(&r.room, &pump.id).unwrap());
    let left = r.store.list_dosing_pumps(&r.room).unwrap();
    assert!(left.iter().all(|p| p.id != pump.id) && !left.is_empty());
}
