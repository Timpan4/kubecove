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

/// Visitor methods for the shapes a lenient value does not read.
macro_rules! ignore {
    (scalars) => {
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("any JSON value")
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
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<Ignored>()?.is_some() {}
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
            ignore!(scalars);
            ignore!(text);
            ignore!(sequence);
            ignore!(map);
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
            ignore!(scalars);
            ignore!(sequence);
            ignore!(map);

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

/// CPU in millicores and memory in bytes from one `usage` object.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Usage {
    pub(super) cpu: Option<f64>,
    pub(super) memory: Option<i64>,
}

impl<'de> Deserialize<'de> for Usage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UsageValue;
        impl<'de> Visitor<'de> for UsageValue {
            type Value = Usage;
            ignore!(scalars);
            ignore!(text);
            ignore!(sequence);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                // A repeated key replaces the earlier value, as in a JSON object.
                let mut usage = Usage::default();
                while let Some(Text(key)) = map.next_key::<Text<'de>>()? {
                    match key.as_ref() {
                        "cpu" => {
                            let text = map.next_value::<LenientText<'de>>()?.0;
                            usage.cpu = text.as_deref().and_then(parse_cpu_millicores);
                        }
                        "memory" => {
                            let text = map.next_value::<LenientText<'de>>()?.0;
                            usage.memory = text.as_deref().and_then(parse_memory_bytes);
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

/// The `usage` of one container.
#[derive(Default)]
struct Container(Usage);

impl<'de> Deserialize<'de> for Container {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContainerValue;
        impl<'de> Visitor<'de> for ContainerValue {
            type Value = Container;
            ignore!(scalars);
            ignore!(text);
            ignore!(sequence);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut container = Container::default();
                while let Some(Text(key)) = map.next_key::<Text<'de>>()? {
                    if key.as_ref() == "usage" {
                        container.0 = map.next_value()?;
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

/// The summed usage of a `containers` array. A total that overflows is missing,
/// and stays missing.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ContainerTotals(pub(super) Usage);

impl<'de> Deserialize<'de> for ContainerTotals {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContainersValue;
        impl<'de> Visitor<'de> for ContainersValue {
            type Value = ContainerTotals;
            ignore!(scalars);
            ignore!(text);
            ignore!(map);

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut cpu = Some(0.0_f64);
                let mut has_cpu = false;
                let mut memory = Some(0_i64);
                let mut has_memory = false;
                while let Some(Container(usage)) = seq.next_element::<Container>()? {
                    if let Some(value) = usage.cpu {
                        cpu = cpu
                            .map(|total| total + value)
                            .filter(|total| total.is_finite());
                        has_cpu = true;
                    }
                    if let Some(value) = usage.memory {
                        memory = memory.and_then(|total| total.checked_add(value));
                        has_memory = true;
                    }
                }
                Ok(ContainerTotals(Usage {
                    cpu: has_cpu.then_some(cpu).flatten(),
                    memory: has_memory.then_some(memory).flatten(),
                }))
            }
        }
        deserializer.deserialize_any(ContainersValue)
    }
}
