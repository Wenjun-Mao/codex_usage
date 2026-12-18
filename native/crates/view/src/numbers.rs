//! Round the shortest decimal representation, as the desktop report does.
//! Neither decimal rounding nor abbreviation is used for aggregation.
pub fn number(value: impl ToString) -> String {
    let text = value.to_string();
    let mut s = String::new();
    let (sign, digits) = text
        .strip_prefix('-')
        .map_or(("", text.as_str()), |d| ("-", d));
    s.push_str(sign);
    for (i, c) in digits.char_indices() {
        if i != 0 && (digits.len() - i) % 3 == 0 {
            s.push(',');
        }
        s.push(c);
    }
    s
}

fn fixed(n: f64, shift: usize, places: usize, trim: usize, group: bool) -> String {
    if !n.is_finite() {
        return "Unavailable".into();
    }
    let text = n.abs().to_string();
    let mut digits = vec![b'0'; 1 + shift];
    digits.extend(text.bytes().filter(|&b| b != b'.'));
    let whole = 1 + text.find('.').unwrap_or(text.len());
    let cut = whole + places;
    if digits.len() > cut {
        let round = digits[cut] > b'5'
            || (digits[cut] == b'5'
                && (digits[cut - 1] % 2 == 1 || digits[cut + 1..].iter().any(|&b| b != b'0')));
        digits.truncate(cut);
        if round {
            for v in digits.iter_mut().rev() {
                if *v != b'9' {
                    *v += 1;
                    break;
                }
                *v = b'0';
            }
        }
    }
    digits.resize(cut, b'0');
    let mut s = String::new();
    if n < 0.0 {
        s.push('-');
    }
    let digits = std::str::from_utf8(&digits).unwrap();
    let units = digits[..whole].trim_start_matches('0');
    if units.is_empty() {
        s.push('0');
    } else if group {
        s.push_str(&number(units));
    } else {
        s.push_str(units);
    }
    let fraction = &digits[whole..];
    let len = fraction
        .trim_end_matches('0')
        .len()
        .max(places.saturating_sub(trim));
    if len > 0 {
        s.push('.');
        s.push_str(&fraction[..len]);
    }
    s
}

pub fn decimal(n: f64, places: usize, trim: bool) -> String {
    if n != 0. && n.abs() < 1e-6 {
        return if n < 0. { ">-0.000001" } else { "<0.000001" }.into();
    }
    let mut precision = places.min(6);
    while n != 0. && precision < 6 && n.abs() < 10_f64.powi(-(precision as i32)) {
        precision += 1;
    }
    fixed(n, 0, precision, if trim { precision } else { 0 }, true)
}
pub fn credits(n: f64) -> String {
    decimal(
        n,
        if n.abs() >= 1000. {
            0
        } else if n.abs() > 0. && n.abs() < 1. {
            2
        } else {
            1
        },
        false,
    )
}
pub fn money(n: f64) -> String {
    if n > 0. && n < 0.01 {
        "<$0.01".into()
    } else {
        format!("${}", decimal(n, 2, false))
    }
}
pub fn compact(n: f64, unit: &str, trim: bool) -> String {
    let dollar = if unit == "cost" { "$" } else { "" };
    if n == 0. {
        return format!("{dollar}0");
    }
    if n.abs() < 1e-6 {
        return format!("{}{dollar}0.000001", if n < 0. { ">-" } else { "<" });
    }
    let (scale, suffix) = [(12, " T"), (9, " B"), (6, " M"), (3, " K")]
        .into_iter()
        .find(|(e, _)| n.abs() >= 10_f64.powi(*e))
        .unwrap_or((0, ""));
    let mut places = 2;
    while places < 6 && n.abs() < 10_f64.powi(scale - places) {
        places += 1
    }
    let amount = fixed(
        n,
        scale as usize,
        places as usize,
        if trim { places as usize } else { 0 },
        false,
    );
    format!("{dollar}{amount}{suffix}")
}

fn usd_label(n: f64, places: usize) -> String {
    format!("${}", fixed(n, 0, places, places - 4, true))
}

pub fn adaptive_usd(values: &[Option<f64>]) -> Vec<String> {
    use std::collections::HashMap;

    let rounded_zero = |label: &str| matches!(label, "$0.0000" | "$-0.0000");
    let limit: Vec<_> = values.iter().map(|x| x.map(|n| usd_label(n, 9))).collect();
    let mut places = vec![4; values.len()];
    loop {
        let labels: Vec<_> = values
            .iter()
            .zip(&places)
            .map(|(v, p)| v.map(|n| usd_label(n, *p)))
            .collect();
        // Compare the whole column at the same precision step. Only split
        // collisions that can still be distinguished within the display cap.
        let mut groups = HashMap::new();
        for (label, bound) in labels.iter().zip(&limit) {
            let (first, collision) = groups.entry(label).or_insert((bound, false));
            *collision |= *first != bound;
        }
        let mut more = false;
        for (i, v) in values.iter().enumerate() {
            if v.is_none() || *v == Some(0.) || places[i] >= 9 {
                continue;
            }
            if labels[i].as_deref().is_some_and(rounded_zero) || groups[&labels[i]].1 {
                places[i] += 1;
                more = true;
            }
        }
        if !more {
            return labels
                .into_iter()
                .enumerate()
                .map(|(i, s)| match s {
                    Some(label) if rounded_zero(&label) && values[i].is_some_and(|n| n != 0.) => {
                        if label.starts_with("$-") {
                            ">-$0.000000001".into()
                        } else {
                            "<$0.000000001".into()
                        }
                    }
                    Some(label) => label,
                    None => "Unavailable".into(),
                })
                .collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn economics_stops_at_first_nonzero_unambiguous_place() {
        for (value, expected) in [
            (0.0000024999999999999998, "$0.000002"),
            (0.00000025, "$0.0000002"),
            (0.0000099, "$0.00001"),
            (0.0000000001, "<$0.000000001"),
            (-0.0000000001, ">-$0.000000001"),
        ] {
            assert_eq!(adaptive_usd(&[Some(value)]), [expected]);
        }
        assert_eq!(
            adaptive_usd(&[Some(0.0000025), None, Some(0.0000024), Some(0.00000250001)]),
            ["$0.0000025", "Unavailable", "$0.0000024", "$0.000003"]
        );
    }

    #[test]
    fn summary_rounding() {
        assert_eq!(credits(0.), "0.0");
        assert_eq!(money(1234.125), "$1,234.12");
        assert_eq!(money(1234.135), "$1,234.14");
        assert_eq!(money(0.0005), "<$0.01");
        assert_eq!(decimal(0.00001, 2, false), "0.00001");
        assert_eq!(compact(0.0, "cost", false), "$0");
        assert_eq!(compact(12340.0, "cost", false), "$12.34 K");
        assert_eq!(compact(1_000_000.0, "tokens", true), "1 M");
        assert_eq!(
            adaptive_usd(&[Some(0.), Some(0.00001), Some(0.000012)]),
            ["$0.0000", "$0.00001", "$0.000012"]
        );
    }
}
