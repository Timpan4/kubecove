//! Typed filters in the resource search box, such as
//! `kind=Pod restarts>=3 age<2h`. They filter rows that were already read and
//! never change what is read.
//!
//! The web client has the same grammar in
//! `src/features/resources/resourceQuery.ts`.
//! `src/lib/resource-query-workspace.json` is the shared contract for both.

use chrono::{DateTime, Utc};
use kubecove_lib::models::ResourceSummary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Kind,
    Namespace,
    Context,
    Name,
    Restarts,
    Age,
}

impl Field {
    const ALL: [Self; 6] = [
        Self::Kind,
        Self::Namespace,
        Self::Context,
        Self::Name,
        Self::Restarts,
        Self::Age,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Kind => "kind",
            Self::Namespace => "namespace",
            Self::Context => "context",
            Self::Name => "name",
            Self::Restarts => "restarts",
            Self::Age => "age",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|field| field.name().eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Operator {
    /// Two-character operators come first, so `>=` is not read as `>`.
    const ALL: [(&'static str, Self); 6] = [
        ("!=", Self::NotEqual),
        (">=", Self::GreaterOrEqual),
        ("<=", Self::LessOrEqual),
        ("=", Self::Equal),
        (">", Self::Greater),
        ("<", Self::Less),
    ];

    fn symbol(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, operator)| *operator == self)
            .map_or("=", |(symbol, _)| symbol)
    }

    fn ordered(self) -> bool {
        !matches!(self, Self::Equal | Self::NotEqual)
    }

    fn compare(self, left: i64, right: i64) -> bool {
        match self {
            Self::Equal => left == right,
            Self::NotEqual => left != right,
            Self::Greater => left > right,
            Self::GreaterOrEqual => left >= right,
            Self::Less => left < right,
            Self::LessOrEqual => left <= right,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    pub field: Field,
    operator: Operator,
    /// The value as typed.
    value: String,
    /// The restart count, or the age in milliseconds. Zero for text fields.
    amount: i64,
}

impl Term {
    pub fn text(&self) -> String {
        format!(
            "{}{}{}",
            self.field.name(),
            self.operator.symbol(),
            self.value
        )
    }

    fn matches(&self, row: &ResourceSummary, now: DateTime<Utc>) -> bool {
        let text = |equal: bool| equal == (self.operator == Operator::Equal);
        match self.field {
            Field::Kind => text(row.kind.to_lowercase() == self.value.to_lowercase()),
            Field::Namespace => row
                .namespace
                .as_ref()
                .is_some_and(|namespace| text(*namespace == self.value)),
            Field::Context => text(row.cluster == self.value),
            Field::Name => text(row.name == self.value),
            // A row that does not report the value never matches, so a gap is not read as zero.
            Field::Restarts => row
                .restarts
                .is_some_and(|count| self.operator.compare(i64::from(count), self.amount)),
            Field::Age => row
                .created_at
                .as_deref()
                .and_then(|created| DateTime::parse_from_rfc3339(created).ok())
                .is_some_and(|created| {
                    let age = (now - created.with_timezone(&Utc)).num_milliseconds();
                    self.operator.compare(age.max(0), self.amount)
                }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// What is left for the substring search.
    pub text: String,
    pub terms: Vec<Term>,
    /// An invalid query matches no rows, so a typo is never read as "no filter".
    pub error: Option<String>,
}

/// A token's field, operator and value, or `None` for plain search text.
fn split_token(token: &str) -> Option<(&str, Operator, &str)> {
    let (name, rest) = token.split_at(token.find(['=', '!', '<', '>'])?);
    Operator::ALL.iter().find_map(|(symbol, operator)| {
        rest.strip_prefix(symbol)
            .map(|value| (name, *operator, value))
    })
}

fn names_label(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.strip_prefix("label").is_some_and(|rest| {
        rest.strip_prefix('s')
            .unwrap_or(rest)
            .starts_with([':', '=', '!', '<', '>'])
    })
}

/// `digits` as a number of one to `limit` ASCII digits.
fn whole_number(digits: &str, limit: usize) -> Option<i64> {
    ((1..=limit).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

fn age_ms(value: &str) -> Option<i64> {
    let unit = value.chars().next_back()?;
    let unit_ms = match unit {
        's' => 1_000,
        'm' => 60_000,
        'h' => 3_600_000,
        'd' => 86_400_000,
        'w' => 604_800_000,
        _ => return None,
    };
    whole_number(&value[..value.len() - 1], 6).map(|count| count * unit_ms)
}

/// `None` is plain search text.
fn parse_term(token: &str) -> Option<Result<Term, String>> {
    if names_label(token) {
        return Some(Err(format!(
            "Labels are not on resource rows, so \"{token}\" cannot filter here."
        )));
    }
    let (name, operator, value) = split_token(token)?;
    Some(typed_term(name, operator, value))
}

fn typed_term(name: &str, operator: Operator, value: &str) -> Result<Term, String> {
    if name.is_empty() {
        return Err("Write a filter without spaces, such as age<2h.".into());
    }
    let Some(field) = Field::named(name) else {
        return Err(format!(
            "Unknown field \"{name}\". Use kind, namespace, context, name, restarts or age."
        ));
    };
    let symbol = operator.symbol();
    match field {
        Field::Age if !operator.ordered() => {
            return Err(format!("age works with <, <=, > and >=, not {symbol}."));
        }
        Field::Age | Field::Restarts => {}
        _ if operator.ordered() => {
            return Err(format!(
                "{} works with = and !=, not {symbol}.",
                field.name()
            ));
        }
        _ => {}
    }
    if value.is_empty() {
        return Err(format!("{} needs a value after {symbol}.", field.name()));
    }
    let amount = match field {
        Field::Restarts => whole_number(value, 9).ok_or_else(|| {
            format!("restarts needs a whole number, such as 3. \"{value}\" is not valid.")
        })?,
        Field::Age => age_ms(value).ok_or_else(|| {
            format!(
                "age needs a whole number and a unit: s, m, h, d or w, such as 2h. \"{value}\" is not valid."
            )
        })?,
        _ => 0,
    };
    Ok(Term {
        field,
        operator,
        value: value.to_owned(),
        amount,
    })
}

impl Query {
    pub fn parse(query: &str) -> Self {
        let mut terms = Vec::new();
        let mut text = Vec::new();
        for token in query.split_whitespace() {
            match parse_term(token) {
                None => text.push(token),
                Some(Ok(term)) => terms.push(term),
                Some(Err(error)) => {
                    return Self {
                        error: Some(error),
                        ..Self::default()
                    };
                }
            }
        }
        Self {
            // Without a filter the text stays exactly as typed, spaces included.
            text: if terms.is_empty() {
                query.trim().to_owned()
            } else {
                text.join(" ")
            },
            terms,
            error: None,
        }
    }

    /// Whether `row` passes every filter. The text is matched by the search index.
    pub fn matches(&self, row: &ResourceSummary, now: DateTime<Utc>) -> bool {
        self.error.is_none() && self.terms.iter().all(|term| term.matches(row, now))
    }

    pub fn filters_age(&self) -> bool {
        self.terms.iter().any(|term| term.field == Field::Age)
    }

    /// Filters that can only be empty because the current scope did not read what they name.
    pub fn unread_hints(
        &self,
        kinds: &[String],
        namespaces: &[String],
        contexts: &[String],
    ) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.terms
            .iter()
            .filter(|term| term.operator == Operator::Equal)
            .filter_map(|Term { field, value, .. }| match field {
                Field::Kind
                    if !kinds
                        .iter()
                        .any(|kind| kind.to_lowercase() == value.to_lowercase()) =>
                {
                    Some(format!("Kind {value} is not selected, so it was not read."))
                }
                Field::Namespace if !namespaces.is_empty() && !namespaces.contains(value) => Some(
                    format!("Namespace {value} is not selected, so it was not read."),
                ),
                Field::Context if !contexts.contains(value) => Some(format!(
                    "Context {value} is not in this scope, so it was not read."
                )),
                _ => None,
            })
            .filter(|hint| seen.insert(hint.clone()))
            .collect()
    }
}

/// Replaces every filter on `field` with `term`, or removes them.
pub fn replace_term(query: &str, field: Field, term: Option<&str>) -> String {
    query
        .split_whitespace()
        .filter(|token| {
            split_token(token).is_none_or(|(name, ..)| !name.eq_ignore_ascii_case(field.name()))
        })
        .chain(term)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Removes one filter, by its position among the filters.
pub fn remove_term(query: &str, position: usize) -> String {
    let mut seen = 0;
    query
        .split_whitespace()
        .filter(|token| {
            if split_token(token).is_none() {
                return true;
            }
            seen += 1;
            seen != position + 1
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .expect("list")
            .iter()
            .map(|item| item.as_str().expect("text").to_owned())
            .collect()
    }

    fn row(value: &Value) -> ResourceSummary {
        let mut value = value.clone();
        value["age"] = "".into();
        serde_json::from_value(value).expect("row")
    }

    #[test]
    fn the_grammar_follows_the_contract_shared_with_the_web_client() {
        let contract: Value = serde_json::from_str(include_str!(
            "../../../src/lib/resource-query-workspace.json"
        ))
        .expect("contract");
        let now = DateTime::parse_from_rfc3339(contract["now"].as_str().expect("now"))
            .expect("time")
            .with_timezone(&Utc);
        let rows = contract["rows"].as_array().expect("rows");
        for case in contract["valid"].as_array().expect("valid") {
            let text = case["query"].as_str().expect("query");
            let query = Query::parse(text);
            assert_eq!(query.error, None, "{text}");
            assert_eq!(query.text, case["text"].as_str().expect("text"), "{text}");
            let terms: Vec<String> = query.terms.iter().map(Term::text).collect();
            assert_eq!(terms, strings(&case["terms"]), "{text}");
            let matched: Vec<String> = rows
                .iter()
                .filter(|value| query.matches(&row(value), now))
                .map(|value| value["id"].as_str().expect("id").to_owned())
                .collect();
            assert_eq!(matched, strings(&case["matches"]), "{text}");
        }
        for case in contract["invalid"].as_array().expect("invalid") {
            let text = case["query"].as_str().expect("query");
            let query = Query::parse(text);
            assert_eq!(query.error.as_deref(), case["error"].as_str(), "{text}");
            assert!(
                rows.iter().all(|value| !query.matches(&row(value), now)),
                "{text} must match nothing"
            );
        }
        for case in contract["replace"].as_array().expect("replace") {
            let text = case["query"].as_str().expect("query");
            let field = Field::named(case["field"].as_str().expect("field")).expect("known field");
            assert_eq!(
                replace_term(text, field, case["term"].as_str()),
                case["result"].as_str().expect("result"),
                "{text}"
            );
        }
        let scope = &contract["scope"];
        for case in contract["unread"].as_array().expect("unread") {
            let text = case["query"].as_str().expect("query");
            assert_eq!(
                Query::parse(text).unread_hints(
                    &strings(&scope["kinds"]),
                    &strings(&scope["namespaces"]),
                    &strings(&scope["contexts"]),
                ),
                strings(&case["hints"]),
                "{text}"
            );
        }
    }

    #[test]
    fn one_filter_is_removed_and_the_rest_of_the_search_stays() {
        assert_eq!(remove_term("api kind=Pod age<2h", 0), "api age<2h");
        assert_eq!(remove_term("api kind=Pod age<2h", 1), "api kind=Pod");
    }
}
