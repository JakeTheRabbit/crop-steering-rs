use serde::{Deserialize, Serialize};

pub const LOW: f64 = 0.80;
pub const HIGH: f64 = 1.20;
const EPS: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowVerdict {
    Ok,
    Low,
    High,
    Unmetered,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowReconciliation {
    pub ratio: Option<f64>,
    pub verdict: FlowVerdict,
}

/// Convert metered volume to litres. Unknown unit returns `None` (never guessed).
pub fn to_litres(value: f64, unit: Option<&str>) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let factor = match unit?.trim() {
        "L" | "l" => 1.0,
        "m³" | "m3" => 1000.0,
        "gal" => 3.785411784,
        "mL" | "ml" => 0.001,
        _ => return None,
    };
    Some(value * factor)
}

/// Compare commanded litres against metered litres.
pub fn reconcile(commanded_l: f64, metered_l: Option<f64>) -> FlowReconciliation {
    let Some(metered) = metered_l.filter(|v| v.is_finite()) else {
        return FlowReconciliation {
            ratio: None,
            verdict: FlowVerdict::Unmetered,
        };
    };
    if !commanded_l.is_finite() || commanded_l <= 0.0 {
        return FlowReconciliation {
            ratio: None,
            verdict: FlowVerdict::Unmetered,
        };
    }
    let ratio = metered / commanded_l;
    let verdict = if ratio < LOW - EPS {
        FlowVerdict::Low
    } else if ratio > HIGH + EPS {
        FlowVerdict::High
    } else {
        FlowVerdict::Ok
    };
    FlowReconciliation {
        ratio: Some((ratio * 1000.0).round() / 1000.0),
        verdict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_verdicts() {
        assert_eq!(reconcile(10.0, Some(9.5)).verdict, FlowVerdict::Ok);
        assert_eq!(reconcile(10.0, Some(7.0)).verdict, FlowVerdict::Low);
        assert_eq!(reconcile(10.0, Some(13.0)).verdict, FlowVerdict::High);
        assert_eq!(reconcile(10.0, None).verdict, FlowVerdict::Unmetered);
    }
}
