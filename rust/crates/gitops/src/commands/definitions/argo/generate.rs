//! The Applications an `ApplicationSet` generates. Static list generators and matrices of them are
//! evaluated here. Everything else needs an Argo CD server, which is asked only when the user
//! chose a connection. Checked against the Argo CD v3.4 source.
use super::super::Server;
use super::super::draft::clean;
use super::super::size::{Budget, Exceeded};
use crate::commands::argo::transport::api_post_read;
use crate::commands::delivery::argo::report::items;
use crate::models::{
    AppError, AppErrorKind, DefinitionEvaluator, DefinitionGeneration, DefinitionPartial,
    DefinitionPartialKind, PlanObjectRef,
};
use kube::api::DynamicObject;
use kubecove_kube::commands::address_secrets::hide_in_error;
use serde_json::{Map, Value, json};

/// Argo CD's finalizer, which deletes what an Application delivered.
pub(super) const RESOURCES_FINALIZER: &str = "resources-finalizer.argocd.argoproj.io";
const MAX_CHILDREN: usize = 500;
/// Memory for the parameters and Applications of one `ApplicationSet`. A real set stays far below.
const MAX_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct Generated {
    pub(super) generation: DefinitionGeneration,
    /// `None` when the Applications are not known.
    pub(super) children: Option<Vec<Value>>,
    pub(super) partial: Option<DefinitionPartial>,
    /// Why Argo CD would refuse the template.
    pub(super) error: Option<String>,
}

type Params = Map<String, Value>;

#[derive(Clone, Copy)]
struct Syntax {
    go: bool,
    /// `missingkey=error` in `goTemplateOptions`.
    missing_is_error: bool,
}

#[derive(Debug)]
enum Refusal {
    /// Only Argo CD can evaluate it.
    NeedsServer(String),
    Invalid(String),
}

impl From<Exceeded> for Refusal {
    fn from(_: Exceeded) -> Self {
        Self::NeedsServer("An ApplicationSet that is too large for KubeCove to evaluate".into())
    }
}

/// Asked before the Applications or their parameters are built.
fn at_most_max_children(count: Option<usize>) -> Result<(), Refusal> {
    if count.is_some_and(|count| count <= MAX_CHILDREN) {
        return Ok(());
    }
    Err(Refusal::NeedsServer(format!(
        "An ApplicationSet with more than {MAX_CHILDREN} Applications"
    )))
}

pub(super) async fn generate(
    set: &DynamicObject,
    reference: &PlanObjectRef,
    server: Option<&Server>,
) -> Result<Generated, AppError> {
    let known = |evaluator, message: &str, children| Generated {
        generation: DefinitionGeneration {
            evaluator,
            message: message.into(),
        },
        children: Some(children),
        partial: None,
        error: None,
    };
    let why = match local(set) {
        Ok(children) => {
            let message = "KubeCove evaluated the static list generators.";
            return Ok(known(DefinitionEvaluator::Local, message, children));
        }
        Err(Refusal::Invalid(message)) => {
            return Ok(Generated {
                children: None,
                error: Some(message),
                ..known(
                    DefinitionEvaluator::Local,
                    "The generators or template are invalid.",
                    Vec::new(),
                )
            });
        }
        Err(Refusal::NeedsServer(why)) => why,
    };
    let message = match server {
        None => format!(
            "{why} needs a connected Argo CD server, so the Applications it would generate are not known."
        ),
        Some(server) => match remote(set, server).await {
            Ok(children) => {
                let message = "The connected Argo CD server generated the Applications.";
                return Ok(known(DefinitionEvaluator::ArgoServer, message, children));
            }
            Err(error)
                if matches!(
                    error.kind,
                    AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
                ) =>
            {
                return Err(error);
            }
            Err(error) => format!(
                "The connected Argo CD server did not generate the Applications: {}",
                hide_in_error(&reference.api_version, &reference.kind, error.message)
            ),
        },
    };
    Ok(Generated {
        generation: DefinitionGeneration {
            evaluator: DefinitionEvaluator::NeedsServer,
            message: message.clone(),
        },
        children: None,
        partial: Some(DefinitionPartial {
            kind: DefinitionPartialKind::NeedsServer,
            message,
            object: Some(reference.clone()),
        }),
        error: None,
    })
}

/// Argo CD renders the draft and stores nothing.
async fn remote(set: &DynamicObject, server: &Server) -> Result<Vec<Value>, AppError> {
    let connection = server.connection()?;
    let payload = json!({ "applicationSet": clean(set)? });
    let answer = api_post_read(&connection, "/api/v1/applicationsets/generate", payload).await?;
    // An empty result leaves the field out, but an answer without an object is no result.
    if !answer.is_object() {
        return Err(AppError::new(
            "invalid Argo CD response",
            AppErrorKind::ArgoApi,
        ));
    }
    Ok(items(&answer, "/applications").to_vec())
}

