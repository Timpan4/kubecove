//! Exact Kubernetes quantities, as `resource.ParseQuantity` reads them.
//!
//! `metrics.rs` folds CPU and memory samples into lossy totals. A quota compares any
//! resource against its limit, so this keeps exact values and accepts every suffix.

const NANO_DIGITS: i32 = 9;
/// Kubernetes caps a quantity at 2^63 - 1. A larger value has no comparable meaning here.
const MAX_NANOS: i128 = (i64::MAX as i128) * 1_000_000_000;

/// A quantity in billionths. Kubernetes rounds finer fractions away from zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Quantity(i128);

impl Quantity {
    /// `None` for text Kubernetes rejects and for values past its cap.
    pub fn parse(text: &str) -> Option<Self> {
        let (negative, unsigned) = match text.as_bytes().first()? {
            b'-' => (true, &text[1..]),
            b'+' => (false, &text[1..]),
            _ => (false, text),
        };
        let number_end = unsigned
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(unsigned.len());
        let (number, suffix) = unsigned.split_at(number_end);
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        if fraction.contains('.') || (whole.is_empty() && fraction.is_empty()) {
            return None;
        }
        let (binary, exponent) = scale(suffix)?;

        let fraction = fraction.trim_end_matches('0');
        let digits = format!("{whole}{fraction}");
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            return Some(Self(0));
        }
        let scaled = digits.parse::<i128>().ok()?.checked_mul(binary)?;
        let power = exponent
            .checked_add(NANO_DIGITS)?
            .checked_sub(i32::try_from(fraction.len()).ok()?)?;
        let factor = 10_i128.checked_pow(power.unsigned_abs());
        let nanos = if power >= 0 {
            scaled.checked_mul(factor?)?
        } else {
            // A divisor past i128 leaves less than one billionth, which rounds up to one.
            factor.map_or(1, |factor| {
                scaled / factor + i128::from(scaled % factor != 0)
            })
        };
        (nanos <= MAX_NANOS).then_some(Self(if negative { -nanos } else { nanos }))
    }

    /// The amount in billionths.
    pub fn nanos(self) -> i128 {
        self.0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// `self` as millionths of `limit`, rounded down. `None` without a positive limit.
    pub fn millionths_of(self, limit: Self) -> Option<i128> {
        (limit.0 > 0).then(|| (self.0 * 1_000_000).div_euclid(limit.0))
    }
}

// Each value is at most 2^63 units, so sums stay far inside i128 for any cluster.
impl std::ops::Add for Quantity {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl std::ops::Sub for Quantity {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0)
    }
}

/// The binary multiplier and decimal exponent of a suffix.
fn scale(suffix: &str) -> Option<(i128, i32)> {
    Some(match suffix {
        "" => (1, 0),
        "n" => (1, -9),
        "u" => (1, -6),
        "m" => (1, -3),
        "k" => (1, 3),
        "M" => (1, 6),
        "G" => (1, 9),
        "T" => (1, 12),
        "P" => (1, 15),
        "E" => (1, 18),
        "Ki" => (1 << 10, 0),
        "Mi" => (1 << 20, 0),
        "Gi" => (1 << 30, 0),
        "Ti" => (1 << 40, 0),
        "Pi" => (1 << 50, 0),
        "Ei" => (1 << 60, 0),
        _ => (1, suffix.strip_prefix(['e', 'E'])?.parse().ok()?),
    })
}

#[cfg(test)]
mod tests {
    use super::Quantity;

    fn quantity(text: &str) -> Quantity {
        Quantity::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    #[test]
    fn equal_amounts_compare_equal_across_notations() {
        for (left, right) in [
            ("2", "2000m"),
            ("1Gi", "1024Mi"),
            ("1Gi", "1073741824"),
            ("1.5Gi", "1536Mi"),
            ("1e3", "1k"),
            ("1E3", "1000"),
            ("1E", "1000P"),
            ("12e-1", "1200m"),
            (".5", "500m"),
            ("5.", "+5"),
            ("0.10", "100m"),
            ("1n", "0.1n"),
            ("-1", "-1000m"),
        ] {
            assert_eq!(quantity(left), quantity(right), "{left} and {right}");
        }
    }

    #[test]
    fn order_follows_amounts_rather_than_text() {
        for (smaller, larger) in [
            ("900m", "1"),
            ("9", "10"),
            ("1G", "1Gi"),
            ("512Mi", "1Gi"),
            ("999Ti", "1Pi"),
            ("7Ei", "9223372036854775807"),
        ] {
            assert!(quantity(smaller) < quantity(larger), "{smaller} < {larger}");
        }
    }

    #[test]
    fn rejects_text_kubernetes_rejects_and_values_past_its_cap() {
        for text in [
            "",
            "-",
            ".",
            "1.2.3",
            "1 Gi",
            " 1",
            "Gi",
            "1gi",
            "1K",
            "1e",
            "1e1.5",
            "--1",
            "abc",
            "8Ei",
            "1e40",
            "1e2147483647",
        ] {
            assert_eq!(Quantity::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn share_of_a_limit_rounds_down_and_needs_a_positive_limit() {
        let share = |used, limit| quantity(used).millionths_of(quantity(limit));
        assert_eq!(share("1800m", "2"), Some(900_000));
        assert_eq!(share("1023Mi", "1Gi"), Some(999_023));
        assert_eq!(share("3", "2"), Some(1_500_000));
        assert_eq!(share("7Ei", "7Ei"), Some(1_000_000));
        assert_eq!(share("0", "0"), None);
    }
}
