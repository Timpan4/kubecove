//! Finds a value in text that writes it with escapes: JSON, Go's `%q`, the quotes of the schema
//! library and YAML. Text inside other text can be escaped more than once.
use super::{HIDDEN, QUOTES};
use std::iter::Peekable;
use std::str::Chars;

/// Replaces every escaped form of `value`. With `quoted`, only one that has quotes around it.
pub(super) fn hide(text: String, value: &str, quoted: bool) -> String {
    let differs = |c: char| !c.is_ascii() || c.is_control() || "'\"\\<>&/".contains(c);
    if !value.contains(differs) || !(text.contains('\\') || text.contains("''")) {
        return text;
    }
    let mut shown = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(first) = rest.chars().next() {
        let length = length(rest, value).filter(|length| {
            !quoted
                || (shown.ends_with(QUOTES)
                    && rest[*length..].trim_start_matches('\\').starts_with(QUOTES))
        });
        if let Some(length) = length {
            shown.push_str(HIDDEN);
            rest = &rest[length..];
        } else {
            shown.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    shown
}

/// How many bytes at the start of `text` spell `value`.
fn length(text: &str, value: &str) -> Option<usize> {
    let mut rest = text;
    let mut wanted = value.chars().peekable();
    let mut after_backslash = false;
    while let Some(next) = wanted.next() {
        let bare = rest.trim_start_matches('\\');
        let backslashes = rest.len() - bare.len();
        rest = match next {
            // Every level of escaping doubles them. The last can already belong to the next character.
            '\\' => {
                if backslashes < repeated(&mut wanted, next) {
                    return None;
                }
                after_backslash = true;
                rest = bare;
                continue;
            }
            // YAML doubles them. One after the value closes the text.
            '\'' => {
                let count = repeated(&mut wanted, next);
                let mut found = 0;
                while (found < count || wanted.peek().is_some())
                    && let Some(after) = rest.trim_start_matches('\\').strip_prefix(next)
                {
                    rest = after;
                    found += 1;
                }
                if found < count {
                    return None;
                }
                rest
            }
            _ => match bare.strip_prefix(next) {
                Some(after) if backslashes == 0 || !next.is_ascii_alphanumeric() => after,
                _ if backslashes > 0 || after_backslash => {
                    let (found, after) = sequence(bare)?;
                    (found == next).then_some(after)?
                }
                _ => return None,
            },
        };
        after_backslash = false;
    }
    Some(text.len() - rest.len())
}

/// How often `character`, which was just taken, comes in a row.
fn repeated(wanted: &mut Peekable<Chars<'_>>, character: char) -> usize {
    let mut count = 1;
    while wanted.next_if_eq(&character).is_some() {
        count += 1;
    }
    count
}

/// The character of an escape sequence, from the text after its backslash.
fn sequence(text: &str) -> Option<(char, &str)> {
    let kind = text.chars().next()?;
    let after = &text[kind.len_utf8()..];
    let digits = match kind {
        'n' => return Some(('\n', after)),
        't' => return Some(('\t', after)),
        'r' => return Some(('\r', after)),
        'a' => return Some(('\u{7}', after)),
        'b' => return Some(('\u{8}', after)),
        'v' => return Some(('\u{b}', after)),
        'f' => return Some(('\u{c}', after)),
        'e' => return Some(('\u{1b}', after)),
        'x' => 2,
        'u' => 4,
        'U' => 8,
        _ => return None,
    };
    let (code, after) = number(after, digits)?;
    if !(0xd800..0xdc00).contains(&code) {
        return Some((char::from_u32(code)?, after));
    }
    // JSON writes a character above U+FFFF as two surrogates.
    let (low, after) = number(after.trim_start_matches('\\').strip_prefix('u')?, 4)?;
    let low = low.checked_sub(0xdc00)?;
    Some((
        char::from_u32(0x1_0000 + ((code - 0xd800) << 10) + low)?,
        after,
    ))
}

fn number(text: &str, digits: usize) -> Option<(u32, &str)> {
    let code = u32::from_str_radix(text.get(..digits)?, 16).ok()?;
    Some((code, &text[digits..]))
}
