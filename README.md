# Crop Steering (Rust + shadcn/ui)

A clean, self-contained Rust rewrite of **Crop Steering** — precision substrate irrigation for Home Assistant grow rooms, powered by a single fast Rust binary with an embedded **shadcn/ui** dashboard.

## Highlights

- **Single binary, zero clutter** — `crop-steering` runs the P0–P3 decision engine, SQLite database, Home Assistant REST client (or built-in physics demo simulator), safety guard chain, WebSocket live updates, and serves the embedded shadcn/ui dashboard on one port (`:8080`).
- **Pure Rust Decision Engine (`crates/engine`)** — Zero-I/O port of the P0–P3 state machine, EC steering & anti-lockout flushing, EC settle window, P1 rise/stall detection, predictive P3 dryback, watchdog, guaranteed min-daily floor, shot duration caps, flow reconciliation, timer projection, probe fusion, canonical unit conversion (refusing ppm/ppt), and CS-1xx..CS-9xx error codes.
- **Safety-First Controller (`crates/controller`)** — Fail-closed ordered guard chain (kill switch, hardware fault latch CS-301, dosing hold, zone switches, external holds, waste valve, tank minimum, feed pH/EC bands, max shot cap) and staged readback-verified actuation (`pump → main line → zone valve`, reverse close).
- **Pure Rust MCP Server (`crates/mcp`)** — Stdio JSON-RPC 2.0 server (`crop-steering-mcp`) exposing read-only inspection and target-change previews. Never activates watering or switches hardware.
- **Modern shadcn/ui Dashboard (`web/`)** — Clean, responsive light/dark UI with interactive 24h VWC + Pore EC charts, floating zone cards, Quick Edit drawer, Draft → Diff Review → Apply target editor, Grow Plan & Timers, Dosing & Feed Tank, Shot Journal + Reversible Change Log, and searchable CS-xxx Error Code Reference.

## Quick Start

### 1. Run immediately in built-in Demo Simulator mode

```bash
# Build frontend (already embedded when building the Rust binary)
cd web && npm install && npm run build && cd ..

# Run the single Rust server binary
cargo run --bin crop-steering
```

Open **http://127.0.0.1:8080** — two pre-seeded rooms (`Flower Room 1` on Rockwool, `Veg Room 1` on Coco) are live out of the box. Click **+30m** in the top bar to watch simulated transpiration and automatic shots run in real time.

### 2. Connect to Home Assistant

```bash
cargo run --bin crop-steering -- \
  --ha-url http://homeassistant.local:8123 \
  --ha-token YOUR_LONG_LIVED_ACCESS_TOKEN
```

Or configure via environment variables (`HA_URL`, `HA_TOKEN`, `CROP_STEERING_PORT`, `CROP_STEERING_DB`) or Docker Compose:

```bash
docker compose up --build
```

### 3. Run the Rust MCP Server

```bash
cargo run --bin crop-steering-mcp -- --db data/crop-steering.db
```

## Workspace Layout

```text
crates/
├── engine/      # Pure zero-I/O P0–P3 crop steering math, guards, fusion, timers, units, CS-xxx catalog
├── store/       # Bundled SQLite persistence (rooms, zones, shots, telemetry, plans, alerts, audit log)
├── ha/          # Home Assistant REST client (with switch readback) + built-in Demo Simulator
├── controller/  # Ordered safety guard chain, staged actuator runner, background control loop
├── server/      # All-in-one Axum HTTP + WebSocket API + rust-embed shadcn/ui dashboard (`crop-steering`)
└── mcp/         # Pure Rust stdio JSON-RPC 2.0 MCP server (`crop-steering-mcp`)
web/             # React 19 + TypeScript + Tailwind v4 + shadcn/ui + Recharts frontend
```

## Safety Notice

Do **not** use software controls as an emergency stop. Always install fail-closed solenoid valves, physical overflow/float protection, and an accessible physical electrical disconnect for pumps.

## License

[MIT](LICENSE)
