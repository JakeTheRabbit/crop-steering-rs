//! Lays what a shadow room would have done beside what the Python controller did.
use crate::import::{descriptors, entity, text};
use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::Phase;
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_store::Store;
use crop_steering_store::models::DecisionRecord;
use std::fmt::Write;

/// Nothing heard from a controller for longer than this is a gap: nothing in it can be called missed
/// or extra. Both write at least once a minute.
const GAP: Duration = Duration::minutes(5);
/// The Python controller stamps a shot near its valve's open or close.
const STAMP_SLACK: Duration = Duration::minutes(2);
/// The two look at different moments, so a phase that differs for less than this says nothing.
const PHASE_SLACK: Duration = Duration::minutes(2);

type Time = DateTime<Utc>;
type Spans = Vec<(Time, Time)>;

#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub at: Time,
    pub seconds: i64,
    /// False: the valve opened and the Python controller recorded no shot for it.
    pub by_controller: bool,
}

/// One zone's history from Home Assistant.
#[derive(Debug)]
pub struct PythonZone {
    /// When the Python controller was running.
    pub alive: Spans,
    pub phases: Vec<(Time, String)>,
    /// Or why they are not known.
    pub shots: Result<Vec<Shot>, String>,
}

/// Pairs two lists that are in time order: one to one, in order, as many as fit, then the closest.
/// `apart` is None for two that cannot be the same.
fn pair(n: usize, m: usize, apart: impl Fn(usize, usize) -> Option<i64>) -> Vec<(usize, usize)> {
    let wide = m + 1;
    // Best of what is left from (i, j) on: pairs, then seconds apart (negative, so more is better).
    let mut best = vec![(0u32, 0i64); (n + 1) * wide];
    let with = |best: &[(u32, i64)], i: usize, j: usize| {
        let after = best[(i + 1) * wide + j + 1];
        apart(i, j).map(|s| (after.0 + 1, after.1 - s))
    };
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip = best[(i + 1) * wide + j].max(best[i * wide + j + 1]);
            best[i * wide + j] = with(&best, i, j).map_or(skip, |w| w.max(skip));
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        let here = best[i * wide + j];
        if with(&best, i, j) == Some(here) {
            out.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[(i + 1) * wide + j] == here {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Valve open spans, each checked against the times the controller recorded. It writes the time of its
/// last shot again on every pass and after a restart: that is one shot, and explains one span.
pub fn shots(valve: &[(Time, String)], recorded: &[(Time, String)], until: Time) -> Vec<Shot> {
    let mut stamps: Vec<Time> = recorded
        .iter()
        .filter_map(|(_, s)| Some(DateTime::parse_from_rfc3339(s).ok()?.with_timezone(&Utc)))
        .collect();
    stamps.sort_unstable();
    stamps.dedup_by(|b, a| *b - *a < Duration::seconds(1));
    let mut spans: Spans = Vec::new();
    let mut open: Option<Time> = None;
    for (at, state) in valve {
        match state.as_str() {
            "on" | "open" => open = open.or(Some(*at)),
            // Unavailable is neither: the span goes on until the valve reads closed.
            "off" | "closed" => spans.extend(open.take().map(|from| (from, *at))),
            _ => {}
        }
    }
    spans.extend(open.map(|from| (from, until)));
    let own = pair(spans.len(), stamps.len(), |i, j| {
        let ((from, to), t) = (spans[i], stamps[j]);
        let off = (from - t).max(t - to).max(Duration::zero());
        (off <= STAMP_SLACK).then(|| off.num_seconds())
    });
    spans
        .iter()
        .enumerate()
        .map(|(i, (from, to))| Shot {
            at: *from,
            seconds: (*to - *from).num_seconds(),
            by_controller: own.iter().any(|(s, _)| *s == i),
        })
        .collect()
}

/// The time something was heard from: from one sign of life to the next, unless they are too far
/// apart or the first says it stopped.
pub fn spans(signs: impl Iterator<Item = (Time, bool)>) -> Spans {
    let mut out: Spans = Vec::new();
    let mut last: Option<Time> = None;
    for (at, running) in signs {
        match (last, out.last_mut()) {
            (Some(before), Some(span)) if at - before <= GAP => span.1 = at,
            _ if running => out.push((at, at)),
            _ => {}
        }
        last = running.then_some(at);
    }
    out
}

fn both(a: &Spans, b: &Spans) -> Spans {
    let mut out: Spans = a
        .iter()
        .flat_map(|x| b.iter().map(move |y| (x.0.max(y.0), x.1.min(y.1))))
        .filter(|(from, to)| from < to)
        .collect();
    out.sort_unstable();
    out
}

fn within(spans: &Spans, at: Time) -> bool {
    spans.iter().any(|(from, to)| *from <= at && at <= *to)
}

fn at_time<T>(rows: &[(Time, T)], at: Time) -> Option<&T> {
    rows.iter().rfind(|(t, _)| *t <= at).map(|(_, v)| v)
}

fn waters(d: &DecisionRecord) -> bool {
    matches!(d.outcome.as_str(), "would_fire" | "fired")
}

#[derive(Debug, Default, PartialEq)]
pub struct Totals {
    pub matched: usize,
    pub missed: usize,
    pub extra: usize,
    pub phase_same: usize,
    pub phase_different: usize,
    /// Seconds in which both controllers were heard from: all that anything here is said about.
    pub seconds: i64,
    /// False: the Python shots are not known, so no shot was judged.
    pub shots_known: bool,
}

fn hours(seconds: i64) -> String {
    format!("{:.1} h", seconds as f64 / 3600.0)
}

/// `decisions`: one zone's, oldest first. Times are printed in the room's zone.
pub fn zone_report(
    title: &str,
    decisions: &[DecisionRecord],
    python: &PythonZone,
    tolerance: Duration,
    tz: chrono_tz::Tz,
) -> (String, Totals) {
    let mut out = format!("\n{title}\n");
    let clock = |t: Time| t.with_timezone(&tz).format("%d %b %H:%M:%S").to_string();
    let here = spans(decisions.iter().map(|d| (d.at, true)));
    let judged = both(&here, &python.alive);
    let length = |s: &Spans| s.iter().map(|(a, b)| (*b - *a).num_seconds()).sum::<i64>();
    let mut totals = Totals {
        seconds: length(&judged),
        shots_known: python.shots.is_ok(),
        ..Default::default()
    };
    let _ = writeln!(
        out,
        "  Data: {} from this controller, {} from Python, {} from both",
        hours(length(&here)),
        hours(length(&python.alive)),
        hours(totals.seconds)
    );
    if totals.seconds == 0 {
        out.push_str("  NOT COMPARED: there is no time in which both have data.\n");
        return (out, totals);
    }

    // ---- Shots ----
    let ours: Vec<&DecisionRecord> = decisions.iter().filter(|d| waters(d)).collect();
    let none = Vec::new();
    let all = python.shots.as_ref().unwrap_or(&none);
    let theirs: Vec<&Shot> = all.iter().filter(|s| s.by_controller).collect();
    let pairs = pair(ours.len(), theirs.len(), |i, j| {
        let apart = (theirs[j].at - ours[i].at).abs();
        (apart <= tolerance).then(|| apart.num_seconds())
    });
    let mut lines: Vec<(Time, String)> = Vec::new();
    let mut outside = 0;
    for (i, d) in ours.iter().enumerate() {
        if !totals.shots_known {
            break;
        }
        if let Some((_, j)) = pairs.iter().find(|(a, _)| *a == i) {
            totals.matched += 1;
            let s = theirs[*j];
            lines.push((
                d.at,
                format!(
                    "  same    {}   {} s, Python {} s, {:+} s apart   {}",
                    clock(d.at),
                    d.duration_s,
                    s.seconds,
                    (s.at - d.at).num_seconds(),
                    d.kind
                ),
            ));
        } else if within(&judged, d.at) {
            totals.extra += 1;
            lines.push((
                d.at,
                format!(
                    "  EXTRA   {}   {} s here, none from Python   {}",
                    clock(d.at),
                    d.duration_s,
                    d.reason
                ),
            ));
        } else {
            outside += 1;
        }
    }
    for (j, s) in theirs.iter().enumerate() {
        if pairs.iter().any(|(_, b)| *b == j) {
            continue;
        }
        if !within(&judged, s.at) {
            outside += 1;
            continue;
        }
        totals.missed += 1;
        let Some(then) = decisions.iter().rfind(|d| d.at <= s.at) else {
            continue;
        };
        let why = then.blocked_by.as_deref().unwrap_or(&then.reason);
        lines.push((
            s.at,
            format!(
                "  MISSED  {}   Python gave {} s; here {} ({why})",
                clock(s.at),
                s.seconds,
                then.phase
            ),
        ));
    }
    for s in all.iter().filter(|s| !s.by_controller) {
        lines.push((
            s.at,
            format!(
                "  other   {}   valve open {} s, and Python recorded no shot: by hand, or one it was stopped in",
                clock(s.at),
                s.seconds
            ),
        ));
    }
    lines.sort();

    // ---- Phases ----
    let mut spells: Vec<(Time, Time, Phase, String)> = Vec::new();
    let mut unknown = 0;
    for d in decisions.iter().filter(|d| within(&judged, d.at)) {
        match at_time(&python.phases, d.at).map(String::as_str) {
            Some(p @ ("P0" | "P1" | "P2" | "P3")) if p != d.phase.to_string() => {
                totals.phase_different += 1;
                match spells.last_mut() {
                    Some(s) if s.2 == d.phase && s.3 == p && d.at - s.1 <= GAP => s.1 = d.at,
                    _ => spells.push((d.at, d.at, d.phase, p.to_string())),
                }
            }
            Some("P0" | "P1" | "P2" | "P3") => totals.phase_same += 1,
            _ => unknown += 1,
        }
    }

    let _ = match &python.shots {
        Ok(_) => writeln!(
            out,
            "  Shots: {} the same, {} missed, {} extra",
            totals.matched, totals.missed, totals.extra
        ),
        Err(why) => writeln!(out, "  Shots: NOT COMPARED: {why}"),
    };
    let passes = totals.phase_same + totals.phase_different;
    if passes > 0 {
        let _ = writeln!(
            out,
            "  Phase: the same in {:.1}% of {passes} passes",
            totals.phase_same as f64 * 100.0 / passes as f64
        );
    }
    if unknown > 0 {
        let _ = writeln!(out, "  Phase: not known from Python in {unknown} passes");
    }
    if outside > 0 {
        let _ = writeln!(
            out,
            "  {outside} shots fall where only one controller has data: not judged"
        );
    }
    for (who, heard) in [("this controller", &here), ("Python", &python.alive)] {
        for w in heard.windows(2) {
            let _ = writeln!(
                out,
                "  gap     {} to {}: nothing from {who}",
                clock(w[0].1),
                clock(w[1].0)
            );
        }
    }
    let (long, short): (Vec<_>, Vec<_>) =
        spells.into_iter().partition(|s| s.1 - s.0 >= PHASE_SLACK);
    for (from, to, here, there) in long {
        let _ = writeln!(
            out,
            "  phase   {} to {}: {here} here, {there} in Python",
            clock(from),
            clock(to)
        );
    }
    if !short.is_empty() {
        let _ = writeln!(
            out,
            "  phase   {} differences shorter than {} min",
            short.len(),
            PHASE_SLACK.num_minutes()
        );
    }
    for (_, line) in lines {
        let _ = writeln!(out, "{line}");
    }
    (out, totals)
}

pub async fn run(
    store: &Store,
    ha: &HomeAssistantClient,
    room_id: &str,
    hours_asked: i64,
    tolerance_min: i64,
) -> anyhow::Result<String> {
    let room = store.get_room(room_id)?.with_context(|| {
        format!(
            "no room {room_id:?} here: {}",
            store.room_ids().unwrap_or_default().join(", ")
        )
    })?;
    let tz = room.tz().map_err(anyhow::Error::msg)?;
    let until = Utc::now();
    let since = until - Duration::hours(hours_asked);
    let states = ha.all_states_raw().await?;
    let rooms = descriptors(&states);
    let (_, _, desc) = rooms
        .iter()
        .find(|(slug, _, _)| slug == room_id)
        .with_context(|| format!("the Python system has no room {room_id:?}"))?;
    let prefix = text(desc, "prefix").unwrap_or_default();
    let mut out = format!(
        "{}: this controller beside the Python controller, last {hours_asked} h (times: {})\n",
        room.name,
        tz.name()
    );
    // Written on every pass, and "stopped" when it is stopped.
    let beats = ha
        .writes(
            &format!("sensor.crop_steering_{prefix}ai_heartbeat"),
            since,
            until,
        )
        .await?;
    let running = |s: &str| matches!(s, "healthy" | "error");
    let alive = spans(beats.iter().map(|(t, s)| (*t, running(s))));
    if beats.is_empty() {
        out.push_str(
            "\nHome Assistant has no history of the Python controller's heartbeat, so it is not known when it ran.\n",
        );
    }
    let mut sum = Totals::default();
    let (mut zones, mut compared, mut unjudged) = (0, 0i64, 0i64);
    for zone in store.list_zones(room_id)? {
        zones += 1;
        let decisions = store.list_decisions(room_id, Some(zone.id), since, usize::MAX >> 1)?;
        let id = |key: &str| format!("sensor.crop_steering_{prefix}zone_{}_{key}", zone.id);
        let valve = desc
            .get("valves")
            .and_then(|v| entity(v, &zone.id.to_string()));
        let shots = match valve {
            None => Err("the Python system maps no valve to this zone".into()),
            Some(valve) => {
                let moves = ha.history(&valve, since, until).await?;
                let recorded = ha.history(&id("last_irrigation_app"), since, until).await?;
                if moves.is_empty() {
                    Err(format!("Home Assistant has no history of {valve}"))
                } else if recorded.is_empty() {
                    Err(format!(
                        "Home Assistant has no history of {}, so the Python controller's shots cannot be told from others",
                        id("last_irrigation_app")
                    ))
                } else {
                    Ok(shots(&moves, &recorded, until))
                }
            }
        };
        let python = PythonZone {
            alive: alive.clone(),
            phases: ha.history(&id("phase"), since, until).await?,
            shots,
        };
        let (text, t) = zone_report(
            &zone.name,
            &decisions,
            &python,
            Duration::minutes(tolerance_min),
            tz,
        );
        out.push_str(&text);
        if t.seconds > 0 {
            compared += 1;
            unjudged += i64::from(!t.shots_known);
        }
        sum.seconds += t.seconds;
        sum.matched += t.matched;
        sum.missed += t.missed;
        sum.extra += t.extra;
        sum.phase_same += t.phase_same;
        sum.phase_different += t.phase_different;
    }
    if compared == 0 {
        out.push_str("\nTotal: NOTHING COMPARED. No zone has a time in which both have data.\n");
        return Ok(out);
    }
    let _ = writeln!(
        out,
        "\nTotal: {compared} of {zones} zones compared, over {} each on average of the {hours_asked} h asked for",
        hours(sum.seconds / compared)
    );
    if unjudged < compared {
        let _ = writeln!(
            out,
            "Total: {} shots the same, {} missed, {} extra",
            sum.matched, sum.missed, sum.extra
        );
    }
    if unjudged > 0 {
        let _ = writeln!(out, "Total: shots not compared in {unjudged} zones");
    }
    let passes = sum.phase_same + sum.phase_different;
    if passes > 0 {
        let _ = writeln!(
            out,
            "Total: phase the same in {} of {passes} passes",
            sum.phase_same
        );
    }
    Ok(out)
}
