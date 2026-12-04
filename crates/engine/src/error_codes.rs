use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorCodeInfo {
    pub code: &'static str,
    pub category: &'static str,
    pub title: &'static str,
    pub severity: AlertSeverity,
    pub summary: &'static str,
    pub action: &'static str,
}

/// Core catalog of CS-1xx through CS-9xx structured alert & safety codes.
pub fn error_code_catalog() -> &'static [ErrorCodeInfo] {
    &[
        // CS-1xx Probes
        ErrorCodeInfo {
            code: "CS-101",
            category: "Probes",
            title: "Flat moisture reading",
            severity: AlertSeverity::Warning,
            summary: "Moisture (VWC) reading has not changed for >20 min; probe may be out of substrate or stuck.",
            action: "Inspect probe placement in cube/slab and check sensor integration history.",
        },
        ErrorCodeInfo {
            code: "CS-102",
            category: "Probes",
            title: "Probe with no reading",
            severity: AlertSeverity::Warning,
            summary: "Probe entity is unavailable or unknown; zone falls back to healthy sibling or blind timer.",
            action: "Check sensor power, network connection, and Home Assistant entity status.",
        },
        ErrorCodeInfo {
            code: "CS-103",
            category: "Probes",
            title: "Moisture reading out of range",
            severity: AlertSeverity::Warning,
            summary: "Moisture value is outside plausible [0, 100]% bounds and was excluded from fusion.",
            action: "Verify sensor calibration, wiring, and unit of measurement.",
        },
        ErrorCodeInfo {
            code: "CS-104",
            category: "Probes",
            title: "EC reading not available",
            severity: AlertSeverity::Warning,
            summary: "Pore EC probe unavailable; base VWC steering continues without salt protection.",
            action: "Check EC probe connection and sensor entity.",
        },
        // CS-2xx Shots held
        ErrorCodeInfo {
            code: "CS-201",
            category: "Shots held",
            title: "Setup change on hold",
            severity: AlertSeverity::Critical,
            summary: "Room setup changed and requires operator confirmation before resuming shots.",
            action: "Review room hardware mapping and confirm setup in Settings.",
        },
        ErrorCodeInfo {
            code: "CS-202",
            category: "Shots held",
            title: "Pump or main-line mismatch",
            severity: AlertSeverity::Critical,
            summary: "Plumbing topology configuration is inconsistent with mapped pump/mainline switches.",
            action: "Verify pump and main-line switch mappings in Hardware Setup.",
        },
        ErrorCodeInfo {
            code: "CS-203",
            category: "Shots held",
            title: "Invalid maximum shot length",
            severity: AlertSeverity::Critical,
            summary: "Room maximum shot duration is invalid or below 5s; controller refuses to fire (fail-closed).",
            action: "Set a valid max shot duration (>= 5s) in room safety settings.",
        },
        ErrorCodeInfo {
            code: "CS-204",
            category: "Shots held",
            title: "Invalid shot size inputs",
            severity: AlertSeverity::Critical,
            summary: "Substrate volume or dripper flow rate is missing or non-positive.",
            action: "Check plant count, substrate volume, drippers/plant, and flow rate.",
        },
        ErrorCodeInfo {
            code: "CS-205",
            category: "Shots held",
            title: "Daily water limit reached",
            severity: AlertSeverity::Info,
            summary: "Zone reached its daily water budget; routine top-ups hold while rescues remain exempt.",
            action: "Inspect daily usage and adjust daily budget if plant demand has increased.",
        },
        ErrorCodeInfo {
            code: "CS-206",
            category: "Shots held",
            title: "EC too high, zone held",
            severity: AlertSeverity::Warning,
            summary: "Pore EC exceeded maximum limit and feed water cannot dilute (or table is backed up).",
            action: "Lower feed tank EC or verify table drainage before flushing.",
        },
        ErrorCodeInfo {
            code: "CS-207",
            category: "Shots held",
            title: "Dry zone, all shots blocked",
            severity: AlertSeverity::Critical,
            summary: "Zone VWC dropped below rescue floor while shots are blocked by a safety gate.",
            action: "Inspect active holds (kill switch, feed pH/EC, tank level, fault latch) immediately.",
        },
        ErrorCodeInfo {
            code: "CS-209",
            category: "Shots held",
            title: "No shots for some hours",
            severity: AlertSeverity::Warning,
            summary: "Zone has received no irrigation during lights-on beyond expected interval.",
            action: "Check zone switches, holds, and probe readings.",
        },
        ErrorCodeInfo {
            code: "CS-210",
            category: "Shots held",
            title: "Hold entity missing",
            severity: AlertSeverity::Warning,
            summary: "Configured external hold entity does not exist in Home Assistant (fail-closed).",
            action: "Fix or remove the missing hold entity ID in Settings.",
        },
        // CS-3xx Pumps & valves
        ErrorCodeInfo {
            code: "CS-301",
            category: "Pumps & valves",
            title: "Hardware fault latch",
            severity: AlertSeverity::Critical,
            summary: "A pump or valve failed readback confirmation; room is latched off until cleared.",
            action: "Physically verify pump and valves are off, fix switch issue, then clear latch.",
        },
        ErrorCodeInfo {
            code: "CS-302",
            category: "Pumps & valves",
            title: "Pump command error",
            severity: AlertSeverity::Warning,
            summary: "Pump switch failed to confirm requested state.",
            action: "Inspect relay/smart plug connectivity and power.",
        },
        ErrorCodeInfo {
            code: "CS-303",
            category: "Pumps & valves",
            title: "Main-line valve command error",
            severity: AlertSeverity::Warning,
            summary: "Main-line valve switch failed readback verification.",
            action: "Inspect main-line solenoid and controller relay.",
        },
        ErrorCodeInfo {
            code: "CS-304",
            category: "Pumps & valves",
            title: "Zone valve command error",
            severity: AlertSeverity::Warning,
            summary: "Zone solenoid valve failed to confirm ON/OFF state.",
            action: "Inspect zone valve wiring and Home Assistant switch.",
        },
        ErrorCodeInfo {
            code: "CS-305",
            category: "Pumps & valves",
            title: "Early shot stop",
            severity: AlertSeverity::Info,
            summary: "Shot terminated early due to kill switch, zone disable, or active hold.",
            action: "No action required if intentional.",
        },
        ErrorCodeInfo {
            code: "CS-306",
            category: "Pumps & valves",
            title: "Shot cut to maximum length",
            severity: AlertSeverity::Warning,
            summary: "Computed shot duration exceeded room max_shot_duration and was capped.",
            action: "Review shot size % or increase max_shot_duration if appropriate.",
        },
        ErrorCodeInfo {
            code: "CS-310",
            category: "Pumps & valves",
            title: "Table drain blocked",
            severity: AlertSeverity::Critical,
            summary: "Moisture rose without irrigation — table drainage appears backed up.",
            action: "Check drain lines, sump pump, and trays immediately.",
        },
        ErrorCodeInfo {
            code: "CS-316",
            category: "Pumps & valves",
            title: "Waste valve not closed",
            severity: AlertSeverity::Warning,
            summary: "Tank waste/drain valve is open; irrigation shots are held.",
            action: "Close waste valve before watering.",
        },
        ErrorCodeInfo {
            code: "CS-318",
            category: "Pumps & valves",
            title: "Less water than expected",
            severity: AlertSeverity::Warning,
            summary: "Flow meter recorded <80% of commanded volume.",
            action: "Check pump prime, clogged filter, or closed manual valve.",
        },
        // CS-4xx Settings
        ErrorCodeInfo {
            code: "CS-401",
            category: "Settings",
            title: "Setting outside controller range",
            severity: AlertSeverity::Warning,
            summary: "One or more zone targets exceeded safe bounds and were clamped fail-closed.",
            action: "Review Targets page and correct out-of-range values.",
        },
        // CS-5xx Zone comparisons
        ErrorCodeInfo {
            code: "CS-501",
            category: "Zone comparisons",
            title: "Low water compared to room",
            severity: AlertSeverity::Info,
            summary: "Zone daily volume is <40% of the room median.",
            action: "Check emitter lines, zone valve, and probe calibration.",
        },
        ErrorCodeInfo {
            code: "CS-503",
            category: "Zone comparisons",
            title: "Probe unit not accepted",
            severity: AlertSeverity::Warning,
            summary: "Probe reported an unconvertible unit (e.g. ppm/ppt) and was excluded.",
            action: "Switch sensor to native EC (mS/cm or µS/cm) or VWC (%).",
        },
        // CS-8xx Dosing
        ErrorCodeInfo {
            code: "CS-801",
            category: "Dosing",
            title: "Dosing pump overrun",
            severity: AlertSeverity::Critical,
            summary: "Dosing pump exceeded maximum safe runtime and was stopped.",
            action: "Verify batch tank EC/pH and inspect dosing pump relay.",
        },
        ErrorCodeInfo {
            code: "CS-808",
            category: "Dosing",
            title: "Batch mix outside band",
            severity: AlertSeverity::Warning,
            summary: "Feed tank pH or EC is outside configured safety band.",
            action: "Adjust nutrient/pH mix before enabling irrigation.",
        },
        // CS-9xx Reservoir & feed
        ErrorCodeInfo {
            code: "CS-901",
            category: "Reservoir & feed",
            title: "Tank at minimum level",
            severity: AlertSeverity::Critical,
            summary: "Feed reservoir reached minimum level; irrigation held to protect pump.",
            action: "Refill feed reservoir.",
        },
        ErrorCodeInfo {
            code: "CS-902",
            category: "Reservoir & feed",
            title: "Tank level not readable",
            severity: AlertSeverity::Critical,
            summary: "Mapped tank level sensor is unavailable (fail-closed).",
            action: "Check tank ultrasonic/float sensor.",
        },
    ]
}

pub fn lookup_error_code(code: &str) -> Option<&'static ErrorCodeInfo> {
    error_code_catalog()
        .iter()
        .find(|info| info.code.eq_ignore_ascii_case(code))
}
