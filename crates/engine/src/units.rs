use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    Vwc,
    Ec,
    Ph,
    Temperature,
    Power,
    Volume,
    Flow,
    Distance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitStatus {
    Recognised,
    Refused,
    Unrecognised,
    Implausible,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnitConversion {
    pub value: Option<f64>,
    pub canonical_unit: &'static str,
    pub status: UnitStatus,
    pub reason: Option<String>,
}

/// Convert a device reading into its canonical unit with exact conversions and refusal for ppm/ppt.
pub fn to_canonical(quantity: Quantity, value: f64, unit: Option<&str>) -> UnitConversion {
    let canonical_unit = match quantity {
        Quantity::Vwc => "%",
        Quantity::Ec => "mS/cm",
        Quantity::Ph => "pH",
        Quantity::Temperature => "°C",
        Quantity::Power => "W",
        Quantity::Volume => "mL",
        Quantity::Flow => "mL/s",
        Quantity::Distance => "mm",
    };

    let compact: String = unit
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let lower = compact.to_lowercase();

    // Exact conversions (case-sensitive check first for mW vs MW)
    let exact: Option<(f64, f64, f64)> = match quantity {
        Quantity::Vwc => match lower.as_str() {
            "%" => Some((0.0, 1.0, 1.0)),
            "m³/m³" | "m3/m3" => Some((0.0, 100.0, 1.0)),
            _ => None,
        },
        Quantity::Ec => {
            if lower == "ppm" {
                return UnitConversion {
                    value: None,
                    canonical_unit,
                    status: UnitStatus::Refused,
                    reason: Some(
                        "ppm depends on the meter's 500 or 700 scale; use the probe's EC reading instead"
                            .into(),
                    ),
                };
            }
            if lower == "ppt" {
                return UnitConversion {
                    value: None,
                    canonical_unit,
                    status: UnitStatus::Refused,
                    reason: Some(
                        "ppt depends on the meter's conversion scale; use the probe's EC reading instead"
                            .into(),
                    ),
                };
            }
            match lower.as_str() {
                "ms/cm" | "ds/m" => Some((0.0, 1.0, 1.0)),
                "µs/cm" | "μs/cm" | "us/cm" => Some((0.0, 1.0, 1000.0)),
                _ => None,
            }
        }
        Quantity::Ph => match lower.as_str() {
            "ph" | "" => Some((0.0, 1.0, 1.0)),
            _ => None,
        },
        Quantity::Temperature => match lower.as_str() {
            "°c" | "c" => Some((0.0, 1.0, 1.0)),
            "°f" | "f" => Some((-32.0, 5.0, 9.0)),
            "k" => Some((-273.15, 1.0, 1.0)),
            _ => None,
        },
        Quantity::Power => {
            if compact == "mW" {
                Some((0.0, 1.0, 1000.0))
            } else {
                match lower.as_str() {
                    "w" => Some((0.0, 1.0, 1.0)),
                    "kw" => Some((0.0, 1000.0, 1.0)),
                    _ => None,
                }
            }
        }
        Quantity::Volume => match lower.as_str() {
            "ml" => Some((0.0, 1.0, 1.0)),
            "l" => Some((0.0, 1000.0, 1.0)),
            _ => None,
        },
        Quantity::Flow => match lower.as_str() {
            "ml/s" => Some((0.0, 1.0, 1.0)),
            "ml/min" => Some((0.0, 1.0, 60.0)),
            "l/h" => Some((0.0, 1000.0, 3600.0)),
            _ => None,
        },
        Quantity::Distance => match lower.as_str() {
            "mm" => Some((0.0, 1.0, 1.0)),
            "cm" => Some((0.0, 10.0, 1.0)),
            "m" => Some((0.0, 1000.0, 1.0)),
            "in" => Some((0.0, 254.0, 10.0)),
            "ft" => Some((0.0, 3048.0, 10.0)),
            _ => None,
        },
    };

    if !value.is_finite() {
        return UnitConversion {
            value: None,
            canonical_unit,
            status: UnitStatus::Implausible,
            reason: Some("reading is not finite".into()),
        };
    }

    if let Some((offset, mul, div)) = exact {
        return UnitConversion {
            value: Some((value + offset) * mul / div),
            canonical_unit,
            status: UnitStatus::Recognised,
            reason: None,
        };
    }

    let (low, high) = match quantity {
        Quantity::Vwc => (0.0, 100.0),
        Quantity::Ec => (0.0, 20.0),
        Quantity::Ph => (0.0, 14.0),
        Quantity::Temperature => (-10.0, 60.0),
        Quantity::Power => (0.0, 10000.0),
        Quantity::Volume => (0.0, 100000.0),
        Quantity::Flow => (0.0, 1000.0),
        Quantity::Distance => (0.0, 10000.0),
    };

    if value >= low && value <= high {
        UnitConversion {
            value: Some(value),
            canonical_unit,
            status: UnitStatus::Unrecognised,
            reason: None,
        }
    } else {
        UnitConversion {
            value: None,
            canonical_unit,
            status: UnitStatus::Implausible,
            reason: Some(format!("value {value} outside plausible [{low}, {high}]")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_vwc_and_refuses_ppm() {
        let v = to_canonical(Quantity::Vwc, 0.55, Some("m³/m³"));
        assert_eq!(v.status, UnitStatus::Recognised);
        assert!((v.value.unwrap() - 55.0).abs() < 1e-6);

        let ec = to_canonical(Quantity::Ec, 2800.0, Some("µS/cm"));
        assert_eq!(ec.status, UnitStatus::Recognised);
        assert!((ec.value.unwrap() - 2.8).abs() < 1e-6);

        let ppm = to_canonical(Quantity::Ec, 1400.0, Some("ppm"));
        assert_eq!(ppm.status, UnitStatus::Refused);
        assert!(ppm.value.is_none());

        // A probe that reads nothing yet in a unit nobody can convert is still that unit's fault.
        let nan = to_canonical(Quantity::Ec, f64::NAN, Some("ppm"));
        assert_eq!(nan.status, UnitStatus::Refused);
        let blank = to_canonical(Quantity::Ec, f64::NAN, Some("mS/cm"));
        assert_eq!((blank.value, blank.status), (None, UnitStatus::Implausible));
    }
}
