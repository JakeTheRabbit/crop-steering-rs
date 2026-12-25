#[path = "support/fake_ha.rs"]
mod fake_ha;

use chrono::{Duration as Span, Utc};
use crop_steering_ha::client::{HomeAssistantClient, Timing};
use crop_steering_ha::{EntityState, HardwareBackend, ShadowAction, ShadowBackend};
use fake_ha::{FakeHa, TOKEN};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PUMP: &str = "switch.demo_pump";

fn quick() -> Timing {
    let ms = Duration::from_millis;
    Timing {
        request: ms(400),
        bulk: ms(400),
        retry: ms(5),
        first_read: ms(5),
        poll: ms(10),
        confirm: ms(120),
        confirm_retry: ms(200),
        snapshot: Duration::from_secs(20),
        refused: ms(300),
    }
}

async fn rig() -> (FakeHa, HomeAssistantClient) {
    let ha = FakeHa::start().await;
    ha.set(PUMP, "off");
    let client = HomeAssistantClient::with_timing(&ha.url, TOKEN, quick()).unwrap();
    (ha, client)
}

#[tokio::test]
async fn a_missing_entity_an_error_and_off_are_three_different_answers() {
    let (ha, c) = rig().await;
    assert_eq!(
        c.read_entity(PUMP).await.unwrap().unwrap().is_on(),
        Some(false)
    );
    assert!(c.read_entity("switch.not_there").await.unwrap().is_none());
    ha.set(PUMP, "unavailable");
    assert_eq!(c.read_entity(PUMP).await.unwrap().unwrap().is_on(), None);
    ha.with(|i| i.fail.extend([500, 500, 500]));
    assert!(c.read_entity(PUMP).await.is_err());
    ha.with(|i| i.fail.push_back(400));
    assert!(c.read_entity(PUMP).await.is_err());
}

#[tokio::test]
async fn a_read_is_tried_again_and_a_hanging_home_assistant_gives_up_in_time() {
    let (ha, c) = rig().await;
    ha.with(|i| i.fail.extend([502, 503]));
    assert!(c.read_entity(PUMP).await.unwrap().is_some());
    ha.with(|i| i.hang = true);
    let began = Instant::now();
    assert!(c.read_entity(PUMP).await.is_err());
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn an_id_that_would_change_the_request_is_refused() {
    let (ha, c) = rig().await;
    for bad in [
        "../config",
        "switch.a/../b",
        "switch.a?x=1",
        "switch",
        "",
        "switch.A",
    ] {
        assert!(c.read_entity(bad).await.is_err(), "{bad}");
        assert!(c.set_switch(bad, false).await.is_err(), "{bad}");
    }
    assert!(ha.log().is_empty());
}

#[tokio::test]
async fn an_on_is_confirmed_by_a_change_after_the_command_and_sent_once() {
    let (ha, c) = rig().await;
    ha.with(|i| i.lag = Some(Duration::from_millis(80)));
    assert!(c.set_switch_with_readback(PUMP, true).await.unwrap());
    ha.with(|i| i.stuck.insert("switch.demo_valve".into()));
    ha.set("switch.demo_valve", "off");
    assert!(
        !c.set_switch_with_readback("switch.demo_valve", true)
            .await
            .unwrap()
    );
    assert_eq!(ha.count("POST switch.turn_on switch.demo_valve"), 1);
}

#[tokio::test]
async fn an_on_home_assistant_answered_with_an_error_is_not_sent_twice() {
    let (ha, c) = rig().await;
    // The first answer is the read before the command, so fail only the command.
    let before = ha.log().len();
    ha.with(|i| i.fail.extend([500, 500, 500]));
    assert!(c.set_switch(PUMP, true).await.is_err());
    assert_eq!(ha.with(|i| i.fail.len()), 2, "one request was sent");
    assert_eq!(ha.log().len(), before);
}

#[tokio::test]
async fn an_on_without_a_change_since_the_command_is_no_proof() {
    let (ha, c) = rig().await;
    ha.with(|i| i.stuck.insert(PUMP.into()));
    // It reads on, and says it has been so since before it was asked.
    let old = async |state: &str| {
        tokio::time::sleep(Duration::from_millis(30)).await;
        ha.with(|i| i.states.get_mut(PUMP).unwrap()["state"] = state.into());
    };
    let (seen, ()) = tokio::join!(c.set_switch_with_readback(PUMP, true), old("on"));
    assert!(!seen.unwrap());
    old("off").await;
    let change = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        ha.set(PUMP, "on");
    };
    let (seen, ()) = tokio::join!(c.set_switch_with_readback(PUMP, true), change);
    assert!(seen.unwrap());
}