fn local(set: &DynamicObject) -> Result<Vec<Value>, Refusal> {
    let spec = set.data.get("spec").unwrap_or(&Value::Null);
    let syntax = Syntax {
        go: spec.get("goTemplate") == Some(&Value::Bool(true)),
        missing_is_error: items(spec, "/goTemplateOptions")
            .iter()
            .any(|option| option == "missingkey=error"),
    };
    if spec
        .get("templatePatch")
        .and_then(Value::as_str)
        .is_some_and(|patch| !patch.trim().is_empty())
    {
        return Err(Refusal::NeedsServer("The templatePatch".into()));
    }
    let template = spec
        .get("template")
        .filter(|template| template.is_object())
        .ok_or_else(|| Refusal::Invalid("spec.template is required.".into()))?;
    let generators = items(spec, "/generators");
    if generators.is_empty() {
        return Err(Refusal::Invalid("spec.generators is empty.".into()));
    }
    let keep = spec.pointer("/syncPolicy/preserveResourcesOnDeletion") == Some(&Value::Bool(true));
    let mut children: Vec<Value> = Vec::new();
    let mut budget = Budget::new(MAX_BYTES);
    for generator in generators {
        let elements = elements(generator, syntax.go, 0, &mut budget)?;
        at_most_max_children(children.len().checked_add(elements.len()))?;
        for params in elements {
            let mut child = render(template, &params, syntax, &mut budget)?;
            // Argo CD returns the template as it is for an element without parameters.
            complete(&mut child, set, keep || params.is_empty());
            let name = child["metadata"]["name"].as_str().unwrap_or_default();
            if !is_name(name) {
                return Err(Refusal::Invalid(format!(
                    "The template gives an Application the invalid name \"{name}\"."
                )));
            }
            if children
                .iter()
                .any(|other| other["metadata"]["name"] == name)
            {
                return Err(Refusal::Invalid(format!(
                    "The generators produce the Application {name} twice."
                )));
            }
            children.push(child);
        }
    }
    Ok(children)
}

/// What the controller adds to every rendered template.
fn complete(child: &mut Value, set: &DynamicObject, keep_resources: bool) {
    child["apiVersion"] = json!("argoproj.io/v1alpha1");
    child["kind"] = json!("Application");
    child["metadata"]["namespace"] = json!(set.metadata.namespace);
    let unset = items(child, "/metadata/finalizers").is_empty();
    if unset && !keep_resources {
        child["metadata"]["finalizers"] = json!([RESOURCES_FINALIZER]);
    }
}

/// `depth` counts the matrices around the generator.
fn elements(
    generator: &Value,
    go: bool,
    depth: usize,
    budget: &mut Budget,
) -> Result<Vec<Params>, Refusal> {
    let kinds: Vec<(&String, &Value)> = generator
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, value)| !value.is_null())
        .collect();
    let [(kind, value)] = kinds[..] else {
        let selected = kinds.iter().any(|(kind, _)| kind.as_str() == "selector");
        return Err(if selected {
            Refusal::NeedsServer("A generator with a selector".into())
        } else {
            Refusal::Invalid("Every entry of spec.generators needs one generator.".into())
        });
    };
    // A generator can override parts of the template.
    if value
        .get("template")
        .is_some_and(|template| template != &json!({ "metadata": {}, "spec": {} }))
    {
        return Err(Refusal::NeedsServer(format!(
            "The {kind} generator with its own template"
        )));
    }
    match kind.as_str() {
        "list" => {
            if value
                .get("elementsYaml")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty())
            {
                return Err(Refusal::NeedsServer(
                    "The list generator with elementsYaml".into(),
                ));
            }
            let listed = items(value, "/elements");
            at_most_max_children(Some(listed.len()))?;
            listed
                .iter()
                .map(|element| {
                    budget.value(element)?;
                    parameters(element, go)
                })
                .collect()
        }
        // Argo CD allows one matrix inside another, and nothing deeper.
        "matrix" if depth > 1 => Err(Refusal::NeedsServer(
            "A matrix generator with more than one level of nesting".into(),
        )),
        "matrix" => {
            let [first, second] = items(value, "/generators") else {
                return Err(Refusal::Invalid(
                    "A matrix generator needs exactly two generators.".into(),
                ));
            };
            // The second generator can use what the first produced.
            if second.to_string().contains("{{") {
                return Err(Refusal::NeedsServer(
                    "A matrix whose second generator uses the first".into(),
                ));
            }
            let left = elements(first, go, depth + 1, budget)?;
            let right = elements(second, go, depth + 1, budget)?;
            at_most_max_children(left.len().checked_mul(right.len()))?;
            let mut combined = Vec::with_capacity(left.len() * right.len());
            for left in &left {
                for right in &right {
                    if right.keys().any(|key| left.contains_key(key)) {
                        return Err(Refusal::NeedsServer(
                            "A matrix whose generators set the same parameter".into(),
                        ));
                    }
                    budget.fields(left)?;
                    budget.fields(right)?;
                    let mut params = left.clone();
                    params.extend(right.clone());
                    combined.push(params);
                }
            }
            Ok(combined)
        }
        other => Err(Refusal::NeedsServer(format!("The {other} generator"))),
    }
}

