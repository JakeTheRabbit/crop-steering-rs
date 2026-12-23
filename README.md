# Crop Steering (`crop-steering-rs`)

**A crop steering and irrigation controller for Home Assistant: one Rust program with its dashboard built in. It can run beside the Python controller and only watch, until you hand a room over.**

[![Live Interactive Demo](https://img.shields.io/badge/Live%20Demo-Launch%20Interactive%20App-10b981?style=for-the-badge)](https://jaketherabbit.github.io/crop-steering-rs/)
[![Rust Workspace](https://img.shields.io/badge/Rust-6%20Crates-orange?style=for-the-badge&logo=rust)](#architecture)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue?style=for-the-badge)](LICENSE)

> **[Launch the Live Full Interactive Demo → `https://jaketherabbit.github.io/crop-steering-rs/`](https://jaketherabbit.github.io/crop-steering-rs/)**
> Runs in your browser on made-up rooms and readings. Explore the 5 Athena Strain Recipes down to every hour of every day, control Room Climate (AC PID, Dehumidifiers, CO₂, Venting, Canopy Dimmer), backtest strategies in the Digital Twin, run a 30s Emitter Catch Test in Floor Mode, pin a Golden Run, and run AI Control cycles.

**[What's Different](#how-it-differs)** · **[Full Feature List & Screenshots](#full-feature-list-with-screenshots)** · **[Video Walkthroughs](#video-walkthroughs)** · **[Quick Start](#quick-start)** · **[Beside the Python Controller](#try-it-safely-beside-the-python-controller)** · **[Architecture](#architecture)**

![Crop Steering Overview Dashboard (Dark Mode)](docs/media/01-overview-dark.png)

---

## How It Differs

### `crop-steering-rs` vs. Original `ha-irrigation-strategy`

The P0–P3 logic, safety checks and `CS-xxx` codes follow the Python controller, release 3.22.1. It is the
reference: where the two differ, this one is wrong, unless it is the safer of the two. This controller is new and has
far fewer hours on real rooms than the Python one, so [run them side by side first](#try-it-safely-beside-the-python-controller).

| | `ha-irrigation-strategy` | **`crop-steering-rs`** |
| --- | --- | --- |
| **What you install** | A Home Assistant integration and a controller add-on | One program, `crop-steering`, with the dashboard and SQLite inside. A second one, `crop-steering-mcp`, is optional |
| **Settings live in** | Home Assistant entities | Its own database. Rooms can be imported from the Python system |
| **After a crash** | The integration closes a valve the controller left open (`CS-617`) | The next start closes it, from a shot log written before the valve opens (`CS-308`, `CS-309`). An optional [Home Assistant automation](#home-assistant-watchdog-cs-617) closes it while the program is down |
| **Trying a change** | Change a target and watch | **Forecast** replays the recorded day with the new targets first |
| **Handing over** | | Every room starts in **shadow**: decisions are logged, nothing is switched |

### `crop-steering-rs` vs. Commercial Controllers (AROYA / Growlink / TrolMaster)

- **Zero monthly SaaS fees or cloud lock-in** — runs locally on a Raspberry Pi, NUC, Home Assistant OS host, or Docker container with your own SQLite database.
- **Bring any Home Assistant hardware** — works with TEROS 12 / Aroya-compatible SDI-12 probes, ESPHome, Shelly/Sonoff/Zigbee/Z-Wave relays, totalizer flow meters, and peristaltic dosing pumps.
- **Safety is not up to the AI**: neither the AI judges nor MCP clients can get past kill switches, fault latches, valve read-back or daily caps.

---

## Full Feature List (With Screenshots)

The screenshots show the demo. Its rooms, readings and harvests are made up. A live install shows only what your
sensors reported, and a dash where nothing is known.

### 1. Multi-Room Live Overview, Safety Bar & Light/Dark Theme
- **At-a-glance facility strip** across all rooms (Flower, Veg, Propagation) with live VPD, air temp/RH, feed tank level/EC/pH, lights-on state, and per-zone floating cards (VWC, Pore EC, Phase `P0–P3`, daily L, shot count, and safety badge).
- **Persistent Top Safety Bar** with confirmed **Room Watering** toggle, **Stop All** emergency kill button (closes every zone valve → main line → pump), **`Ctrl+K` Quick Jump** command palette, and, in the demo, a **`+30m`** step.
- **Full Light & Dark Theme** with neutral shadcn/ui zinc tokens and tabular numerals.

![Overview Dark Mode](docs/media/01-overview-dark.png)
![Overview Light Mode](docs/media/02-overview-light.png)

---

### 2. Instant "What-If" Digital Twin Backtester & Plant Stress / Mass-Balance Radar
- **Strategy Backtester (`crates/engine/src/twin.rs`)**: Replay the last 24 hours of real room telemetry through the same `decide()` the controller runs. Compare **Actual vs. Simulated VWC, Pore EC, and shot bars**, inspect side-by-side Baseline vs. Proposed KPIs (`L/day`, `mL/plant`, `shots`, `overnight dryback`, `end EC`, and guardrail flags), try 1-click presets (*Generative Push*, *Vegetative Bulk*, *EC Flush Relief*), and **Promote to Live Targets** with 1-click audit revert.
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
- **Fail-Closed Safety Guard Chain** showing live pass/fail status before opening any solenoid (`room_active`, `hardware_fault_latch`, `dosing_hold`, `kill_switch`, `zone_enabled`, `manual_override`, `valve_mapped`, `external_holds`, `waste_valve`, `tank_level`, `feed_band`, `max_shot_cap`), plus fused probe diagnostics and confirmed **Test Shot** modal.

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
- Connect directly to Home Assistant with live entity autocomplete search (`switch.*`, `sensor.*`, `light.*`, `input_text.*`), connection tester, and room creation wizard (new rooms start in **shadow** with **watering off**).
- **Zero-dependency External Dead-Man Watchdog (`CS-617`)**: [ha-blueprint/crop_steering_watchdog.yaml](ha-blueprint/crop_steering_watchdog.yaml), with a copy button in Settings. If this program stops in the middle of a shot or a CO2 injection, Home Assistant closes the zone valve, main line, pump and CO2 valve itself once the time it was given plus a grace time has passed. It needs Home Assistant to be running, so it does not cover a power cut to both.

![Home Assistant Settings and Watchdog Blueprint](docs/media/08-settings-watchdog.png)

---

### 13. Strain Recipe Library · Hourly-Per-Day Studio (5 Athena Grow Guide Recipes)
- Pre-loaded with **5 production Athena Grow Guide strain recipes** (*Permanent Marker*, *Cap Junky*, *Zoap*, *GMO Cookies*, *Gelato 41*) spanning **Athena Pro Line** and **Athena Blended Line** across Rockwool and Coco (56-, 63-, and 70-day cycles).
- **Hour-by-Hour (`00:00–23:00`) Configuration for Every Day (`Day 1..N`)**: Edit **Lights ON/OFF**, **PPFD**, **Temp (°C)**, **RH (%)**, **VPD (kPa)**, **CO₂ (ppm)**, **Feed EC/pH**, **P1/P2 VWC%**, **Dryback%**, **Pore EC**, and **P2 Shot%** on any exact hour of any day — with bulk delta shifts, live 24h charts, per-day custom overrides (e.g., Day 21 Defoliation Recovery), Clone, Export/Import JSON, and 1-click **Apply to Room**.

![Strain Recipe Library and Hourly Per-Day Studio](docs/media/16-strain-recipes.png)

---

### 14. Full Room Environmental Sensors & Home Assistant Climate Control (AC PID, Dehus, CO₂, Venting, Dimmer)
- **Complete Room Sensor Suite**: Air Temp, Leaf Temp (estimated from the air when there is no leaf sensor), Root Zone Temp, Humidity (RH), Dew Point, Air VPD, **Leaf VPD**, CO₂ (`ppm`), Canopy PPFD (`µmol/m²/s`), **DLI (`mol/m²/d`)**, Air Velocity (`m/s`), and Light Cycle / Dimmer %.
- **Closed-Loop Home Assistant Environmental Control (`crates/engine/src/climate.rs` & `crates/controller/src/climate.rs`)**:
  - **AC / HVAC PID Controller** (`climate.*` with configurable `Kp/Ki/Kd`, setpoint trim, and anti-short-cycling)
  - **Staged Dehumidifiers (Stage 1 + Stage 2) & Mutually Exclusive Humidifier** (`humidifier.*` / `switch.*`)
  - **CO₂ Injection with Lights-On, Exhaust-OFF & Hard Ceiling (`1800 ppm`) Safety Interlocks**
  - **Negative-Pressure Room Venting** (Exhaust + Intake ratio + Canopy Circulation fans + Night RH purge)
  - **Canopy LED Dimmer & Thermal Protection** (auto-dims lights at `31.5°C` and shuts off at `34.5°C`)
  - **1-Click Home Assistant Auto-Discovery** (`POST /api/rooms/{room_id}/ha/discover-climate`) that suggests which of your entities are the room's climate sensors and equipment, plus **Hourly Strain Recipe Auto-Follow**.

![Climate and Environmental Control Dashboard](docs/media/17-climate-control.png)

---

### 15. Tap-Anywhere In-Situ Metric Inspectors · Multi-Timeline Graphs (`1h → 1m` + Custom) & Live Controls
- **Every Metric & Sensor Card Is Tappable**: Tap any card on **Climate** (all 10 environmental sensors), **Dosing** (Reservoir Level, Feed EC, Feed pH, every Stock Pump), **Overview** (KPIs & Room Hero pills), or **Zone Detail** (VWC, Pore EC, Water Today, Next Shot) to open a contextual slide-up bottom sheet (mobile) or analytical modal (desktop).
- **Interactive Multi-Timeline Graph Picker**: Drawn from recorded readings, so a new install starts empty. Switch any metric between **`1h` · `2h` · `8h` · `24h` · `48h` · `72h` · `1w` · `2w` · `1m` · `Custom` (From/To date & time + quick spans)** with live **Min / Avg / Max / % In Band** summary stats, visual **Optimal Range Band Gauge**, agronomic tooltips, **Expand / Compact** wide graph mode, and **in-situ controls** (safety bands, CS-901 cutoff, PID targets, dimmers, fan sliders, and 1-tap calibration/dosing shortcuts).

| Mobile In-Situ Feed EC Inspector (`72h`) | Wide Climate Timeline Graph (`1w` · Expanded) |
| :---: | :---: |
| ![Mobile In-Situ Metric Inspector](docs/media/18-insitu-inspector.png) | ![Climate Timeline Graph](docs/media/19-climate-timeline-graph.png) |

---

### 16. Grow Scheduler · Perpetual Multi-Room Harvest Gantt
The plan is kept in the browser you made it in. Use JSON Export to move it.

- **Full Facility Cycle Planning**: Visualizes every batch across **Rooting (14d) → Veg (14d) → Reset (3d) → Flower (56–70d) → Dry (14d) → Trim (7d)** with a live **Today** marker, `Day / Week / Month / 6 Mo` zoom levels, and room filters (`All`, `Flower A`, `Flower B`).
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

### 18. Grow Analytics · Compare Runs with Synchronized Time-Lapse & Sensor Graphs Underneath (demo only)
This page works on sample harvests and is shown only in the demo.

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
│   ├── ha/          # Home Assistant REST client, the shadow backend that only logs, and the demo
│   ├── controller/  # Async scheduler, startup crash recovery, fail-closed guard chain,
│   │                # priority shot queue, live dosing/timers, 8-judge AI Control loop
│   ├── server/      # Axum HTTP + WebSocket API + rust-embed static shadcn/ui bundle
│   └── mcp/         # Read-only + preview Rust MCP server (stdio JSON-RPC)
├── web/             # React 19 + TypeScript + Tailwind v4 + shadcn/ui + static demo client
├── ha-blueprint/    # Home Assistant automation that closes a valve left open (CS-617)
├── addon/           # Home Assistant add-on
└── docs/media/      # Retina screenshots & walkthrough videos
```

---

## Quick Start

### Try Instantly Online (No Install)
Open **[https://jaketherabbit.github.io/crop-steering-rs/](https://jaketherabbit.github.io/crop-steering-rs/)** in any desktop or mobile browser.

### Run the Demo on Your Machine

You need Rust and Node 24.

```bash
cd web && npm ci && npm run build && cd ..
cargo run --release --bin crop-steering -- --demo      # http://127.0.0.1:8080
```

The demo runs only when you ask for it, and keeps its own database (`data/demo.db`).

### Connect to Home Assistant

Make a long-lived access token in Home Assistant (your profile, **Security**) and save it in a file only you can read.

```bash
cargo run --release --bin crop-steering -- \
  --shadow \
  --ha-url http://homeassistant.local:8123 \
  --ha-token-file ~/ha-token.txt
```

- `--shadow` stops this program from switching anything, whatever a room is set to.
- If Home Assistant cannot be reached, the dashboard says so and nothing is watered.
- The dashboard answers only on this machine. To open it to your network, add `--host 0.0.0.0` and set
  `CROP_STEERING_TOKEN` to a random text of 16 characters or more. The dashboard then asks for it.
- To stop, press Ctrl+C once and wait: it closes any valve it has open first, the CO2 valve too.

### Docker Compose

Put `CROP_STEERING_TOKEN`, `HA_URL` and `HA_TOKEN` in a file called `.env`, then run `docker compose up --build`.
It starts in shadow. To let rooms go live, add `CROP_STEERING_SHADOW=false`.

### Home Assistant Add-on

Add this repository in the app store of **Settings → Apps** (older versions: **Add-ons**) and install **Crop Steering**. It needs no
tokens, starts in shadow, and can be installed next to the Python add-on. See [addon/DOCS.md](addon/DOCS.md).

### MCP Server

Reads the database and previews changes. It cannot switch hardware or change a setting.

```bash
cargo run --release --bin crop-steering-mcp -- --db data/crop-steering.db
```

### Home Assistant Watchdog (`CS-617`)

1. In Home Assistant, make a text helper (`input_text`) for each room, with a maximum length of 255.
2. Import [ha-blueprint/crop_steering_watchdog.yaml](ha-blueprint/crop_steering_watchdog.yaml), or copy it from the **Settings** page.
3. Make one automation from it per room, and enter the helper as the room's watchdog helper. Name every valve and pump
   of the room, and its CO2 valve. An automation made from an earlier copy has no field for the CO2 valve: import the
   blueprint again and fill it in.

---

## Try It Safely Beside the Python Controller

Two controllers on one pump can flood a room. In shadow this one makes every decision and logs it, but switches nothing,
so the Python controller keeps watering as before.

1. **Start with `--shadow`** (the add-on does already) and connect it to the same Home Assistant.
2. **Import the room.** On the **Settings** page use **Import a Room from the Python Controller**, or
   (with the same `--ha-url` and `--ha-token-file` as above):

   ```bash
   crop-steering import-python            # shows what it would create
   crop-steering import-python --write    # saves the room
   ```

   It only reads Home Assistant, and guesses nothing: a room with something missing is not saved. Walk the room with the
   list it prints: each zone's valve, moisture and EC sensors, and flow.
   A room that steers on its average there does so here too. Under **MISSING HERE** it names what the Python system has
   in use for this room and this one does not do: automatic setpoints, and a recipe's feed EC where there is no feed EC
   probe. Such a room is saved, and goes live only after you accept that.
3. **Switch the room's watering on here.** In shadow that waters nothing. It lets the controller log the shots it *would*
   have fired.
4. **Compare for at least a week**, with the room's **Compare** button or:

   ```bash
   crop-steering compare --room ROOM_ID --hours 24
   ```

   It sets each shot this controller would have fired beside the ones the Python controller gave. It says for how
   many hours it had data from both: only that time is judged. Look into every
   difference you cannot explain. In shadow this controller sees the moisture that the Python controller's shots made, so
   the two will not match shot for shot.
5. **Hand over one room.** Switch the Python controller off for that room, restart this one without `--shadow`, and press
   **Go live** on the room. It asks for the room's name, and refuses while the Python controller's switch still reads on.
   Stay in the room for the first shots.

   It also refuses until this controller has run the room through a lights-on. A controller that meets a room at noon does
   not know what it had that morning, and would give it a second ramp and a second day's water. If the Python system's
   sensors show today's numbers, the room goes on from them: the Python phase, and the higher of the two counts of water,
   shots and peak. If they cannot be read, it goes on from the shots it logged in shadow, and tells you so.

### Rooms on one pump

Two rooms may share a pump and a main line, and one of them may stay on the Python controller. Then:

- Map the Python controller's switch in **both** rooms. No room goes live, waters, doses or fills while that switch of any
  room on the same pump is on or cannot be read. So hand over all the rooms on one pump
  together: beside a neighbour that the Python controller still waters, a room here gets no water at all.
- A room that only the Python controller knows shows itself by its valve. If the pump, the main line or any mapped valve on
  it is on, and this controller did not switch it on, or it cannot be read, nothing here goes on. After 15 minutes the room
  has the alert `PLUMBING`. Map the neighbour's valves here as well, in a room that stays in shadow: only what is mapped is
  looked at.
- This controller never switches off what it did not switch on, with two exceptions that close the whole room, whoever
  opened it: a person's **STOP ALL**, and a wet leak sensor of a live room. So a leak here also cuts the shared pump for the
  room next door.
- When the Python controller's switch of a live room goes on, the room goes back to shadow at once, and this controller closes
  only what it had opened.

### Going back

Set the room to shadow, check that its valves are closed, then switch the Python controller on again.

### Rules that can refuse you

- **One entity does one thing.** A zone valve, a dosing pump or a CO2 valve already used elsewhere is refused. Only a pump
  and a main line, and what stands on them, may serve two rooms.
- **A live room's entities cannot be changed**, and no room's while something in it may still be on. Put it in shadow first.
  Over the API, an entity left out of a save stays as it is, and `null` takes it off.
- **A full-tank recipe goes into a nearly empty tank only.** A tank that still holds feed gets the share of the recipe that
  belongs to the water added. Without a tank level, or with a mapped EC probe that cannot be read, a batch refill is refused.
- **CO2** stops when the lights go off, when the reading is over its limit or cannot be read, and on every stop. That is
  checked while shots run too.
- `steer_on_room_average`, one of a room's options and off by default, lets every zone decide on the mean reading of
  the enabled zones. Each zone still has its own settings, its own valve and its own daily limit.

---

## Verification

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cd web && npm run build
```

No test needs Home Assistant or real equipment.

## Safety Notice

Software controls never replace physical fail-closed solenoid valves, physical overflow/float switches, pressure regulators, or an accessible physical electrical disconnect for irrigation pumps.

## License

[MIT](LICENSE)
