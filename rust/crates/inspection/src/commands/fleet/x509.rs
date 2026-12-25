//! The end date of a certificate, and nothing else of it.
//!
//! This walks the DER of RFC 5280 up to `validity.notAfter`. It verifies no signature and
//! decides nothing about trust.

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, NaiveDate, Utc};

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;
const UTC_TIME: u8 = 0x17;
const GENERALIZED_TIME: u8 = 0x18;
/// The optional explicit `version`.
const VERSION: u8 = 0xa0;
const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const END: &str = "-----END CERTIFICATE-----";

/// Takes the next element from `input`: its tag and contents.
fn element<'a>(input: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let length = if first < 0x80 {
        usize::from(first)
    } else {
        // Zero would be an indefinite length, which DER does not allow.
        let bytes = usize::from(first & 0x7f);
        if !(1..=4).contains(&bytes) || rest.len() < bytes {
            return None;
        }
        let (length, after) = rest.split_at(bytes);
        rest = after;
        length
            .iter()
            .fold(0_usize, |sum, byte| (sum << 8) | usize::from(*byte))
    };
    if rest.len() < length {
        return None;
    }
    let (contents, after) = rest.split_at(length);
    *input = after;
    Some((tag, contents))
}

fn expect<'a>(input: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    element(input)
        .filter(|(own, _)| *own == tag)
        .map(|(_, contents)| contents)
}

/// RFC 5280 requires seconds and `Z` in both forms.
fn time((tag, text): (u8, &[u8])) -> Option<DateTime<Utc>> {
    let digits = text.strip_suffix(b"Z")?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let pairs: Vec<u32> = digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u32::from(pair[0] - b'0') * 10 + u32::from(pair[1] - b'0'))
        .collect();
    let (year, rest) = match (tag, digits.len()) {
        (UTC_TIME, 12) if pairs[0] >= 50 => (1900 + pairs[0], &pairs[1..]),
        (UTC_TIME, 12) => (2000 + pairs[0], &pairs[1..]),
        (GENERALIZED_TIME, 14) => (pairs[0] * 100 + pairs[1], &pairs[2..]),
        _ => return None,
    };
    NaiveDate::from_ymd_opt(i32::try_from(year).ok()?, rest[0], rest[1])?
        .and_hms_opt(rest[2], rest[3], rest[4])
        .map(|time| time.and_utc())
}

fn not_after(mut der: &[u8]) -> Option<DateTime<Utc>> {
    let mut certificate = expect(&mut der, SEQUENCE)?;
    let mut fields = expect(&mut certificate, SEQUENCE)?;
    if fields.first() == Some(&VERSION) {
        element(&mut fields)?;
    }
    expect(&mut fields, INTEGER)?;
    // The signature algorithm and the issuer.
    expect(&mut fields, SEQUENCE)?;
    expect(&mut fields, SEQUENCE)?;
    let mut validity = expect(&mut fields, SEQUENCE)?;
    element(&mut validity)?;
    time(element(&mut validity)?)
}

