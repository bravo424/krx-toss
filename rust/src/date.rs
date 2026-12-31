//! Dates are plain `yyyymmdd` integers.
pub type Ymd = u32;

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
pub fn to_days(d: Ymd) -> i64 {
    let (y, m, day) = ((d / 10000) as i64, ((d / 100) % 100) as i64, (d % 100) as i64);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    era * 146097 + (yoe * 365 + yoe / 4 - yoe / 100 + doy) - 719468
}

pub fn from_days(z: i64) -> Ymd {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y * 10000 + m * 100 + d) as u32
}

pub fn is_weekend(d: Ymd) -> bool {
    // 1970-01-01 was a Thursday; 0 = Monday.
    (to_days(d) + 3).rem_euclid(7) >= 5
}

/// Accepts `yyyymmdd`, `yyyy-mm-dd` and ISO timestamps.
pub fn parse(s: &str) -> Option<Ymd> {
    let head = s.trim();
    let digits: String = if head.len() >= 10 && head.as_bytes()[4] == b'-' {
        head.get(..10)?.chars().filter(|c| *c != '-').collect()
    } else {
        head.to_string()
    };
    if digits.len() != 8 {
        return None;
    }
    let v: u32 = digits.parse().ok()?;
    (from_days(to_days(v)) == v).then_some(v)
}

/// Today's date in Korea (UTC+9, no daylight saving).
pub fn today_kst() -> Ymd {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    from_days((secs + 9 * 3600).div_euclid(86400))
}

pub fn iso(d: Ymd) -> String {
    format!("{:04}-{:02}-{:02}", d / 10000, (d / 100) % 100, d % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trips_and_weekends() {
        for d in [19700101, 20240229, 20261230, 20200101] {
            assert_eq!(from_days(to_days(d)), d);
        }
        assert!(is_weekend(20261226)); // Saturday
        assert!(!is_weekend(20261230)); // Wednesday
        assert_eq!(parse("2026-08-20T00:00:00.000+09:00"), Some(20260820));
        assert_eq!(parse("20260231"), None);
    }
}
