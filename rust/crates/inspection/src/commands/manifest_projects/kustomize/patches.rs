//! `patches` and its two older forms, `patchesStrategicMerge` and `patchesJson6902`.

use super::super::project::ProjectFiles;
use super::config::{Kustomization, PatchArgs, PatchOptions};
use super::field_path::Problem;
use super::files::load_file;
use super::json_patch::{Operation, apply as apply_operations, parse as parse_operations};
use super::merge::Merger;
use super::merge_keys::MergeKeys;
use super::objects::{ObjectProblem, expand, parse_objects};
use super::report::{Halt, Location, Report};
use super::resource::{Resource, read_octal_modes};
use super::selector::CompiledSelector;
use super::yaml::{parse_documents, size};
use crate::commands::helpers::YamlBudget;
use crate::models::{ManifestDiagnosticCode as Code, ManifestDiagnosticSeverity as Severity};
use serde_json::Value;

/// What one entry holds.
enum Patch {
    Strategic(Vec<Value>),
    Json(Vec<Operation>),
}

pub(super) struct Patcher<'a> {
    pub files: &'a ProjectFiles,
    pub kustomization: &'a Kustomization<'a>,
    pub report: &'a mut Report,
}

impl<'a> Patcher<'a> {
    pub(super) fn strategic_merge_patches(
        &mut self,
        resources: &mut Vec<Resource>,
    ) -> Result<(), Halt> {
        let entries = self
            .kustomization
            .list::<String>("patchesStrategicMerge", self.report);
        for (location, entry) in entries {
            // An entry is a patch or the path of one.
            let objects = match parse_objects(&entry, &mut self.report.budget.yaml) {
                Ok(objects) if !objects.is_empty() => Ok(objects),
                Err(problem) if entry.contains('\n') || problem.code == Code::LimitExceeded => {
                    Err(problem)
                }
                _ => {
                    let Some(text) = self.read(&entry, &location)? else {
                        continue;
                    };
                    parse_objects(text, &mut self.report.budget.yaml)
                }
            };
            match objects {
                Ok(objects) => {
                    let patches = objects.into_iter().map(|object| object.value).collect();
                    self.merge_by_identity(resources, patches, PatchOptions::default(), &location)?;
                }
                Err(problem) => self.unreadable(problem, &location),
            }
        }
        Ok(())
    }

    pub(super) fn patches(&mut self, resources: &mut Vec<Resource>) -> Result<(), Halt> {
        let entries = self.kustomization.list::<PatchArgs>("patches", self.report);
        for (location, args) in entries {
            let Some((patch, bytes)) = self.load(&args, &location)? else {
                continue;
            };
            match (patch, &args.target) {
                (Patch::Strategic(patches), None) => {
                    self.merge_by_identity(resources, patches, args.options, &location)?;
                }
                (Patch::Strategic(patches), Some(_)) => {
                    let [patch] = patches.as_slice() else {
                        self.report.error(
                            Code::InvalidKustomization,
                            "A patch with a target must hold exactly one document.",
                            &location,
                        );
                        continue;
                    };
                    let selected = self.select(resources, &args, &location)?;
                    self.merge_into(resources, &selected, patch, args.options, true, &location)?;
                }
                (Patch::Json(operations), Some(_)) => {
                    let selected = self.select(resources, &args, &location)?;
                    for index in selected {
                        resources[index].remember_identity();
                        self.apply_json(&mut resources[index], &operations, bytes, &location)?;
                    }
                }
                (Patch::Json(_), None) => self.report.error(
                    Code::InvalidKustomization,
                    "A JSON patch needs a target.",
                    &location,
                ),
            }
        }
        Ok(())
    }

    pub(super) fn json_patches(&mut self, resources: &mut [Resource]) -> Result<(), Halt> {
        let entries = self
            .kustomization
            .list::<PatchArgs>("patchesJson6902", self.report);
        for (location, args) in entries {
            if args
                .target
                .as_ref()
                .is_none_or(|target| target.name.is_empty())
            {
                self.report.error(
                    Code::InvalidKustomization,
                    "This patch needs a target with a name.",
                    &location,
                );
                continue;
            }
            match self.load(&args, &location)? {
                None => {}
                Some((Patch::Json(operations), bytes)) if !operations.is_empty() => {
                    for index in self.select(resources, &args, &location)? {
                        self.apply_json(&mut resources[index], &operations, bytes, &location)?;
                    }
                }
                Some(_) => self.report.error(
                    Code::InvalidKustomization,
                    "This patch must be a list of JSON patch operations.",
                    &location,
                ),
            }
        }
        Ok(())
    }

