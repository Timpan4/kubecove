//! Reads YAML from files, charts and clusters with a limit on what its aliases expand to.
//!
//! A parsed value holds a copy of every alias, so a few kilobytes can ask for gigabytes. The parser
//! only limits how often it follows an alias.
use serde::Deserialize;
use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, Error, MapAccess, SeqAccess, VariantAccess, Visitor,
};
use std::fmt;

/// What one node costs on top of its text. A parsed node takes about this much memory.
const NODE_COST: usize = 64;
const DEFAULT_LIMIT: usize = 64 * 1024 * 1024;

/// How much YAML may still be read. Documents that belong together share one budget.
#[derive(Debug)]
pub struct YamlBudget {
    left: usize,
    is_exceeded: bool,
}

impl Default for YamlBudget {
    fn default() -> Self {
        Self::new(DEFAULT_LIMIT)
    }
}

impl YamlBudget {
    /// `bytes` is the approximate memory of the parsed values.
    pub fn new(bytes: usize) -> Self {
        Self {
            left: bytes,
            is_exceeded: false,
        }
    }

    /// Something did not fit. Nothing can be read after that.
    pub fn is_exceeded(&self) -> bool {
        self.is_exceeded
    }

    fn charge<E: Error>(&mut self, text: usize) -> Result<(), E> {
        match self.left.checked_sub(NODE_COST.saturating_add(text)) {
            Some(left) if !self.is_exceeded => {
                self.left = left;
                Ok(())
            }
            _ => {
                self.is_exceeded = true;
                Err(E::custom("the YAML expands to too much data"))
            }
        }
    }
}

#[derive(Debug)]
pub enum YamlReadError {
    /// The budget is spent.
    TooLarge,
    Invalid(serde_yaml::Error),
}

/// Every document of `text`, or why it cannot be read. Refuses duplicate keys.
pub fn parse_yaml(
    text: &str,
    budget: &mut YamlBudget,
) -> Result<Vec<serde_yaml::Value>, YamlReadError> {
    check_yaml(text, budget)?;
    serde_yaml::Deserializer::from_str(text)
        .map(serde_yaml::Value::deserialize)
        .collect::<Result<_, _>>()
        .map_err(YamlReadError::Invalid)
}

/// Counts what `text` expands to and stores none of it. Call it before reading `text` into a type.
/// Do not read `text` after an error.
pub fn check_yaml(text: &str, budget: &mut YamlBudget) -> Result<(), YamlReadError> {
    if budget.is_exceeded {
        return Err(YamlReadError::TooLarge);
    }
    for document in serde_yaml::Deserializer::from_str(text) {
        if let Err(error) = Count(&mut *budget).deserialize(document) {
            return Err(if budget.is_exceeded {
                YamlReadError::TooLarge
            } else {
                YamlReadError::Invalid(error)
            });
        }
    }
    Ok(())
}

/// `IgnoredAny` would skip aliases, so this visits every node.
struct Count<'a>(&'a mut YamlBudget);

impl<'de> DeserializeSeed<'de> for Count<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Count<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any YAML value")
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_i64<E: Error>(self, _: i64) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_i128<E: Error>(self, _: i128) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_u64<E: Error>(self, _: u64) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_u128<E: Error>(self, _: u128) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_f64<E: Error>(self, _: f64) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<(), E> {
        self.0.charge(text.len())
    }

    fn visit_none<E: Error>(self) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_unit<E: Error>(self) -> Result<(), E> {
        self.0.charge(0)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<(), A::Error> {
        self.0.charge(0)?;
        while items.next_element_seed(Count(&mut *self.0))?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<(), A::Error> {
        self.0.charge(0)?;
        while entries.next_key_seed(Count(&mut *self.0))?.is_some() {
            entries.next_value_seed(Count(&mut *self.0))?;
        }
        Ok(())
    }

    /// A value with a custom tag.
    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<(), A::Error> {
        let (tag, contents) = data.variant::<String>()?;
        self.0.charge(tag.len())?;
        contents.newtype_variant_seed(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two million values in about eight kilobytes.
    fn alias_bomb() -> String {
        format!(
            "a: &a [{}]\nb: [{}]\n",
            "x,".repeat(1000),
            "*a,".repeat(2000)
        )
    }

    #[test]
    fn aliases_are_counted_as_often_as_they_are_used() {
        let mut budget = YamlBudget::default();
        let result = parse_yaml(&alias_bomb(), &mut budget);
        assert!(matches!(result, Err(YamlReadError::TooLarge)));

        // Later documents of the same project are refused too.
        assert!(budget.is_exceeded());
        let result = check_yaml("a: 1\n", &mut budget);
        assert!(matches!(result, Err(YamlReadError::TooLarge)));
    }

    #[test]
    fn keys_text_and_tagged_values_are_counted() {
        let long = "x".repeat(1000);
        for text in [
            long.clone(),
            format!("{long}: 1"),
            format!("a: !{long} 1"),
            format!("a: !tag [{long}]"),
            format!("a: 1\n---\n{long}\n"),
        ] {
            let mut budget = YamlBudget::new(1000);
            let result = check_yaml(&text, &mut budget);
            assert!(matches!(result, Err(YamlReadError::TooLarge)), "{text}");
        }
    }

    #[test]
    fn ordinary_yaml_reads_as_before() {
        let text = "a: &a {n: 1, f: 1.5, t: true, z: null}\nb: *a\nc: !tag [x]\n---\n- 2\n";
        let expected: Vec<_> = serde_yaml::Deserializer::from_str(text)
            .map(|document| serde_yaml::Value::deserialize(document).unwrap())
            .collect();
        let read = parse_yaml(text, &mut YamlBudget::default()).unwrap();
        assert_eq!(read, expected);
        assert_eq!(read.len(), 2);
    }

    #[test]
    fn invalid_yaml_and_duplicate_keys_keep_their_line() {
        for text in ["a: 1\nb: c: d\n", "x:\n  a: 1\n  a: 2\n"] {
            let expected = serde_yaml::from_str::<serde_yaml::Value>(text).unwrap_err();
            let Err(YamlReadError::Invalid(error)) = parse_yaml(text, &mut YamlBudget::default())
            else {
                panic!("{text} was read");
            };
            assert_eq!(error.to_string(), expected.to_string());
        }
    }
}