/// Without Go templates every value is text, and `values` is flattened to `values.<key>`.
fn parameters(element: &Value, go: bool) -> Result<Params, Refusal> {
    let Some(element) = element.as_object() else {
        return Err(Refusal::Invalid(
            "Every element of a list generator is a map.".into(),
        ));
    };
    if go {
        return Ok(element.clone());
    }
    let mut params = Params::new();
    let not_text = |key: &str| Refusal::Invalid(format!("The list parameter {key} is not text."));
    for (key, value) in element {
        match value {
            Value::String(_) => {
                params.insert(key.clone(), value.clone());
            }
            Value::Object(values) if key == "values" => {
                for (key, value) in values {
                    if !value.is_string() {
                        return Err(not_text(&format!("values.{key}")));
                    }
                    params.insert(format!("values.{key}"), value.clone());
                }
            }
            _ => return Err(not_text(key)),
        }
    }
    Ok(params)
}

fn is_name(name: &str) -> bool {
    let edge = |character: Option<char>| {
        character
            .is_some_and(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
    };
    name.len() <= 253
        && edge(name.chars().next())
        && edge(name.chars().last())
        && name.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '.')
        })
}

fn render(
    value: &Value,
    params: &Params,
    syntax: Syntax,
    budget: &mut Budget,
) -> Result<Value, Refusal> {
    if params.is_empty() {
        budget.value(value)?;
        return Ok(value.clone());
    }
    budget.node()?;
    Ok(match value {
        Value::String(text) => Value::String(substitute(text, params, syntax, budget)?),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| render(item, params, syntax, budget))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| {
                    budget.node()?;
                    Ok((
                        substitute(key, params, syntax, budget)?,
                        render(item, params, syntax, budget)?,
                    ))
                })
                .collect::<Result<_, Refusal>>()?,
        ),
        other => other.clone(),
    })
}

/// A long parameter can stand in the text many times, so each use counts.
fn substitute(
    text: &str,
    params: &Params,
    syntax: Syntax,
    budget: &mut Budget,
) -> Result<String, Refusal> {
    budget.text(text.len())?;
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        let Some((expression, remainder)) = after.split_once("}}") else {
            if syntax.go {
                return Err(Refusal::Invalid(
                    "The template has a {{ without its }}.".into(),
                ));
            }
            break;
        };
        result.push_str(before);
        let name = expression.trim();
        if syntax.go {
            match go_field(name, params)? {
                Some(value) => {
                    budget.text(value.len())?;
                    result.push_str(&value);
                }
                None if syntax.missing_is_error => {
                    return Err(Refusal::Invalid(format!(
                        "The template uses {name}, which an element does not set."
                    )));
                }
                None => result.push_str("<no value>"),
            }
        } else if let Some(value) = params.get(name).and_then(Value::as_str) {
            budget.text(value.len())?;
            result.push_str(value);
        } else {
            // Argo CD leaves an unknown parameter as it is written.
            result.push_str("{{");
            result.push_str(expression);
            result.push_str("}}");
        }
        rest = remainder;
    }
    result.push_str(rest);
    Ok(result)
}

/// A plain field such as `.tenant.name`. Functions, pipes and trim markers are Argo CD's to run.
fn go_field(name: &str, params: &Params) -> Result<Option<String>, Refusal> {
    let needs_server = || Refusal::NeedsServer(format!("The template expression {{{{{name}}}}}"));
    let path = name.strip_prefix('.').ok_or_else(needs_server)?;
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
    };
    if !path.split('.').all(plain) {
        return Err(needs_server());
    }
    let mut parts = path.split('.');
    let first = parts.next().and_then(|key| params.get(key));
    let value = parts.fold(first, |value, key| value?.get(key));
    match value {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Bool(value)) => Ok(Some(value.to_string())),
        // Go prints a large number in another form.
        Some(Value::Number(number))
            if number.as_i64().is_some_and(|value| value.abs() < 1_000_000) =>
        {
            Ok(Some(number.to_string()))
        }
        Some(_) => Err(needs_server()),
    }
}