    /// The text of a patch file. `None` when it was reported.
    fn read(&mut self, path: &str, location: &Location) -> Result<Option<&'a str>, Halt> {
        match load_file(self.files, &self.kustomization.dir, path) {
            Ok((_, text)) => {
                self.report.charge(text.len(), location)?;
                Ok(Some(text))
            }
            Err(problem) => {
                self.report
                    .error(problem.code(), problem.message(), location);
                Ok(None)
            }
        }
    }

    fn unreadable(&mut self, problem: ObjectProblem, location: &Location) {
        let message = match problem.code {
            Code::YamlError => "The patch is not valid YAML.",
            _ => problem.message,
        };
        self.report.error(problem.code, message, location);
    }

    /// The patch and its size. `None` when it was reported.
    fn load(
        &mut self,
        args: &PatchArgs,
        location: &Location,
    ) -> Result<Option<(Patch, usize)>, Halt> {
        let inline = args.patch.trim();
        let text = match (inline.is_empty(), args.path.is_empty()) {
            (false, true) => inline,
            (true, false) => match self.read(&args.path, location)? {
                Some(text) => text,
                None => return Ok(None),
            },
            _ => {
                self.report.error(
                    Code::InvalidKustomization,
                    "A patch needs either a path or an inline patch.",
                    location,
                );
                return Ok(None);
            }
        };
        let bytes = text.len();
        match parse_patch(text, &mut self.report.budget.yaml) {
            Ok(patch) => Ok(Some((patch, bytes))),
            Err(problem) => {
                self.unreadable(problem, location);
                Ok(None)
            }
        }
    }

    /// The places of the objects that the target of `args` selects.
    fn select(
        &mut self,
        resources: &[Resource],
        args: &PatchArgs,
        location: &Location,
    ) -> Result<Vec<usize>, Halt> {
        let Some(selector) = args.target.as_ref().and_then(CompiledSelector::new) else {
            self.report.error(
                Code::InvalidKustomization,
                "The target of the patch has an invalid pattern.",
                location,
            );
            return Ok(Vec::new());
        };
        self.report.charge(resources.len() * 64, location)?;
        let selected: Vec<_> = resources
            .iter()
            .enumerate()
            .filter(|(_, resource)| selector.selects_patch_target(resource))
            .map(|(index, _)| index)
            .collect();
        if selected.is_empty() {
            self.report.add(
                Severity::Info,
                Code::PatchFailed,
                "The target of the patch matches no object, so it changes nothing.",
                location,
                None,
            );
        }
        Ok(selected)
    }

    /// Each patch names the one object it changes.
    fn merge_by_identity(
        &mut self,
        resources: &mut Vec<Resource>,
        patches: Vec<Value>,
        options: PatchOptions,
        location: &Location,
    ) -> Result<(), Halt> {
        for patch in patches {
            self.report.charge(resources.len() * 64, location)?;
            let patch = Resource::new(patch, location.origin.clone());
            let wanted = patch.current();
            let matching: Vec<_> = resources
                .iter()
                .enumerate()
                .filter(|(_, resource)| resource.any_identity(|identity| identity.same_as(&wanted)))
                .map(|(index, _)| index)
                .collect();
            let message = match matching.len() {
                1 => {
                    self.merge_into(resources, &matching, &patch.value, options, false, location)?;
                    continue;
                }
                0 => "The patch names an object that is not in the resources.",
                _ => "The patch names an object that is in the resources more than once.",
            };
            self.report
                .object_error(Code::PatchFailed, message, location, patch.reference());
        }
        Ok(())
    }

    fn merge_into(
        &mut self,
        resources: &mut Vec<Resource>,
        selected: &[usize],
        patch: &Value,
        options: PatchOptions,
        has_target: bool,
        location: &Location,
    ) -> Result<(), Halt> {
        let patch_bytes = size(patch);
        let mut deleted = Vec::new();
        for &index in selected {
            let resource = &mut resources[index];
            self.report
                .charge(size(&resource.value) + patch_bytes, location)?;
            let mut patch = patch.clone();
            read_octal_modes(&mut patch);
            if has_target && let Value::Object(fields) = &mut patch {
                let api_version = Value::String(resource.api_version().to_owned());
                fields.insert("apiVersion".to_owned(), api_version);
            }
            match merge(resource, patch, options) {
                Ok(Outcome::Changed {
                    used_kubectl_directive,
                }) => {
                    if used_kubectl_directive {
                        self.report.add(
                            Severity::Warning,
                            Code::UnsupportedKustomizeFeature,
                            "KubeCove follows the $retainKeys or $setElementOrder directive. \
                             kustomize build leaves it in the object.",
                            location,
                            Some(resource.reference()),
                        );
                    }
                    if has_directive(&resource.value) {
                        self.report.object_error(
                            Code::PatchFailed,
                            "The patch leaves a $patch directive in the object, because kustomize \
                             cannot merge that field by key.",
                            location,
                            resource.reference(),
                        );
                    }
                }
                Ok(Outcome::Deleted) => deleted.push(index),
                Err(message) => self.report.object_error(
                    Code::PatchFailed,
                    message,
                    location,
                    resource.reference(),
                ),
            }
        }
        for index in deleted.into_iter().rev() {
            resources.remove(index);
        }
        Ok(())
    }

    /// Leaves the object alone when the patch does not fit.
    fn apply_json(
        &mut self,
        resource: &mut Resource,
        operations: &[Operation],
        patch_bytes: usize,
        location: &Location,
    ) -> Result<(), Halt> {
        self.report
            .charge(size(&resource.value) + patch_bytes, location)?;
        let mut changed = resource.value.clone();
        let result = apply_operations(&mut changed, operations, resource.is_secret())
            .and_then(|()| require_identity(&changed));
        self.report.charge(size(&changed), location)?;
        match result {
            Ok(()) => {
                read_octal_modes(&mut changed);
                resource.value = changed;
            }
            Err(message) => {
                self.report.object_error(
                    Code::PatchFailed,
                    message,
                    location,
                    resource.reference(),
                );
            }
        }
        Ok(())
    }
}

