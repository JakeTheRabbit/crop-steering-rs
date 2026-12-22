//! Python's number rules, exactly. The live controller's thresholds, stored values and reason
//! texts come out of `round()`, `%g`, `max`/`min` and `sum()`; Rust's nearest equivalents differ
//! on ties, NaN and long sums, and a differing tenth on a threshold is a differing shot.

/// `round(v, digits)`: half-to-even on the exact binary value, not on `v * 10`.
pub fn round_to(v: f64, digits: usize) -> f64 {
    if !v.is_finite() {
        return v;
    }
    format!("{v:.digits$}").parse().unwrap_or(v)
}

pub fn round1(v: f64) -> f64 {
    round_to(v, 1)
}

pub fn round2(v: f64) -> f64 {
    round_to(v, 2)
}

fn special(v: f64) -> Option<&'static str> {
    if v.is_nan() {
        Some("nan")
    } else if v == f64::INFINITY {
        Some("inf")
    } else if v == f64::NEG_INFINITY {
        Some("-inf")
    } else {
        None
    }
}

/// `f"{v:.{digits}f}"`
pub fn fixed(v: f64, digits: usize) -> String {
    match special(v) {
        Some(s) => s.into(),
        None => format!("{v:.digits$}"),
    }
}

fn strip_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// `f"{v:g}"`
pub fn general(v: f64) -> String {
    if let Some(s) = special(v) {
        return s.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let sci = format!("{v:.5e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..6).contains(&exp) {
        let digits = (5 - exp) as usize;
        strip_zeros(&format!("{v:.digits$}")).into()
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", strip_zeros(mantissa), exp.abs())
    }
}

/// `max(a, b)`: `a` unless `b` is greater (so a NaN `b` never wins).
pub fn max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// `min(a, b)`: `a` unless `b` is smaller.
pub fn min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `sum(values)` as Python 3.12 and later add floats (Neumaier compensation).
pub fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut total, mut c) = (0.0_f64, 0.0_f64);
    for x in values {
        let t = total + x;
        c += if total.abs() >= x.abs() {
            (total - t) + x
        } else {
            (x - t) + total
        };
        total = t;
    }
    if c != 0.0 && c.is_finite() {
        total + c
    } else {
        total
    }
}

/// `statistics.median(values)`; `None` when empty. Values must be finite.
pub fn median(values: &[f64]) -> Option<f64> {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[mid]),
        _ => Some((v[mid - 1] + v[mid]) / 2.0),
    }
}

/// `repr()` of a plain string.
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_and_formats_like_python() {
        assert_eq!(round1(0.25), 0.2);
        assert_eq!(round1(0.35), 0.3); // 0.35 is just under a tie in binary
        assert_eq!(round1(2.675), 2.7);
        assert_eq!(round2(2.675), 2.67);
        assert_eq!(fixed(2.5, 0), "2");
        assert_eq!(fixed(f64::NAN, 1), "nan");
        assert_eq!(general(0.1), "0.1");
        assert_eq!(general(100000.0), "100000");
        assert_eq!(general(1234567.0), "1.23457e+06");
        assert_eq!(general(0.00001), "1e-05");
        assert_eq!(general(999999.5), "1e+06");
        assert_eq!(sum([0.1; 10]), 1.0);
        assert_eq!(repr("6:0"), "'6:0'");
    }
}