#[tokio::test]
async fn a_button_whose_answer_is_an_error_or_never_comes_is_pressed_once() {
    let (ha, c) = rig().await;
    for id in ["button.demo", "script.demo"] {
        ha.with(|i| i.fail.extend([500, 502, 503]));
        assert!(c.press_button(id).await.is_err());
        assert_eq!(ha.with(|i| i.fail.len()), 2, "{id}: one request was sent");
        ha.with(|i| i.fail.clear());
    }
    let from = Instant::now();
    ha.with(|i| i.hang = true);
    assert!(c.press_button("button.demo").await.is_err());
    let took = from.elapsed();
    assert!(
        took < quick().request * 2,
        "it was not tried again: {took:?}"
    );
}

#[tokio::test]
async fn an_off_that_does_not_take_is_sent_again() {
    let (ha, c) = rig().await;
    ha.set(PUMP, "on");
    ha.with(|i| i.ignores.insert(PUMP.into(), 1));
    assert!(c.set_switch_with_readback(PUMP, false).await.unwrap());
    assert_eq!(ha.count("POST switch.turn_off switch.demo_pump"), 2);
    assert_eq!(ha.state_of(PUMP), "off");

    ha.set(PUMP, "on");
    ha.with(|i| i.fail.extend([500, 502, 503]));
    c.set_switch(PUMP, false).await.unwrap();
    assert_eq!(ha.state_of(PUMP), "off");

    ha.set(PUMP, "on");
    ha.with(|i| i.stuck.insert(PUMP.into()));
    assert!(!c.set_switch_with_readback(PUMP, false).await.unwrap());
}