fn parse_patch(text: &str, budget: &mut YamlBudget) -> Result<Patch, ObjectProblem> {
    let problem = |message| ObjectProblem {
        code: Code::InvalidKustomization,
        line: 1,
        message,
    };
    if text.starts_with('[') {
        let value: Value = serde_json::from_str(text)
            .map_err(|_| problem("A patch that starts with [ must be valid JSON."))?;
        return parse_operations(&value).map(Patch::Json).map_err(problem);
    }
    let documents = parse_documents(text, budget)?;
    if let Some(first) = documents.first()
        && first.value.is_array()
    {
        if documents.len() > 1 {
            return Err(problem("A JSON patch must be a single document."));
        }
        return parse_operations(&first.value)
            .map(Patch::Json)
            .map_err(problem);
    }
    let objects = expand(documents)?;
    if objects.is_empty() {
        return Err(problem("The patch is empty."));
    }
    let patches = objects.into_iter().map(|object| object.value).collect();
    Ok(Patch::Strategic(patches))
}

enum Outcome {
    Changed { used_kubectl_directive: bool },
    Deleted,
}

fn merge(resource: &mut Resource, patch: Value, options: PatchOptions) -> Result<Outcome, Problem> {
    let kind = resource.kind().to_owned();
    let name = resource.name().to_owned();
    let namespace = resource.namespace().to_owned();
    let mut strategic = Merger::new(MergeKeys::new(resource.api_version(), &kind));
    let merged = strategic.apply(resource.value.clone(), patch)?;
    let Some(merged) = merged.filter(|value| value.as_object().is_some_and(|map| !map.is_empty()))
    else {
        return Ok(Outcome::Deleted);
    };
    if options.allow_name_change || options.allow_kind_change {
        require_identity(&merged)?;
        resource.remember_identity();
    }
    let used_kubectl_directive = strategic.used_kubectl_directive;
    resource.value = merged;
    if !options.allow_kind_change
        && let Value::Object(fields) = &mut resource.value
    {
        fields.insert("kind".to_owned(), Value::String(kind));
    }
    if !options.allow_name_change {
        resource.set_name(&name);
    }
    resource.set_namespace(&namespace);
    Ok(Outcome::Changed {
        used_kubectl_directive,
    })
}

fn require_identity(value: &Value) -> Result<(), Problem> {
    let has = |pointer| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
    };
    if has("/kind") && has("/metadata/name") {
        Ok(())
    } else {
        Err("The patch would leave the object without a kind or a name.")
    }
}

fn has_directive(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_directive),
        Value::Object(fields) => {
            fields.contains_key("$patch") || fields.values().any(has_directive)
        }
        _ => false,
    }
}
