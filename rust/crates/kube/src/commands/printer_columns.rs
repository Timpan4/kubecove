//! Reads the columns that one served version of a CRD declares and projects
//! them from the objects of that kind. The kinds catalog leaves them out, so
//! only a list of the kind pays for its definition.

use super::{
    helpers::{k8s_timestamp_to_datetime, resource_age_at},
    list_projection::{LAST_APPLIED, metadata},
    printer_path::{Step, find, parse},
};
use crate::models::{
    PrinterCell, PrinterCells, PrinterColumn, PrinterColumnType, PrinterColumns, PrinterUnavailable,
};
use chrono::{DateTime, SecondsFormat, Utc};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
use kube::api::{DynamicObject, ObjectMeta, TypeMeta};
use serde::{Deserialize, Deserializer, de::MapAccess};
use serde_json::{Map, Value};
use std::{borrow::Cow, fmt, sync::Arc};

pub const MAX_PRINTER_COLUMNS: usize = 12;
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 256;
const MAX_VALUE_CHARS: usize = 256;

/// The columns that rows of one served version carry, and where each reads its value.
#[derive(Debug, PartialEq, Eq)]
pub struct PrinterDefinitions {
    columns: Arc<PrinterColumns>,
    /// One entry per column, `None` for a column that stays empty.
    sources: Vec<Option<Source>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    Metadata(MetadataField),
    Data(Vec<Step>),
}

/// The metadata a list row still has when its columns are read.
#[derive(Debug, PartialEq, Eq)]
enum MetadataField {
    Name,
    Namespace,
    Uid,
    Generation,
    CreationTimestamp,
    DeletionTimestamp,
    Label(String),
    Annotation(String),
}

impl Source {
    fn parse(path: &str) -> Option<Self> {
        let steps = parse(path)?;
        let Step::Field(root) = steps.first()? else {
            return None;
        };
        match root.as_str() {
            "metadata" => MetadataField::from_steps(&steps[1..]).map(Self::Metadata),
            // The table shows the kind already, and rows do not keep these.
            "apiVersion" | "kind" => None,
            _ => Some(Self::Data(steps)),
        }
    }

    fn value<'a>(&self, metadata: &'a ObjectMeta, data: &'a Value) -> Option<Cow<'a, Value>> {
        match self {
            Self::Metadata(field) => field.value(metadata).map(Cow::Owned),
            Self::Data(steps) => find(data, steps).map(Cow::Borrowed),
        }
    }
}

impl MetadataField {
    fn from_steps(steps: &[Step]) -> Option<Self> {
        match steps {
            [Step::Field(field)] => Some(match field.as_str() {
                "name" => Self::Name,
                "namespace" => Self::Namespace,
                "uid" => Self::Uid,
                "generation" => Self::Generation,
                "creationTimestamp" => Self::CreationTimestamp,
                "deletionTimestamp" => Self::DeletionTimestamp,
                _ => return None,
            }),
            [Step::Field(map), Step::Field(key)] => match map.as_str() {
                "labels" => Some(Self::Label(key.clone())),
                // It holds a copy of the whole object, which lists never read.
                "annotations" if key != LAST_APPLIED => Some(Self::Annotation(key.clone())),
                _ => None,
            },
            _ => None,
        }
    }

    fn value(&self, metadata: &ObjectMeta) -> Option<Value> {
        let time = |time: &Option<Time>| {
            let time = k8s_timestamp_to_datetime(&time.as_ref()?.0)?;
            Some(time.to_rfc3339().into())
        };
        match self {
            Self::Name => metadata.name.clone().map(Value::from),
            Self::Namespace => metadata.namespace.clone().map(Value::from),
            Self::Uid => metadata.uid.clone().map(Value::from),
            Self::Generation => metadata.generation.map(Value::from),
            Self::CreationTimestamp => time(&metadata.creation_timestamp),
            Self::DeletionTimestamp => time(&metadata.deletion_timestamp),
            Self::Label(key) => Some(metadata.labels.as_ref()?.get(key)?.clone().into()),
            Self::Annotation(key) => Some(metadata.annotations.as_ref()?.get(key)?.clone().into()),
        }
    }
}

/// A CRD without its schemas, which the decoder skips.
#[derive(Deserialize)]
struct Definition {
    spec: DefinitionSpec,
}

#[derive(Deserialize)]
struct DefinitionSpec {
    versions: Vec<DefinitionVersion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DefinitionVersion {
    name: String,
    #[serde(default)]
    additional_printer_columns: Value,
}

impl PrinterDefinitions {
    /// Stands in for a definition that could not be read, so the rows say why they lack columns.
    pub fn unavailable(reason: PrinterUnavailable) -> Self {
        Self {
            columns: Arc::new(PrinterColumns {
                unavailable: Some(reason),
                ..PrinterColumns::default()
            }),
            sources: Vec::new(),
        }
    }

    /// Whether rows need more than their usual fields for their cells.
    pub fn reads_values(&self) -> bool {
        !self.sources.is_empty()
    }

    /// The columns `version` declares in the CRD `text`, or `None` when it
    /// declares none that a table can add.
    pub fn from_crd(text: &str, version: &str) -> serde_json::Result<Option<Self>> {
        let definition: Definition = serde_json::from_str(text)?;
        let declared = definition
            .spec
            .versions
            .into_iter()
            .find(|candidate| candidate.name == version)
            .map(|version| version.additional_printer_columns);

        Ok(declared
            .as_ref()
            .and_then(Value::as_array)
            .and_then(|declared| Self::from_declared(declared)))
    }

