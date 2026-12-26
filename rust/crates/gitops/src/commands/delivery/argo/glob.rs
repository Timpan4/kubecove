//! The glob syntax of Argo CD's sync window selectors: `github.com/gobwas/glob` without
//! separators, so `*` also crosses `/` in a cluster URL.
use std::iter::Peekable;
use std::str::Chars;

enum Token {
    Literal(char),
    AnyRun,
    AnyOne,
    Set {
        negated: bool,
        chars: Vec<char>,
    },
    Range {
        negated: bool,
        low: char,
        high: char,
    },
    Alternatives(Vec<Vec<Token>>),
}

/// A malformed pattern matches nothing, as in Argo CD.
pub(in crate::commands) fn matches(pattern: &str, text: &str) -> bool {
    let mut input = pattern.chars().peekable();
    let Some(tokens) = parse(&mut input, 0) else {
        return false;
    };
    let text: Vec<char> = text.chars().collect();
    let mut start = vec![false; text.len() + 1];
    start[0] = true;
    run(&tokens, &text, start)[text.len()]
}

/// Deeper nesting than any real selector. A pattern beyond it counts as malformed.
const MAX_DEPTH: usize = 16;

/// Parses up to the end, or up to the `,` or `}` that ends an alternative when nested.
fn parse(input: &mut Peekable<Chars>, depth: usize) -> Option<Vec<Token>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut tokens = Vec::new();
    while let Some(&next) = input.peek() {
        if depth > 0 && matches!(next, ',' | '}') {
            return Some(tokens);
        }
        input.next();
        tokens.push(match next {
            '*' => Token::AnyRun,
            '?' => Token::AnyOne,
            '\\' => Token::Literal(input.next()?),
            '[' => class(input)?,
            '{' => {
                let mut alternatives = Vec::new();
                loop {
                    alternatives.push(parse(input, depth + 1)?);
                    if input.next()? == '}' {
                        break Token::Alternatives(alternatives);
                    }
                }
            }
            literal => Token::Literal(literal),
        });
    }
    (depth == 0).then_some(tokens)
}

/// `[abc]`, `[a-c]` or either after `!`. A class holds one range or a list, never both.
fn class(input: &mut Peekable<Chars>) -> Option<Token> {
    let negated = input.next_if_eq(&'!').is_some();
    let mut next = input.next()?;
    if input.next_if_eq(&'-').is_some() {
        let high = input.next()?;
        return (input.next()? == ']' && next <= high).then_some(Token::Range {
            negated,
            low: next,
            high,
        });
    }
    let mut chars = Vec::new();
    while next != ']' {
        chars.push(if next == '\\' { input.next()? } else { next });
        next = input.next()?;
    }
    (!chars.is_empty()).then_some(Token::Set { negated, chars })
}

/// The text positions reachable from `positions` through `tokens`. Linear in the text for each
/// token, so a hostile pattern cannot make it backtrack.
fn run(tokens: &[Token], text: &[char], mut positions: Vec<bool>) -> Vec<bool> {
    for token in tokens {
        positions = match token {
            Token::AnyRun => {
                let mut reached = false;
                positions
                    .iter()
                    .map(|position| {
                        reached |= position;
                        reached
                    })
                    .collect()
            }
            Token::Alternatives(alternatives) => {
                let mut merged = vec![false; positions.len()];
                for alternative in alternatives {
                    for (merged, position) in
                        merged
                            .iter_mut()
                            .zip(run(alternative, text, positions.clone()))
                    {
                        *merged |= position;
                    }
                }
                merged
            }
            single => std::iter::once(false)
                .chain(
                    text.iter()
                        .zip(&positions)
                        .map(|(character, position)| *position && accepts(single, *character)),
                )
                .collect(),
        };
    }
    positions
}

fn accepts(token: &Token, character: char) -> bool {
    match token {
        Token::Literal(literal) => *literal == character,
        Token::AnyOne => true,
        Token::Set { negated, chars } => chars.contains(&character) != *negated,
        Token::Range { negated, low, high } => (*low..=*high).contains(&character) != *negated,
        Token::AnyRun | Token::Alternatives(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn follows_the_selector_syntax_of_argo_cd() {
        for (pattern, text) in [
            ("*", ""),
            ("prod-*", "prod-api"),
            ("https://*", "https://kubernetes.default.svc"),
            ("a?c", "abc"),
            ("{prod,staging}-*", "staging-api"),
            ("{a{b,c},}x", "acx"),
            ("{a,}x", "x"),
            ("[!a-c]1", "d1"),
            ("[abc]1", "b1"),
            (r"a\*", "a*"),
            ("a,b}", "a,b}"),
        ] {
            assert!(matches(pattern, text), "{pattern} should match {text}");
        }
        for (pattern, text) in [
            ("prod", "prod-api"),
            ("prod-*", "preprod-api"),
            ("Prod", "prod"),
            ("[!a-c]1", "b1"),
            (r"a\*", "ab"),
            // Malformed in gobwas/glob, so Argo CD matches nothing.
            ("[a-z0-9]*", "a"),
            ("{prod", "prod"),
            ("[]a", "a"),
            ("a\\", "a\\"),
        ] {
            assert!(!matches(pattern, text), "{pattern} should not match {text}");
        }
    }
}