/// The end of every certificate in a base64 field of PEM, as Kubernetes stores `tls.crt` and
/// `caBundle`. `None` when there is none or one cannot be read, because then neither the first
/// nor the last end is known.
pub(super) fn ends(field: &str) -> Option<Vec<DateTime<Utc>>> {
    let pem = String::from_utf8(STANDARD.decode(field).ok()?).ok()?;
    let ends: Vec<_> = pem
        .split(BEGIN)
        .skip(1)
        .map(|block| {
            let (body, _) = block.split_once(END)?;
            let body: String = body.split_ascii_whitespace().collect();
            not_after(&STANDARD.decode(body).ok()?)
        })
        .collect::<Option<_>>()?;
    (!ends.is_empty()).then_some(ends)
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    fn tlv(tag: u8, contents: &[u8]) -> Vec<u8> {
        let length = u16::try_from(contents.len()).expect("a short element");
        let mut bytes = vec![tag, 0x82];
        bytes.extend(length.to_be_bytes());
        bytes.extend(contents);
        bytes
    }

    /// The parts of a certificate up to its validity. Its subject is `marker`.
    pub fn certificate(not_after: &str, marker: &str) -> String {
        let tag = if not_after.len() == 13 {
            UTC_TIME
        } else {
            GENERALIZED_TIME
        };
        let validity = [
            tlv(UTC_TIME, b"250101000000Z"),
            tlv(tag, not_after.as_bytes()),
        ];
        let fields = [
            tlv(VERSION, &tlv(INTEGER, &[2])),
            tlv(INTEGER, &[1]),
            tlv(SEQUENCE, &[]),
            tlv(SEQUENCE, &[]),
            tlv(SEQUENCE, &validity.concat()),
            tlv(SEQUENCE, marker.as_bytes()),
        ];
        let der = tlv(SEQUENCE, &tlv(SEQUENCE, &fields.concat()));
        format!("{BEGIN}\n{}\n{END}\n", STANDARD.encode(der))
    }

    pub fn field(pem: &str) -> String {
        STANDARD.encode(pem)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{certificate, field};
    use super::*;

    // A self-signed P-256 certificate from `openssl req -x509`, for the layout of a real one.
    const OPENSSL: &str = "\
-----BEGIN CERTIFICATE-----
MIIBcjCCARigAwIBAgIUD4OnO0IXEzfTMiZtBxk30/MFw9UwCgYIKoZIzj0EAwIw
HzEdMBsGA1UEAwwUZml4dHVyZS5leGFtcGxlLnRlc3QwHhcNMjYxMjI0MTQxMzAz
WhcNMjgwMTI4MTQxMzAzWjAfMR0wGwYDVQQDDBRmaXh0dXJlLmV4YW1wbGUudGVz
dDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABIb9GBK12JBwwUYjhfne4/UTsW3+
jZf8XMO9w7Bp2GBGc8S1Q1a1tvaKoiFsakCgOuiRB0JzYFt5qbbDAlggNLSjMjAw
MB0GA1UdDgQWBBSHP0rh3tXQsgumrCo5a4RYSk5NgzAPBgNVHRMBAf8EBTADAQH/
MAoGCCqGSM49BAMCA0gAMEUCIHrWAbhYXjk0X0fZMh84l8eKL5+rwsbooW7yYhDh
irO3AiEA27YJjvsk9SZWLu36tvzyj4OO+ETjg3XNFqY6Uya4ebw=
-----END CERTIFICATE-----
";

    fn text(field: &str) -> Option<Vec<String>> {
        ends(field).map(|ends| ends.iter().map(DateTime::to_rfc3339).collect())
    }

    #[test]
    fn reads_the_end_of_a_real_certificate_and_of_both_time_forms() {
        assert_eq!(
            text(&field(OPENSSL)),
            Some(vec!["2028-01-28T14:13:03+00:00".to_owned()])
        );
        let both = certificate("491231235959Z", "a") + &certificate("20500101000000Z", "b");
        assert_eq!(
            text(&field(&both)),
            Some(vec![
                "2049-12-31T23:59:59+00:00".into(),
                "2050-01-01T00:00:00+00:00".into()
            ])
        );
    }

    // Failure mode: hostile or cut-off bytes panic, or one unreadable certificate is skipped.
    #[test]
    fn broken_input_has_no_date() {
        let good = certificate("270101000000Z", "a");
        let bad = format!("{BEGIN}\nMAA=\n{END}\n");
        for pem in ["", "text", &bad, &(good.clone() + &bad), &good[..60]] {
            assert_eq!(ends(&field(pem)), None, "{pem}");
        }
        assert_eq!(ends("not base64"), None);
        let body: String = OPENSSL
            .lines()
            .filter(|line| !line.starts_with('-'))
            .collect();
        let der = STANDARD.decode(body).expect("fixture");
        for length in 0..der.len() {
            let _ = not_after(&der[..length]);
        }
        assert_eq!(not_after(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]), None);
    }
}
