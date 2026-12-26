//! Limits on what a small draft can grow to in memory. The server is shared, so one preview must
//! not use it up.
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

/// About the memory of one value or key besides its text.
const NODE: usize = 64;

/// Memory that is left for one evaluation. It is charged before anything is copied.
pub(super) struct Budget(usize);

/// The evaluation would need more than its budget.
#[derive(Debug)]
pub(super) struct Exceeded;

impl Budget {
    pub(super) const fn new(bytes: usize) -> Self {
        Self(bytes)
    }

    pub(super) fn text(&mut self, bytes: usize) -> Result<(), Exceeded> {
        self.0 = self.0.checked_sub(bytes).ok_or(Exceeded)?;
        Ok(())
    }

    /// One value without its content.
    pub(super) fn node(&mut self) -> Result<(), Exceeded> {
        self.text(NODE)
    }

    /// Stops at the limit, so it never walks more than the budget allows.
    pub(super) fn value(&mut self, value: &Value) -> Result<(), Exceeded> {
        self.node()?;
        match value {
            Value::String(text) => self.text(text.len()),
            Value::Array(items) => items.iter().try_for_each(|item| self.value(item)),
            Value::Object(fields) => self.fields(fields),
            _ => Ok(()),
        }
    }

    pub(super) fn fields(&mut self, fields: &Map<String, Value>) -> Result<(), Exceeded> {
        fields.iter().try_for_each(|(key, value)| {
            self.text(NODE + key.len())?;
            self.value(value)
        })
    }
}

/// Counts a YAML document with its aliases expanded, and keeps nothing of it. The count is what is
/// left, and 0 when the document is larger.
pub(super) struct Expanded<'a>(pub(super) &'a mut usize);

impl Expanded<'_> {
    fn count<E: Error>(&mut self, bytes: usize) -> Result<(), E> {
        let left = self.0.checked_sub(bytes + 1);
        *self.0 = left.unwrap_or(0);
        left.map(|_| ())
            .ok_or_else(|| E::custom("the document is too large"))
    }
}

impl<'de> DeserializeSeed<'de> for Expanded<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Expanded<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a YAML value")
    }

    fn visit_bool<E: Error>(mut self, _: bool) -> Result<(), E> {
        self.count(0)
    }

    fn visit_i64<E: Error>(mut self, _: i64) -> Result<(), E> {
        self.count(0)
    }

    fn visit_u64<E: Error>(mut self, _: u64) -> Result<(), E> {
        self.count(0)
    }

    fn visit_f64<E: Error>(mut self, _: f64) -> Result<(), E> {
        self.count(0)
    }

    fn visit_unit<E: Error>(mut self) -> Result<(), E> {
        self.count(0)
    }

    fn visit_str<E: Error>(mut self, text: &str) -> Result<(), E> {
        self.count(text.len())
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut items: A) -> Result<(), A::Error> {
        self.count::<A::Error>(0)?;
        while items.next_element_seed(Expanded(self.0))?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut fields: A) -> Result<(), A::Error> {
        self.count::<A::Error>(0)?;
        while fields.next_key_seed(Expanded(self.0))?.is_some() {
            fields.next_value_seed(Expanded(self.0))?;
        }
        Ok(())
    }
}