    fn from_declared(declared: &[Value]) -> Option<Self> {
        let mut columns = PrinterColumns::default();
        let mut sources = Vec::new();
        for column in declared {
            let text = |key: &str| column.get(key).and_then(Value::as_str);
            let name = text("name").unwrap_or_default().trim();
            // Columns with a priority are for wide output only.
            let is_wide_only = column
                .get("priority")
                .and_then(Value::as_i64)
                .is_some_and(|priority| priority > 0);
            let name = shortened(name, MAX_NAME_CHARS).0;
            // Views find a column by its name, so a repeated one cannot be told apart.
            if name.is_empty() || is_wide_only || columns.items.iter().any(|own| own.name == name) {
                continue;
            }

            let column_type = text("type").and_then(column_type);
            let source = text("jsonPath").and_then(Source::parse);
            let is_age = column_type == Some(PrinterColumnType::Date)
                && source == Some(Source::Metadata(MetadataField::CreationTimestamp));
            if is_age {
                continue; // Every table has this one as Age.
            }
            if columns.items.len() == MAX_PRINTER_COLUMNS {
                columns.omitted += 1;
                continue;
            }

            let is_password = text("format") == Some("password");
            let source = source.filter(|_| column_type.is_some() && !is_password);
            columns.items.push(PrinterColumn {
                name,
                column_type: column_type.unwrap_or_default(),
                description: text("description")
                    .map(|text| shortened(text.trim(), MAX_DESCRIPTION_CHARS).0)
                    .filter(|text| !text.is_empty()),
                unavailable: source.is_none(),
            });
            sources.push(source);
        }

        (!columns.items.is_empty()).then(|| Self {
            columns: Arc::new(columns),
            sources,
        })
    }

    /// The cells of one object, whose `data` holds its fields beside the metadata.
    pub fn cells(&self, metadata: &ObjectMeta, data: &Value, now: DateTime<Utc>) -> PrinterCells {
        let cells = self
            .columns
            .items
            .iter()
            .zip(&self.sources)
            .map(|(column, source)| {
                let value = source.as_ref()?.value(metadata, data)?;
                cell(column.column_type, &value, now)
            })
            .collect();

        PrinterCells {
            columns: Arc::clone(&self.columns),
            cells,
        }
    }
}

fn column_type(name: &str) -> Option<PrinterColumnType> {
    Some(match name {
        "integer" => PrinterColumnType::Integer,
        "number" => PrinterColumnType::Number,
        "string" => PrinterColumnType::String,
        "boolean" => PrinterColumnType::Boolean,
        "date" => PrinterColumnType::Date,
        _ => return None,
    })
}

/// `None` for an object, an array or a value of another type than the column's.
pub fn cell(
    column_type: PrinterColumnType,
    value: &Value,
    now: DateTime<Utc>,
) -> Option<PrinterCell> {
    let (text, time) = match (column_type, value) {
        (PrinterColumnType::String, Value::String(text)) => (text.clone(), None),
        (PrinterColumnType::String | PrinterColumnType::Boolean, Value::Bool(value)) => {
            (value.to_string(), None)
        }
        (PrinterColumnType::String | PrinterColumnType::Number, Value::Number(number)) => {
            (number_text(number, false), None)
        }
        (PrinterColumnType::Integer, Value::Number(number)) => (number_text(number, true), None),
        (PrinterColumnType::Date, Value::String(text)) => {
            let time = DateTime::parse_from_rfc3339(text).ok()?.to_utc();
            let relative = if time > now {
                format!("in {}", resource_age_at(now, time))
            } else {
                resource_age_at(time, now)
            };
            (
                relative,
                Some(time.to_rfc3339_opts(SecondsFormat::Secs, true)),
            )
        }
        _ => return None,
    };
    let (text, truncated) = shortened(&text, MAX_VALUE_CHARS);

    Some(PrinterCell {
        text,
        time,
        truncated,
    })
}

/// A whole number has no fraction, as the API server prints `1.0`.
fn number_text(number: &serde_json::Number, whole: bool) -> String {
    match number.as_f64().filter(|_| number.is_f64()) {
        Some(value) if whole => value.trunc().to_string(),
        Some(value) => value.to_string(),
        None => number.to_string(),
    }
}

/// The first `limit` characters on one line, and whether that left any out.
fn shortened(text: &str, limit: usize) -> (String, bool) {
    let mut characters = text.chars().map(|character| {
        if character.is_control() {
            ' '
        } else {
            character
        }
    });
    let mut short: String = characters.by_ref().take(limit).collect();
    let truncated = characters.next().is_some();
    if truncated {
        short.push('…');
    }
    (short, truncated)
}

/// A listed custom resource with the fields its columns may read. Without
/// declared columns a list decodes the smaller `DynamicRow` instead.
#[derive(Clone)]
pub struct PrinterRow(DynamicObject);

impl From<PrinterRow> for DynamicObject {
    fn from(row: PrinterRow) -> Self {
        row.0
    }
}

impl<'de> Deserialize<'de> for PrinterRow {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Metadata(ObjectMeta);
        impl<'de> Deserialize<'de> for Metadata {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                metadata(deserializer).map(Self)
            }
        }

        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = PrinterRow;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a custom resource")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<PrinterRow, M::Error> {
                let (mut api_version, mut kind) = (None::<String>, None::<String>);
                let mut metadata = ObjectMeta::default();
                let mut data = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "apiVersion" => api_version = map.next_value()?,
                        "kind" => kind = map.next_value()?,
                        "metadata" => metadata = map.next_value::<Metadata>()?.0,
                        _ => {
                            data.insert(key, map.next_value()?);
                        }
                    }
                }
                Ok(PrinterRow(DynamicObject {
                    types: api_version
                        .zip(kind)
                        .map(|(api_version, kind)| TypeMeta { api_version, kind }),
                    metadata,
                    data: Value::Object(data),
                }))
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

#[cfg(test)]
#[path = "printer_columns_tests.rs"]
mod tests;
