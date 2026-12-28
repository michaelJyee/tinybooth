//! Parsing `--duration` values like `90`, `30s`, `5m`, `1h30m`, `1.5m`.

use std::time::Duration;

/// Parse a human duration. A bare number means seconds.
pub fn parse(input: &str) -> Result<Duration, String> {
    let s = input.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("duration is empty".into());
    }
    if let Ok(secs) = s.parse::<f64>() {
        return to_duration(secs, input);
    }
    let mut total = 0.0;
    let mut number = String::new();
    for c in s.chars() {
        match c {
            '0'..='9' | '.' => number.push(c),
            'h' | 'm' | 's' => {
                let value: f64 = number
                    .parse()
                    .map_err(|_| format!("`{input}` is not a duration (try 30s, 5m or 1h30m)"))?;
                total += value
                    * match c {
                        'h' => 3600.0,
                        'm' => 60.0,
                        _ => 1.0,
                    };
                number.clear();
            }
            ' ' => {}
            _ => return Err(format!("`{input}` is not a duration (try 30s, 5m or 1h30m)")),
        }
    }
    if !number.is_empty() {
        return Err(format!("`{input}`: add a unit to the last number (s, m or h)"));
    }
    to_duration(total, input)
}

fn to_duration(secs: f64, input: &str) -> Result<Duration, String> {
    if !secs.is_finite() || secs <= 0.0 {
        return Err(format!("`{input}`: duration must be more than zero"));
    }
    Ok(Duration::from_secs_f64(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_forms() {
        assert_eq!(parse("90").unwrap(), Duration::from_secs(90));
        assert_eq!(parse("30s").unwrap(), Duration::from_secs(30));
        assert_eq!(parse("5m").unwrap(), Duration::from_secs(300));
        assert_eq!(parse("1h30m").unwrap(), Duration::from_secs(5400));
        assert_eq!(parse("1h 2m 3s").unwrap(), Duration::from_secs(3723));
        assert_eq!(parse("1.5m").unwrap(), Duration::from_secs(90));
        assert_eq!(parse("0.5").unwrap(), Duration::from_millis(500));
        assert_eq!(parse(" 2M ").unwrap(), Duration::from_secs(120));
    }

    #[test]
    fn rejects_bad_input() {
        for bad in ["", "abc", "5x", "1h30", "0", "-3", "m", "0s"] {
            assert!(parse(bad).is_err(), "{bad} should be rejected");
        }
    }
}
