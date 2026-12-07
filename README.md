# Crop Steering (`crop-steering-rs`)

**A fast, single-binary Rust crop steering & precision substrate irrigation engine for Home Assistant — with an embedded shadcn/ui dashboard, instant Digital Twin backtester, Plant Stress & Hardware Anomaly Radar, Golden-Run Ghost Overlay, Mobile Floor Mode, and Full Autonomous AI Control.**

[![Live Interactive Demo](https://img.shields.io/badge/Live%20Demo-Launch%20Interactive%20App-10b981?style=for-the-badge)](https://jaketherabbit.github.io/crop-steering-rs/)
[![Rust Workspace](https://img.shields.io/badge/Rust-6%20Crates%20%7C%2042%20Tests-orange?style=for-the-badge&logo=rust)](#architecture)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue?style=for-the-badge)](LICENSE)

> **[Launch the Live Full Interactive Demo → `https://jaketherabbit.github.io/crop-steering-rs/`](https://jaketherabbit.github.io/crop-steering-rs/)**
> Runs 100% interactively in your browser — explore the 5 Athena Strain Recipes down to every hour of every day, control Room Climate (AC PID, Dehumidifiers, CO₂, Venting, Canopy Dimmer), backtest strategies in the Digital Twin, run a 30s Emitter Catch Test in Floor Mode, pin a Golden Run, and run AI Control cycles.

**[What's Different](#how-it-differs)** · **[Full Feature List & Screenshots](#full-feature-list-with-screenshots)** · **[Video Walkthroughs](#video-walkthroughs)** · **[Quick Start](#quick-start)** · **[Architecture](#architecture)**

![Crop Steering Overview Dashboard (Dark Mode)](docs/media/01-overview-dark.png)

---

## How It Differs

### `crop-steering-rs` vs. Original `ha-irrigation-strategy`

`crop-steering-rs` keeps 100% of the P0–P3 substrate physics, safety invariants, and `CS-1xx`–`CS-9xx` error semantics of the original Python/TypeScript stack while eliminating its operational complexity and adding capabilities no DIY or commercial controller ships today:

| Capability | Original `ha-irrigation-strategy` | **`crop-steering-rs` (This Repo)** |
| --- | --- | --- |
| **Runtime & Deployment** | ~198k lines across Python HA custom component + separate Python backend + Node MCP server + React frontend | **Single compiled Rust binary** (`crop-steering`) with embedded shadcn/ui + SQLite + single Rust MCP binary (`crop-steering-mcp`) — **~90% smaller codebase**, `<20 MB` RAM |
| **Engine Purity & Speed** | Python decision loop + duplicated generated modules | Pure zero-I/O Rust crate (`crates/engine`) verified by **42 unit, parity & safety tests**; 24h backtests run in **`<5 ms`** |
| **Crash & Power-Loss Safety** | Python HA custom component + in-process state | **SQLite write-ahead active-shot log (`CS-308`/`CS-309`)** + zero-dependency Home Assistant YAML blueprint (**`CS-617` external dead-man watchdog**) |
| **Strategy Testing ("What-If")** | Edit live targets and wait 24–48h to see what happens | **Instant Digital Twin Backtester** — replay 24h room telemetry through `decide()` before touching a valve, diff L/day & EC, then promote with 1-click revert |
| **Plant & Hardware Diagnostics** | Basic probe stale/flat & flow alerts | **0–100 Zone Health Radar** — detects stomatal closure under high VPD, overnight weeping solenoids, hydrophobic channeling, probe drift & virtual runoff/salt mass-balance (`g/day`) |
| **Batch Repeatability** | Manual run comparison numbers | **Golden-Run Ghost Overlay** (dashed reference curve + live `% vs Golden` drift pill on Zone charts) + **portable Cultivar Recipe JSON** export/import |
| **Room-Floor Workflows** | Desktop-oriented settings pages | **Mobile "Walk-the-Room" Floor Mode** — QR bench deep-links, guided 15/30/60s Emitter Catch Tests (1-click flow update) & handheld runoff spot-checks |
| **Autonomous AI Control** | External scripts / separate advisory layer | **Built-in 8-judge AI Control** with granular per-room powers, Dry-Run shadow mode, dual-phrasing consensus, USD/call budget caps, automatic rescue rollback (`CS-404`), and Anthropic / OpenRouter / Ollama / offline deterministic providers |
| **Dashboard UI** | Custom component frontend | Crisp, zero-clutter **shadcn/ui** (Tailwind v4 + Recharts), Light/Dark mode, `Ctrl+K` quick jump, and a full static GitHub Pages interactive demo |

### `crop-steering-rs` vs. Commercial Controllers (AROYA / Growlink / TrolMaster)

- **Zero monthly SaaS fees or cloud lock-in** — runs locally on a Raspberry Pi, NUC, Home Assistant OS host, or Docker container with your own SQLite database.
- **Bring any Home Assistant hardware** — works with TEROS 12 / Aroya-compatible SDI-12 probes, ESPHome, Shelly/Sonoff/Zigbee/Z-Wave relays, totalizer flow meters, and peristaltic dosing pumps.
- **Hardware safety is strictly code-owned** — neither AI judges nor MCP clients can bypass kill switches, fault latches, readback verification, daily caps, or the external HA dead-man watchdog.

---

## Full Feature List (With Screenshots)

### 1. Multi-Room Live Overview, Safety Bar & Light/Dark Theme
- **At-a-glance facility strip** across all rooms (Flower, Veg, Propagation) with live VPD, air temp/RH, feed tank level/EC/pH, lights-on state, and per-zone floating cards (VWC, Pore EC, Phase `P0–P3`, daily L, shot count, and safety badge).
- **Persistent Top Safety Bar** with confirmed **Room Watering** toggle, **Stop All** emergency kill button (closes every zone valve → main line → pump), **`Ctrl+K` Quick Jump** command palette, and built-in **`+30m` Demo Simulator** step.
- **Full Light & Dark Theme** with neutral shadcn/ui zinc tokens and tabular numerals.

![Overview Dark Mode](docs/media/01-overview-dark.png)
![Overview Light Mode](docs/media/02-overview-light.png)

---

### 2. Instant "What-If" Digital Twin Backtester & Plant Stress / Mass-Balance Radar
- **Zero-risk Strategy Backtester (`crates/engine/src/twin.rs`)**: Replay the last 24 hours of real room telemetry through the exact pure Rust `decide()` engine in `<5 ms`. Compare **Actual vs. Simulated VWC, Pore EC, and shot bars**, inspect side-by-side Baseline vs. Proposed KPIs (`L/day`, `mL/plant`, `shots`, `overnight dryback`, `end EC`, and guardrail flags), try 1-click presets (*Generative Push*, *Vegetative Bulk*, *EC Flush Relief*), and **Promote to Live Targets** with 1-click audit revert.
- **Plant Stress, Hardware Anomaly & Salt Mass-Balance Radar (`crates/engine/src/radar.rs`)**: Continuous **0–100 Health Score** per zone detecting:
  - **Stomatal Closure / Root Stress**: High VPD under lights while VWC uptake stalls (`<0.35 pts/h`).
  - **Weeping / Leaking Solenoid**: Overnight VWC creeping up with zero commanded shots.
  - **Hydrophobic Channeling / Clogged Emitters**: Shots failing to lift VWC proportionally to shot size.
  - **Salt Stacking Velocity** & **Inline vs. Handheld EC Drift** (`≥0.70 mS` divergence).
  - **Virtual Runoff & Salt Mass-Balance Sensor**: Estimates daily runoff %, salt input (`g`), salt leached (`g`), and net salt balance (`stacking` / `balanced` / `leaching`).

![Digital Twin Backtester and Plant Stress Radar](docs/media/10-digital-twin.png)

---

### 3. Zone Detail · 24h Curve, Golden-Run Ghost Overlay, Health Radar & Fail-Closed Guard Chain
- **Interactive 24h VWC & Pore EC Curve** with shaded P2 maintenance band, Field Capacity & Rescue Floor reference lines, and an inline **Zone Health Radar & Mass-Balance** bar.
- **Golden-Run Ghost Overlay**: Toggle your room's pinned Golden harvest curve as a translucent purple dashed reference line right on top of today's live telemetry, complete with a live **`% vs Golden`** drift pill.
- **Why / Next Action** panel translating the Rust engine's `waiting_for()` conditions into plain English (exact thresholds, countdowns, and next routine shot size in L, %, and seconds).
- **11-Check Fail-Closed Safety Guard Chain** showing live pass/fail status before opening any solenoid (`room_active`, `hardware_fault_latch`, `dosing_hold`, `kill_switch`, `zone_enabled`, `manual_override`, `valve_mapped`, `external_holds`, `waste_valve`, `tank_level`, `feed_band`, `max_shot_cap`), plus fused probe diagnostics and confirmed **Test Shot** modal.

![Zone Detail 24h Curve, Golden Ghost Overlay and Health Radar](docs/media/03-zone-detail.png)

---

### 4. Mobile-First Bottom Navigation & "Walk-the-Room" Floor Mode
- **Native Mobile-First Navigation**: Fixed bottom navigation bar (`Overview`, `Floor`, `Twin`, `AI`, `More`) with safe-area padding, a slide-up **All Controls & Pages** bottom sheet, a compact 1-tap Room Switcher + Watering / Stop All header, and zero horizontal overflow on phone screens.
- Built for phones and tablets right next to the tables, with **Copy Bench QR Link** (`?page=floor&room=flower-1&zone=1`) so scanning a bench QR sticker lands straight on that zone.
- **Guided 15s / 30s / 60s Emitter Catch Test**: Trigger a readback-verified shot from the bench, enter the mL caught from 1 dripper, immediately see true **L/h**, **% variance vs. spec**, and `OK / CLOGGED / OVERSIZED` diagnosis, and apply the measured flow directly to zone sizing in 1 click (logged to Audit History).
- **Handheld Runoff Spot-Check Logger**: Record manual Bluelab/tray runoff pH, EC, and runoff % — automatically computes **Inline vs. Manual Probe Drift** and feeds discrepancies (`≥0.70 mS`) straight into the Plant Stress Radar.

| Mobile Bottom Nav & 2×2 KPIs | Slide-Up "More" Bottom Sheet |
| :---: | :---: |
| ![Mobile Bottom Navigation](docs/media/14-mobile-bottom-nav.png) | ![Mobile Slide-Up Bottom Sheet](docs/media/15-mobile-more-sheet.png) |

![Floor Mode Catch Test and Runoff Spot-Checks](docs/media/11-floor-mode.png)

---

### 5. Full Autonomous AI Control · 8 Judges, Granular Powers, Dry Run & Safety Envelopes
- **8 Granular Per-Room Authority Switches**: `advance_phase` (dawn/dusk), `ramp_control`, `set_probe_aside` (`CS-704` probe quarantine), `ec_mode`, `nudge_setpoints` (±0.5 bounded nudge), `plan_catch_up`, plus owner full-authority `set_targets_from_achievable` and `tune_shot_sizes`.
- **Dry-Run Shadow Mode** (default ON): Evaluates every judge and logs `would_act` proposals without mutating live setpoints until you explicitly switch to Autonomous mode.
- **Hard Safety Guardrails**: Dual-phrasing consensus & strict confidence gate (`CS-707`), hard bounds enforcement, daily call & USD budget caps (`CS-706`/`CS-708`), **automatic rollback + 24h AI pause on any rescue shot (`CS-404`)**, and every mutation recorded in the reversible Change Log.
- **Interactive "Ask AI" (`why`)** grounded in live room/zone facts + plug-and-play support for **Anthropic Claude**, **OpenAI-compatible routers (OpenRouter / Ollama / LiteLLM)**, or built-in zero-cost **Offline Deterministic Judges**.

![Full AI Control Decision Ledger and Powers](docs/media/09-ai-control.png)

---

### 6. Draft → Diff Review → Apply Watering Targets
- Edit P1/P2/P3 targets, dryback goals, EC targets, shot sizing, daily volume caps, and substrate profiles in a safe draft buffer.
- **Vmax Auto-Setpoint Learner** automatically detects achievable substrate plateau (`Vmax`) from P1 wet-up readings and surfaces bounded ±1.0 pt suggestions.
- **Diff Review Modal** validates every cross-parameter invariant (`validate_params`) and shows exact before → after diffs before writing, with 1-click revert in the Audit Log.

![Watering Targets Diff Review Modal](docs/media/04-targets-review.png)

---

### 7. Stage-Based Grow Plans, Cultivar Recipe Export/Import & Deterministic Timers
- Multi-stage crop steering schedules (e.g., *Transition / Stretch* → *Bulk* → *Ripen / Finish*) with 1-click **Apply Stage to All Zones**.
- **Cultivar "Steering DNA" Portability**: 1-click **Export Recipe JSON** and **Import Recipe** so you can back up, version-control, or share proven cultivar steering schedules between rooms and growers.
- **Deterministic Timer Programs** (`one_off`, `recycle`, `simple`) supporting `lights_on`, `lights_off`, and overnight custom windows with live 24h projected shot schedule and SQLite fire deduplication.

![Grow Plan Stage Cards and Recipe Export/Import](docs/media/05-grow-plan.png)

---

### 8. Feed Tank, Live HA Dosing & Two-Point Calibration
- Monitor feed reservoir volume, level %, EC, pH, and per-pump nutrient stock levels with confirmed manual dosing (`number.*` + `button.*`) and 600s overrun protection (`CS-801`).
- **Two-Point Feed pH & EC Probe Calibration** computing slope, offset, and probe efficiency (`[0.75, 1.25]` health validation).
- **Peristaltic Pump Flow Calibration** (`measured_ml / run_seconds` → `mL/s`) persisted straight to the pump profile.

![Two-Point Probe and Pump Calibration](docs/media/06-dosing-calibration.png)

---

### 9. 24-Hour Dryback Analytics, Shot Journal & Reversible Change Audit Log
- Computes overnight dryback %, daytime drying velocity (`pts/h`), min–max VWC, average pore EC, daily `mL/plant`, and Vmax plateau confidence per zone.
- Full searchable **Shot Journal** (commanded vs. metered L and `ok / low / high / unmetered` flow reconciliation) and **Reversible Change Log** with 1-click rollback for both human and AI changes.

![Dryback Analytics and Vmax Confidence](docs/media/07-history-analytics.png)

---

### 10. Multi-Run Comparison & Golden Batch Pinning
- Snapshot completed or in-progress harvests with cultivar, substrate, days, avg VWC, avg EC, avg dryback %, total water, and notes.
- Pin any winning batch with **Set as Golden** — stores its 72-point 24h reference curve and immediately powers the **Golden-Run Ghost Overlay** across all zones in that room.

![Compare Runs and Golden Batch Pinning](docs/media/12-compare-runs-golden.png)

---

### 11. Active Alerts, Custom Push / Webhook Rules & Full `CS-xxx` Error Code Catalog
- Live active alert stream (`CS-101` flat probe, `CS-102` stale probe, `CS-206` high EC, `CS-301` valve readback fault, `CS-306` max-shot cap, `CS-308` crash recovery, `CS-310` drain backup, `CS-317` pump-with-valves-shut, `CS-318` flow mismatch, `CS-501` zone outlier, etc.).
- **Custom Alert Rules** with per-metric thresholds (`vwc_low`, `ec_high`, `tank_low`, `ph_high`, `ph_low`), cooldown timers, Home Assistant mobile push notifications, and Slack/Discord webhook delivery.
- Built-in searchable **`CS-1xx`–`CS-9xx` Error Code Reference** explaining cause and recommended operator action.

![Alerts, Custom Rules and Error Codes](docs/media/13-alerts-codes.png)

---

### 12. Home Assistant Integration & External `CS-617` Dead-Man Watchdog Blueprint
- Connect directly to Home Assistant with live entity autocomplete search (`switch.*`, `sensor.*`, `light.*`, `input_text.*`), connection tester, and room creation wizard (new rooms always initialize with **Watering OFF**).
- **Zero-dependency External Dead-Man Watchdog (`CS-617`)**: Ships [ha-blueprint/crop_steering_watchdog.yaml](ha-blueprint/crop_steering_watchdog.yaml) with 1-click Copy right in Settings. If the host loses power or crashes mid-shot, Home Assistant independently closes zone valves → main line → pump after `duration + grace_seconds`.

![Home Assistant Settings and Watchdog Blueprint](docs/media/08-settings-watchdog.png)

---

### 13. Strain Recipe Library · Hourly-Per-Day Studio (5 Athena Grow Guide Recipes)
- Pre-loaded with **5 production Athena Grow Guide strain recipes** (*Permanent Marker*, *Cap Junky*, *Zoap*, *GMO Cookies*, *Gelato 41*) spanning **Athena Pro Line** and **Athena Blended Line** across Rockwool and Coco (56-, 63-, and 70-day cycles).
- **Hour-by-Hour (`00:00–23:00`) Configuration for Every Day (`Day 1..N`)**: Edit **Lights ON/OFF**, **PPFD**, **Temp (°C)**, **RH (%)**, **VPD (kPa)**, **CO₂ (ppm)**, **Feed EC/pH**, **P1/P2 VWC%**, **Dryback%**, **Pore EC**, and **P2 Shot%** on any exact hour of any day — with bulk delta shifts, live 24h charts, per-day custom overrides (e.g., Day 21 Defoliation Recovery), Clone, Export/Import JSON, and 1-click **Apply to Room**.

![Strain Recipe Library and Hourly Per-Day Studio](docs/media/16-strain-recipes.png)

---

### 14. Full Room Environmental Sensors & Home Assistant Climate Control (AC PID, Dehus, CO₂, Venting, Dimmer)
- **Complete Room Sensor Suite**: Air Temp, Leaf IR Temp, Root Zone Temp, Humidity (RH), Dew Point, Air VPD, **Leaf VPD**, CO₂ (`ppm`), Canopy PPFD (`µmol/m²/s`), **DLI (`mol/m²/d`)**, Air Velocity (`m/s`), and Light Cycle / Dimmer %.
- **Closed-Loop Home Assistant Environmental Control (`crates/engine/src/climate.rs` & `crates/controller/src/climate.rs`)**:
  - **AC / HVAC PID Controller** (`climate.*` with configurable `Kp/Ki/Kd`, setpoint trim, and anti-short-cycling)
  - **Staged Dehumidifiers (Stage 1 + Stage 2) & Mutually Exclusive Humidifier** (`humidifier.*` / `switch.*`)
  - **CO₂ Injection with Lights-On, Exhaust-OFF & Hard Ceiling (`1800 ppm`) Safety Interlocks**
  - **Negative-Pressure Room Venting** (Exhaust + Intake ratio + Canopy Circulation fans + Night RH purge)
  - **Canopy LED Dimmer & Thermal Protection** (auto-dims lights at `31.5°C` and shuts off at `34.5°C`)
  - **1-Click Home Assistant Auto-Discovery** (`POST /api/rooms/{room_id}/ha/discover-climate`) that scans your HA instance and maps all 20 environmental sensors & actuators automatically, plus **Hourly Strain Recipe Auto-Follow**.

![Climate and Environmental Control Dashboard](docs/media/17-climate-control.png)

---

### 15. Tap-Anywhere In-Situ Metric Inspectors · Multi-Timeline Graphs (`1h → 1m` + Custom) & Live Controls
- **Every Metric & Sensor Card Is Tappable**: Tap any card on **Climate** (all 10 environmental sensors), **Dosing** (Reservoir Level, Feed EC, Feed pH, every Stock Pump), **Overview** (KPIs & Room Hero pills), or **Zone Detail** (VWC, Pore EC, Water Today, Next Shot) to open a contextual slide-up bottom sheet (mobile) or analytical modal (desktop).
- **Interactive Multi-Timeline Graph Picker**: Switch any metric instantly between **`1h` · `2h` · `8h` · `24h` · `48h` · `72h` · `1w` · `2w` · `1m` · `Custom` (From/To date & time + quick spans)** with live **Min / Avg / Max / % In Band** summary stats, visual **Optimal Range Band Gauge**, agronomic tooltips, **Expand / Compact** wide graph mode, and **in-situ controls** (safety bands, CS-901 cutoff, PID targets, dimmers, fan sliders, and 1-tap calibration/dosing shortcuts).

| Mobile In-Situ Feed EC Inspector (`72h`) | Wide Climate Timeline Graph (`1w` · Expanded) |
| :---: | :---: |
| ![Mobile In-Situ Metric Inspector](docs/media/18-insitu-inspector.png) | ![Climate Timeline Graph](docs/media/19-climate-timeline-graph.png) |

---

### 16. Grow Scheduler · Perpetual Multi-Room Harvest Gantt
- **Full Facility Cycle Planning**: Visualizes every batch across **Rooting (14d) → Veg (14d) → Reset (3d) → Flower (56–70d) → Dry (14d) → Trim (7d)** with a live **Today** marker, `Day / Week / Month / 6 Mo` zoom levels, and room filters (`All`, `F1`, `F2`).
- **Tap-to-Edit & Cascade Shift**: Click any phase bar to adjust start date or duration and optionally cascade-shift downstream phases automatically, plus automatic **Flower & Dry/Trim overlap conflict detection**.
- **Upcoming 45-Day Facility Milestones**: Auto-computes upcoming flips, Day-21 defoliations, ripen/flush transitions, room resets, and harvests, with JSON Export/Import and direct links into the Athena Strain Recipe Library.

![Grow Scheduler Perpetual Harvest Gantt](docs/media/20-grow-scheduler.png)

---

### 17. Sensor Graphing Studio · Customizable Multi-Axis Stacked Graphs
- **Build Your Own Sensor Dashboards**: Add, edit, reorder, or remove stacked multi-sensor cards across all room & zone probes (**Climate**, **Light & Air**, **Feed & Tank**, and **Substrate VWC / Pore EC**).
- **Synchronized Crosshair & Dual Y-Axis Unit Grouping**: Hover any card to scrub a synchronized crosshair across every stacked graph; automatic Left/Right Y-axis pairing keeps units (`°C / kPa`, `% / mS`, `µmol / ppm`, `mS / pH`) cleanly scaled.
- **Global Timeline Bar + Stats + CSV**: Switch all cards simultaneously across `1h · 2h · 8h · 24h · 48h · 72h · 1w · 2w · 1m · Custom` with live `Now (Min–Max) Δ` pills per sensor and 1-click CSV export.

![Sensor Graphing Studio](docs/media/21-sensor-graphing.png)

---

### 18. Grow Analytics · Compare Runs with Synchronized Time-Lapse & Sensor Graphs Underneath
- **Dual Side-by-Side Canopy Time-Lapse Replay (`Run A` vs. `Run B`)**: Locks two runs from different dates onto a single shared integer **Grow Day (`1 → N`)** playhead with real local frame uploads, Home Assistant snapshot URL templates (`{run}`, `{day}`, `{date}`), or the built-in stage-accurate procedural canopy simulator, complete with live per-day telemetry HUD (`VWC`, `Dryback`, `Pore EC`, `Air Temp`, `VPD`, `PPFD`).
- **Premiere-Style Timeline Scrubber & Milestone Pins**: Play/Pause (`Space`), `1 / 4 / 10 d/s` speeds, `-1d / +1d` frame stepping (`←` / `→`), Stretch/Bulk/Ripen stage bar, clickable milestone pins (`D1 Flip`, `D14 Stretch`, `D21 Defol`, `D35 Mid Bulk`, `D49 Peak Resin`, `D60 Ripen`), and a full-screen side-by-side frame lightbox.
- **Bi-Directional Synchronized Sensor Graphs Underneath**: Four toggleable full-width comparison graphs (**VWC & Dryback**, **Pore & Feed EC**, **Air Temp & VPD**, **PPFD & CO₂**) overlaid solid (`Run A`) vs. dashed (`Run B`) with a live vertical playhead cursor — clicking any day on any sensor graph immediately seeks both canopy time-lapse viewports.

![Grow Analytics Compare Runs with Time-Lapse and Synchronized Sensor Graphs](docs/media/22-grow-analytics-replay.png)

---

## Video Walkthroughs

### 1. Live Overview, Simulator Step, Room Advisor, 24h VWC/EC Chart & Theme Switch
> [Download / watch full 720p MP4](docs/media/walkthrough-overview.mp4)

![Overview and Zone Detail Walkthrough](docs/media/walkthrough-overview.gif)

### 2. Targets Diff Review, Grow Plan, 2-Point Calibration, Dryback Analytics & CS-617 Watchdog
> [Download / watch full 720p MP4](docs/media/walkthrough-operations.mp4)

![Operations, Calibration, Analytics, and Settings Walkthrough](docs/media/walkthrough-operations.gif)

---

## Architecture

A clean 6-crate Rust workspace + embedded React 19 / Vite / Tailwind v4 / shadcn/ui frontend:

```text
crop-steering-rs/
├── crates/
│   ├── engine/      # Pure zero-I/O P0-P3 state machine, Digital Twin (twin.rs),
│   │                # Plant Stress Radar & Catch Test (radar.rs), EC PID, probe fusion,
│   │                # Vmax learner, calibration, timers, units, CS-1xx..CS-9xx catalog
│   ├── store/       # Bundled SQLite persistence (WAL mode): rooms, zones, telemetry,
│   │                # active_shots (CS-308), shots, runs (Golden), spot_checks, AI ledger
│   ├── ha/          # Home Assistant REST client (with switch readback) + DemoSimulator
│   ├── controller/  # Async scheduler, startup crash recovery, fail-closed guard chain,
│   │                # priority shot queue, live dosing/timers, 8-judge AI Control loop
│   ├── server/      # Axum HTTP + WebSocket API + rust-embed static shadcn/ui bundle
│   └── mcp/         # Read-only + preview Rust MCP server (stdio JSON-RPC)
├── web/             # React 19 + TypeScript + Tailwind v4 + shadcn/ui + static demo client
├── ha-blueprint/    # External Home Assistant CS-617 dead-man watchdog YAML blueprint
└── docs/media/      # Retina screenshots & walkthrough videos
```

---

## Quick Start

### Try Instantly Online (No Install)
Open **[https://jaketherabbit.github.io/crop-steering-rs/](https://jaketherabbit.github.io/crop-steering-rs/)** in any desktop or mobile browser.

### Run Locally (Built-In Physics Demo Simulator)

```bash
# 1. Build the embedded shadcn/ui frontend
cd web && npm install && npm run build && cd ..

# 2. Launch the single Rust server (http://127.0.0.1:8080)
cargo run --bin crop-steering
```

### Connect Live to Home Assistant

```bash
cargo run --bin crop-steering -- \
  --host 0.0.0.0 \
  --port 8080 \
  --ha-url http://homeassistant.local:8123 \
  --ha-token YOUR_LONG_LIVED_ACCESS_TOKEN
```

### Docker Compose

```bash
docker compose up --build
```

### Rust MCP Server (Read-Only + Preview)

```bash
cargo run --bin crop-steering-mcp -- --db data/crop-steering.db
```

### Home Assistant External Dead-Man Watchdog (`CS-617`)

1. Create an `input_text` helper in Home Assistant (e.g., `input_text.f1_active_shot`, max length `255`).
2. Import [ha-blueprint/crop_steering_watchdog.yaml](ha-blueprint/crop_steering_watchdog.yaml) into Home Assistant (or copy it from **Settings → External HA Watchdog Blueprint** in the UI).
3. Map the helper on your room's `watchdog_helper_entity`.

---

## Verification

```bash
# Run all 42 Rust unit, engine parity, digital twin, radar & controller safety tests
cargo test --workspace

# Typecheck & build the shadcn/ui frontend
cd web && npm run build
```

## Safety Notice

Software controls never replace physical fail-closed solenoid valves, physical overflow/float switches, pressure regulators, or an accessible physical electrical disconnect for irrigation pumps.

## License

[MIT](LICENSE)