#[tokio::test]
async fn an_unavailable_switch_never_reads_back() {
    let (ha, c) = rig().await;
    ha.set(PUMP, "unavailable");
    ha.with(|i| i.stuck.insert(PUMP.into()));
    assert!(!c.set_switch_with_readback(PUMP, false).await.unwrap());
    assert!(!c.set_switch_with_readback(PUMP, true).await.unwrap());
    assert!(
        c.set_switch_with_readback("switch.not_there", true)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn each_domain_gets_its_own_service() {
    let (ha, c) = rig().await;
    ha.set("valve.demo", "closed");
    ha.set("input_boolean.demo", "off");
    ha.set("climate.demo", "off");
    assert!(
        c.set_switch_with_readback("valve.demo", true)
            .await
            .unwrap()
    );
    assert!(
        c.set_switch_with_readback("input_boolean.demo", true)
            .await
            .unwrap()
    );
    c.set_climate("climate.demo", "cool", Some(24.0))
        .await
        .unwrap();
    assert_eq!(
        c.read_entity("climate.demo")
            .await
            .unwrap()
            .unwrap()
            .is_on(),
        Some(true)
    );
    c.set_fan_percentage("fan.demo", 40).await.unwrap();
    c.set_light_brightness_pct("light.demo", true, 60)
        .await
        .unwrap();
    c.set_number("input_number.demo", 2.5).await.unwrap();
    c.press_button("button.demo").await.unwrap();
    c.notify(Some("notify.demo_phone"), "T", "m").await.unwrap();
    c.notify(Some("script.demo_push"), "T", "m").await.unwrap();
    assert_eq!(
        ha.commands(),
        [
            "POST valve.open_valve valve.demo",
            "POST input_boolean.turn_on input_boolean.demo",
            "POST climate.set_hvac_mode climate.demo",
            "POST climate.set_temperature climate.demo",
            "POST fan.set_percentage fan.demo",
            "POST light.turn_on light.demo",
            "POST input_number.set_value input_number.demo",
            "POST button.press button.demo",
            "POST notify.demo_phone -",
            "POST persistent_notification.create -",
            "POST script.demo_push -",
            "POST persistent_notification.create -",
        ]
    );
    for target in ["switch.turn_on", "script.turn_off", "script.a/b"] {
        assert!(c.notify(Some(target), "T", "m").await.is_err(), "{target}");
    }
    let called = ha.commands();
    assert!(
        called[12..]
            .iter()
            .all(|x| x.starts_with("POST persistent_notification.create")),
        "{called:?}"
    );
    assert!(c.set_switch("sensor.demo", true).await.is_err());
    assert!(c.set_number("number.demo", f64::NAN).await.is_err());
    assert!(
        c.set_input_text("input_text.demo", &"x".repeat(256))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn one_pass_is_one_request_until_something_is_switched_on() {
    let (ha, c) = rig().await;
    ha.set("sensor.demo_vwc", "55");
    ha.set("switch.demo_hold", "off");
    c.begin_pass().await.unwrap();
    ha.set("sensor.demo_vwc", "70");
    for _ in 0..20 {
        assert_eq!(
            c.read_entity("sensor.demo_vwc")
                .await
                .unwrap()
                .unwrap()
                .as_f64(),
            Some(55.0)
        );
        assert!(c.read_entity("sensor.not_there").await.unwrap().is_none());
    }
    assert_eq!(ha.log(), ["GET /api/states"]);
    c.set_switch("switch.demo_hold", false).await.unwrap();
    c.read_entity("switch.demo_hold").await.unwrap();
    assert_eq!(
        ha.count("GET /api/states/switch.demo_hold"),
        1,
        "a commanded switch is read live"
    );
    c.set_switch(PUMP, true).await.unwrap();
    assert_eq!(
        c.read_entity("sensor.demo_vwc")
            .await
            .unwrap()
            .unwrap()
            .as_f64(),
        Some(70.0)
    );

    ha.with(|i| i.fail.extend([500, 500, 500]));
    assert!(
        c.begin_pass().await.is_err(),
        "no snapshot is not an empty Home Assistant"
    );
}

#[tokio::test]
async fn history_keeps_unavailable_samples_and_the_state_at_the_start() {
    let (ha, c) = rig().await;
    let now = Utc::now();
    let at = |min| now - Span::minutes(min);
    ha.with(|i| {
        i.history.insert(
            "sensor.demo_w".into(),
            vec![
                (at(90), "0".into()),
                (at(30), "unavailable".into()),
                (at(20), "0".into()),
                (at(10), "480".into()),
            ],
        )
    });
    let got = c.history("sensor.demo_w", at(60), now).await.unwrap();
    let states: Vec<_> = got.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(states, ["0", "unavailable", "0", "480"]);
    assert!((got[0].0 - at(60)).num_seconds().abs() < 1);
    assert!(
        c.history("sensor.nothing", at(60), now)
            .await
            .unwrap()
            .is_empty()
    );
    ha.with(|i| i.fail.extend([500, 500, 500]));
    assert!(c.history("sensor.demo_w", at(60), now).await.is_err());
}

#[tokio::test]
async fn the_token_is_never_shown_and_never_follows_a_redirect() {
    let (ha, c) = rig().await;
    let other = FakeHa::start().await;
    ha.with(|i| i.redirect_to = Some(format!("{}/api/states", other.url)));
    let e = c.all_states().await.unwrap_err();
    assert!(other.log().is_empty(), "the redirect was followed");
    ha.with(|i| {
        i.redirect_to = None;
        i.refuse_token = true;
    });
    let refused = c.read_entity(PUMP).await.unwrap_err();
    for text in [
        format!("{e:#}"),
        format!("{refused:#}"),
        format!("{c:?}"),
        format!("{e:?}"),
    ] {
        assert!(!text.contains(TOKEN), "{text}");
    }
    assert!(HomeAssistantClient::new("http://user:pw@demo:8123", "t").is_err());
    assert!(HomeAssistantClient::new("ftp://demo", "t").is_err());
}

#[tokio::test]
async fn a_refused_token_is_not_hammered_but_an_off_still_goes_out() {
    let (ha, c) = rig().await;
    ha.with(|i| i.refuse_token = true);
    assert!(c.read_entity(PUMP).await.is_err());
    let asked = ha.log().len();
    for _ in 0..5 {
        assert!(c.read_entity(PUMP).await.is_err());
        assert!(c.set_switch(PUMP, true).await.is_err());
    }
    assert_eq!(ha.log().len(), asked);
    ha.with(|i| i.refuse_token = false);
    ha.set(PUMP, "on");
    c.set_switch(PUMP, false).await.unwrap();
    assert_eq!(ha.state_of(PUMP), "off");
    assert!(
        c.read_entity(PUMP).await.is_ok(),
        "an accepted answer opens it again"
    );
}

#[test]
fn a_probe_that_repeats_itself_is_fresh() {
    let now = Utc::now();
    let ago = |min| Some((now - Span::minutes(min)).to_rfc3339());
    let mut s = EntityState {
        last_changed: ago(300),
        last_updated: ago(200),
        last_reported: ago(1),
        ..Default::default()
    };
    assert_eq!(s.age_seconds(now), Some(300 * 60));
    assert_eq!(s.reported_age_seconds(now), Some(60));
    s.last_reported = None;
    assert_eq!(s.reported_age_seconds(now), Some(200 * 60));
    s.last_updated = None;
    assert_eq!(s.reported_age_seconds(now), Some(300 * 60));
    s.last_changed = None;
    assert_eq!(s.reported_age_seconds(now), None);
    s.last_reported = Some("not a time".into());
    assert_eq!(s.reported_age_seconds(now), None);
    let old: EntityState = serde_json::from_value(json!({
        "entity_id": "sensor.a", "state": "1", "unit_of_measurement": null,
        "friendly_name": null, "last_changed": null
    }))
    .unwrap();
    assert_eq!(old.last_reported, None);
}

#[tokio::test]
async fn shadow_reads_home_assistant_and_sends_it_nothing() {
    let (ha, c) = rig().await;
    let now = Utc::now();
    ha.with(|i| {
        i.history
            .insert(PUMP.into(), vec![(now - Span::hours(2), "off".into())])
    });
    let s = ShadowBackend::new(Arc::new(c));
    let log = s.recorded();
    assert!(s.is_shadow() && !s.is_demo());
    s.begin_pass().await.unwrap();
    assert_eq!(
        s.read_entity(PUMP).await.unwrap().unwrap().is_on(),
        Some(false)
    );
    assert_eq!(
        s.history(PUMP, now - Span::hours(1), now)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(!s.search_entities("pump", None, 5).await.unwrap().is_empty());
    assert!(s.health_check().await.unwrap());
    assert!(s.set_switch_with_readback(PUMP, true).await.unwrap());
    s.set_switch(PUMP, false).await.unwrap();
    s.set_number("number.a", 1.0).await.unwrap();
    s.press_button("button.a").await.unwrap();
    s.set_input_text("input_text.a", "x").await.unwrap();
    s.set_climate("climate.a", "cool", None).await.unwrap();
    s.set_humidifier("humidifier.a", true, None).await.unwrap();
    s.set_fan_percentage("fan.a", 5).await.unwrap();
    s.set_light_brightness_pct("light.a", true, 5)
        .await
        .unwrap();
    s.notify(None, "t", "m").await.unwrap();
    s.end_pass();
    assert_eq!(ha.commands(), Vec::<String>::new());
    let log = log.lock().unwrap().clone();
    assert_eq!(log.len(), 10);
    assert_eq!(
        log[1],
        ShadowAction::SetSwitch {
            entity_id: PUMP.into(),
            turn_on: false
        }
    );
}
