//! Lenient decoding of metrics samples. Metrics servers may send any JSON here:
//! a field of an unexpected shape reads as missing instead of failing the list.
//! Values are folded into totals while they decode, so no JSON tree is built.
use super::{parse_cpu_millicores, parse_memory_bytes};
use kubecove_kube::commands::list_projection::Text;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, SeqAccess, Visitor},
};
use std::{borrow::Cow, fmt};

/// Visitor methods that read a shape as missing.
macro_rules! read_as_missing {
    (scalars) => {
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("any JSON value")
        }

        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(Self::Value::default())
        }

        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(Self::Value::default())
        }

        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(Self::Value::default())
        }

        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(Self::Value::default())
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(Self::Value::default())
        }
    };
    (text) => {
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok(Self::Value::default())
        }
    };
    (sequence) => {
        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
            while sequence.next_element::<Ignored>()?.is_some() {}
            Ok(Self::Value::default())
        }
    };
    (map) => {
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<Text<'de>, Ignored>()?.is_some() {}
            Ok(Self::Value::default())
        }
    };
}

/// A skipped value. Unlike serde's `IgnoredAny`, it is decoded like a JSON
/// value, so a number out of range still fails the list.
#[derive(Default)]
struct Ignored(());

impl<'de> Deserialize<'de> for Ignored {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AnyValue;
        impl<'de> Visitor<'de> for AnyValue {
            type Value = Ignored;
            read_as_missing!(scalars);
            read_as_missing!(text);
            read_as_missing!(sequence);
            read_as_missing!(map);
        }
        deserializer.deserialize_any(AnyValue)
    }
}

/// The text of a string value, or nothing for any other value.
#[derive(Default)]
struct LenientText<'a>(Option<Cow<'a, str>>);

impl<'de: 'a, 'a> Deserialize<'de> for LenientText<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextValue;
        impl<'de> Visitor<'de> for TextValue {
            type Value = LenientText<'de>;
            read_as_missing!(scalars);
            read_as_missing!(sequence);
            read_as_missing!(map);

            fn visit_borrowed_str<E>(self, text: &'de str) -> Result<Self::Value, E> {
                Ok(LenientText(Some(Cow::Borrowed(text))))
            }

            fn visit_str<E>(self, text: &str) -> Result<Self::Value, E> {
                Ok(LenientText(Some(Cow::Owned(text.to_owned()))))
            }
        }
        deserializer.deserialize_any(TextValue)
    }
}

pub(super) fn lenient_string<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let text = LenientText::deserialize(deserializer)?;
    Ok(text.0.map(Cow::into_owned))
}

/// What one `usage` object reports.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Usage {
    pub(super) cpu_millicores: Option<f64>,
    pub(super) memory_bytes: Option<i64>,
}

impl<'de> Deserialize<'de> for Usage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UsageValue;
        impl<'de> Visitor<'de> for UsageValue {
            type Value = Usage;
            read_as_missing!(scalars);
            read_as_missing!(text);
            read_as_missing!(sequence);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                // A repeated key replaces the earlier value, as in a JSON object.
                let mut usage = Usage::default();
                while let Some(Text(key)) = map.next_key::<Text<'de>>()? {
                    match key.as_ref() {
                        "cpu" => {
                            let LenientText(quantity) = map.next_value::<LenientText<'de>>()?;
                            usage.cpu_millicores =
                                quantity.as_deref().and_then(parse_cpu_millicores);
                        }
                        "memory" => {
                            let LenientText(quantity) = map.next_value::<LenientText<'de>>()?;
                            usage.memory_bytes = quantity.as_deref().and_then(parse_memory_bytes);
                        }
                        _ => {
                            map.next_value::<Ignored>()?;
                        }
                    }
                }
                Ok(usage)
            }
        }
        deserializer.deserialize_any(UsageValue)
    }
}

#[derive(Default)]
struct Container {
    usage: Usage,
}

impl<'de> Deserialize<'de> for Container {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContainerValue;
        impl<'de> Visitor<'de> for ContainerValue {
            type Value = Container;
            read_as_missing!(scalars);
            read_as_missing!(text);
            read_as_missing!(sequence);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut container = Container::default();
                while let Some(Text(key)) = map.next_key::<Text<'de>>()? {
                    if key.as_ref() == "usage" {
                        container.usage = map.next_value()?;
                    } else {
                        map.next_value::<Ignored>()?;
                    }
                }
                Ok(container)
            }
        }
        deserializer.deserialize_any(ContainerValue)
    }
}

/// The summed usage of a `containers` array.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ContainerTotals {
    pub(super) usage: Usage,
}

/// A running total. One that overflows is missing, and stays missing. So is one
/// that no container reported.
struct UsageSum {
    cpu_millicores: Option<f64>,
    has_cpu: bool,
    memory_bytes: Option<i64>,
    has_memory: bool,
}

impl UsageSum {
    fn new() -> Self {
        Self {
            cpu_millicores: Some(0.0),
            has_cpu: false,
            memory_bytes: Some(0),
            has_memory: false,
        }
    }

    fn include(&mut self, usage: Usage) {
        if let Some(cpu_millicores) = usage.cpu_millicores {
            self.cpu_millicores = self
                .cpu_millicores
                .map(|total| total + cpu_millicores)
                .filter(|total| total.is_finite());
            self.has_cpu = true;
        }

        if let Some(memory_bytes) = usage.memory_bytes {
            self.memory_bytes = self
                .memory_bytes
                .and_then(|total| total.checked_add(memory_bytes));
            self.has_memory = true;
        }
    }

    fn total(self) -> Usage {
        Usage {
            cpu_millicores: self.cpu_millicores.filter(|_| self.has_cpu),
            memory_bytes: self.memory_bytes.filter(|_| self.has_memory),
        }
    }
}

impl<'de> Deserialize<'de> for ContainerTotals {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContainersValue;
        impl<'de> Visitor<'de> for ContainersValue {
            type Value = ContainerTotals;
            read_as_missing!(scalars);
            read_as_missing!(text);
            read_as_missing!(map);

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut containers: A,
            ) -> Result<Self::Value, A::Error> {
                let mut sum = UsageSum::new();
                while let Some(container) = containers.next_element::<Container>()? {
                    sum.include(container.usage);
                }

                Ok(ContainerTotals { usage: sum.total() })
            }
        }
        deserializer.deserialize_any(ContainersValue)
    }
}
