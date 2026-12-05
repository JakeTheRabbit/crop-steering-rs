# Crop Steering (Rust + shadcn/ui)

A production-hardened, standalone Rust rewrite of **Crop Steering** — precision substrate irrigation for Home Assistant grow rooms, packaged into a single fast binary with an embedded **shadcn/ui** dashboard and a zero-dependency Home Assistant dead-man watchdog blueprint.

**[Launch Live Interactive Demo](https://jaketherabbit.github.io/crop-steering-rs/)** · **[Walkthrough Videos](#video-walkthroughs)** · **[Screenshots](#screenshot-gallery)** · **[Quick Start](#quick-start)**

![Crop Steering Overview Dashboard (Dark Mode)](docs/media/01-overview-dark.png)

---

## Video Walkthroughs

### 1. Live Overview, Simulator Step, Room Advisor, 24h VWC/EC Chart & Theme Switch
> [Download / watch full 720p MP4](docs/media/walkthrough-overview.mp4)

![Overview and Zone Detail Walkthrough](docs/media/walkthrough-overview.gif)

### 2. Targets Diff Review, Grow Plan, 2-Point Calibration, Dryback Analytics & CS-617 Watchdog
> [Download / watch full 720p MP4](docs/media/walkthrough-operations.mp4)

![Operations, Calibration, Analytics, and Settings Walkthrough](docs/media/walkthrough-operations.gif)

---

## Screenshot Gallery

### Light Mode Overview
![Overview Light Mode](docs/media/02-overview-light.png)

### Zone Detail · 24h VWC & Pore EC Curve, Golden-Run Ghost Overlay & Health Radar
![Zone Detail 24h Curve, Golden Ghost Overlay and Health Radar](docs/media/03-zone-detail.png)

### Draft → Diff Review → Apply Watering Targets
![Watering Targets Diff Review Modal](docs/media/04-targets-review.png)

### Stage-Based Grow Plan (Athena Rockwool · 9-Week Flower)
![Grow Plan Stage Cards](docs/media/05-grow-plan.png)

### Two-Point Feed pH / EC & Dosing Pump Calibration
![Two-Point Probe and Pump Calibration](docs/media/06-dosing-calibration.png)

### 24-Hour Dryback Analytics & Vmax Plateau Detection
![Dryback Analytics and Vmax Confidence](docs/media/07-history-analytics.png)

### Home Assistant Connection & External CS-617 Dead-Man Watchdog Blueprint
![Home Assistant Settings and Watchdog Blueprint](docs/media/08-settings-watchdog.png)

### Full AI Control · 8 Judges, Granular Powers, Dry Run & Decision Ledger
![Full AI Control Decision Ledger and Powers](docs/media/09-ai-control.png)

### Instant "What-If" Digital Twin Backtester & Plant Stress / Mass-Balance Radar
![Digital Twin Backtester and Plant Stress Radar](docs/media/10-digital-twin.png)

### Mobile "Walk-the-Room" Floor Mode · 30s Emitter Catch Test & Runoff Spot-Checks
![Floor Mode Catch Test and Runoff Spot-Checks](docs/media/11-floor-mode.png)

---

## Why It Beats the Original

- **Single binary, ~90% smaller codebase** — Replaces two synchronized Python runtimes, duplicated generated modules, and a Node MCP server with one compiled Rust binary (`crop-steering`) + one Rust MCP binary (`crop-steering-mcp`) backed by bundled SQLite.
- **Full P0–P3 Engine Parity (`crates/engine`)** — Pure zero-I/O Rust port verified by 42 unit, parity, and safety tests: P0 dryback/timeout/min-wait/stall-exit/EC-flush, P1 ramp + settled plateau/stall detection, P2 moisture/timed/timed-guarded + EC PID/dilute/rescue/flush-goal, predictive P3 + overnight hold, watchdog over budget, paced guaranteed min-daily floor, canonical unit conversion (refusing `ppm`/`ppt`), multi-probe outlier-resistant fusion, Vmax auto-setpoint learner, 2-point pH/EC & pump calibration, and `CS-1xx`–`CS-9xx` catalog.
- **Instant "What-If" Digital Twin & Strategy Backtester (`crates/engine/src/twin.rs`)** — Replay the last 24h of real room telemetry through the exact pure Rust `decide()` engine in `<5 ms`, overlay Actual vs. Simulated VWC/EC/shots, compare daily water, mL/plant, overnight dryback, and safety guardrails (daily cap, rescue floor, EC flush) side-by-side, and promote validated targets to live zones with 1-click audit revert.
- **Plant Stress, Hardware Anomaly & Salt Mass-Balance Radar (`crates/engine/src/radar.rs`)** — 0–100 per-zone Health Score combining biological & plumbing detectors: stomatal closure / root-zone stress under high VPD, overnight weeping solenoids (VWC creeping up with zero shots), hydrophobic channeling / low shot uptake, pore EC stacking velocity, inline vs. handheld probe drift, and a virtual runoff % + salt mass-balance (`g/day` in/out/net) estimator.
- **Golden-Run Ghost Overlay & Cultivar "Steering DNA"** — Pin any winning harvest batch as a room's **Golden Run** to overlay its 24h VWC curve as a translucent ghost band on live Zone Detail charts with a live drift pill, and export/import portable Grow Plan Recipe JSON files between rooms or growers.
- **Mobile "Walk-the-Room" Floor Mode (`FloorModePage`)** — Thumb-friendly bench companion with QR/URL deep-links (`?page=floor&room=...&zone=...`), guided 15/30/60s **Emitter Catch Tests** (true L/h calculation, clogged/oversized detection, and 1-click zone flow sizing update), and **Handheld Runoff Spot-Checks** that automatically feed probe-drift checks into the Radar.
- **Production Safety Hardening (`crates/controller`)**:
  - **Startup crash recovery (`CS-308` / `CS-309`)** — Persists every active shot to SQLite *before* opening hardware; on restart, checks and forces OFF any interrupted valves/mainline/pump and latches the room fault.
  - **External HA Dead-Man Watchdog (`CS-617`)** — Ships [ha-blueprint/crop_steering_watchdog.yaml](ha-blueprint/crop_steering_watchdog.yaml) so Home Assistant independently closes valves → mainline → pump if the controller ever loses power or crashes mid-shot — with zero Python custom component maintenance.
  - **Ordered fail-closed guard chain** — Verifies room active, fault latch, dosing hold, kill switch, zone switch, manual override, valve mapping, external holds (`CS-210`), waste valve (`CS-316`), tank min (`CS-901`/`CS-902`), feed pH/EC bands (`CS-808`), and max shot cap (`CS-203`).
  - **Live monitors** — Flat-probe (`CS-101`) & stale-probe (`CS-102`) detection, automatic blind-probe sibling fallback, drain-backup detection (`CS-310`), pump-with-valves-shut (`CS-317`), flow meter reconciliation (`CS-318`), cross-zone outlier check (`CS-501`), and custom alert rules with cooldowns + HA push & Slack/Discord webhooks.
  - **Priority queue & live execution** — Orders Rescue > Steering > Timer > Manual shots respecting pump capacity (`capacity_ok`), executes real `TimerProgram`s with SQLite fire deduplication, and runs real HA dosing pumps (`number.*` + `button.*`) with 600s overrun protection (`CS-801`).
- **Full Autonomous AI Control (`crates/controller/src/ai.rs`)** — All 8 granular powers (`advance_phase`, `ramp_control`, `set_probe_aside`, `ec_mode`, `nudge_setpoints`, `plan_catch_up`, plus owner full-authority `set_targets_from_achievable` & `tune_shot_sizes`), Dry-Run shadow mode, dual-phrasing consensus & strict confidence gate (`CS-707`), hard safety envelopes, daily call & USD budget caps (`CS-706`/`CS-708`), automatic rollback & 24h pause on rescue shots (`CS-404`), interactive **Ask AI (`why`)**, and plug-and-play support for **Anthropic Claude**, **OpenAI-compatible routers (OpenRouter / Ollama / LiteLLM)**, or built-in offline deterministic judges. Hardware switches & safety limits remain strictly code-owned.
- **Clean shadcn/ui Dashboard (`web/`)** — Light/dark mode, `Ctrl+K` quick jump, floating zone cards, interactive 24h VWC/EC charts, Draft → Diff Review → Apply targets, Grow Plan & Timers, Tank/Dosing + 2-Point Probe & Pump Calibration, Dryback Analytics + Multi-Run Comparison + Reversible Change Log, Custom Alert Rules, and one-click HA Blueprint copy.

---

## Quick Start

```bash
# 1. Build the embedded shadcn/ui frontend
cd web && npm install && npm run build && cd ..

# 2. Run the Rust server in built-in Demo Simulator mode (http://127.0.0.1:8080)
cargo run --bin crop-steering

# Or connect live to Home Assistant
cargo run --bin crop-steering -- \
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

### Home Assistant External Dead-Man Watchdog (CS-617)

1. Create an `input_text` helper in Home Assistant (e.g., `input_text.f1_active_shot`, max length 255).
2. Import [ha-blueprint/crop_steering_watchdog.yaml](ha-blueprint/crop_steering_watchdog.yaml) into Home Assistant (or copy it from **Settings → External HA Watchdog Blueprint** in the UI).
3. Map the helper on your room's `watchdog_helper_entity`.

## Verification

```bash
cargo test --workspace
```

## Safety Notice

Software controls never replace physical fail-closed solenoid valves, physical overflow/float switches, or an accessible physical electrical disconnect for pumps.

## License

[MIT](LICENSE)
