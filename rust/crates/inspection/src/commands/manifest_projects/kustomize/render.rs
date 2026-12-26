//! Walks the kustomizations and applies their fields in the order of kustomize.

use super::super::project::{ProjectFiles, Rendered, RenderedObject};
use super::config::{
    FILE_NAMES, GeneratorArgs, GeneratorOptions, ImageArgs, Kustomization, LabelArgs, ReplicaArgs,
    SortOptions, Strings,
};
use super::field_path::Problem;
use super::files::{
    PathProblem, Target, is_within, kustomization_files, load_directory, load_resource,
};
use super::generators::{GeneratorKind, GeneratorProblem, generate, merge_data, name_hash};
use super::objects::parse_objects;
use super::order::sort;
use super::patches::Patcher;
use super::references::update_references;
use super::replacements;
use super::report::{Budget, Halt, Location, Report};
use super::resource::{Behavior, Resource, read_octal_modes};
use super::transform::{
    ImageChange, add_name_prefix, add_name_suffix, set_common_annotations, set_common_labels,
    set_labels, set_namespace, set_replicas,
};
use super::yaml::size;
use crate::models::{
    ManifestDiagnosticCode as Code, ManifestDiagnosticSeverity as Severity, PlanItemOrigin,
};
use std::collections::HashSet;

const MAX_OBJECTS: usize = 2_000;
/// Kustomizations inside each other.
const MAX_NESTING: usize = 32;
/// Kustomizations read in total. The same base counts every time it is used.
const MAX_VISITS: usize = 500;
/// What looking at one object costs from the work budget, on top of what is written to it.
const VISIT_COST: usize = 64;

const LOCAL_CONFIG: &str = "config.kubernetes.io/local-config";

/// Renders the kustomization in the directory `entry`, which is empty for the project root.
///
/// The result is partial when it has an error. Every Secret value is withheld, and each Secret
/// gets a warning. After a limit there are no objects at all. Renders can share `budget`.
pub fn render(files: &ProjectFiles, entry: &str, budget: &mut Budget) -> Rendered {
    let mut renderer = Renderer {
        files,
        report: Report::new(std::mem::take(budget)),
        open: Vec::new(),
        visits: 0,
        sort_options: None,
    };
    let mut objects = renderer.render(entry).unwrap_or_default();
    let report = renderer.report;
    if report.budget.yaml.is_exceeded() {
        objects.clear();
    }
    *budget = report.budget;
    Rendered {
        objects,
        diagnostics: report.diagnostics,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// What the user asked for. Kustomize accepts either kind here.
    Root,
    Base,
    Component,
}

struct Renderer<'a> {
    files: &'a ProjectFiles,
    report: Report,
    /// The directories of the kustomizations that are being read, outermost first.
    open: Vec<String>,
    visits: usize,
    /// Only the root kustomization decides the order.
    sort_options: Option<(Location, SortOptions)>,
}

impl<'a> Renderer<'a> {
    fn render(&mut self, entry: &str) -> Result<Vec<RenderedObject>, Halt> {
        let place = Location {
            origin: PlanItemOrigin {
                path: entry.to_owned(),
                line: None,
            },
            field_path: None,
        };
        let mut resources = Vec::new();
        self.accumulate(entry, &mut resources, Role::Root, &place)?;
        self.finish(resources)
    }

    /// Adds the objects of the kustomization in `dir` to `resources`. A component also changes
    /// the objects that are already there.
    fn accumulate(
        &mut self,
        dir: &str,
        resources: &mut Vec<Resource>,
        role: Role,
        reference: &Location,
    ) -> Result<(), Halt> {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err(self.report.halt(
                "The kustomization includes more than 500 other kustomizations.",
                reference,
            ));
        }
        if self.open.len() == MAX_NESTING {
            return Err(self.report.halt(
                "The kustomizations are nested more than 32 levels deep.",
                reference,
            ));
        }
        let names = kustomization_files(self.files, dir);
        let [file] = names.as_slice() else {
            let message = if names.is_empty() {
                PathProblem::NotAKustomization.message()
            } else {
                "The directory has more than one kustomization file."
            };
            self.report
                .error(Code::InvalidKustomization, message, reference);
            return Ok(());
        };
        let text = self.files.get(file).unwrap_or_default();
        self.report.charge(text.len(), reference)?;
        let Some(kustomization) = Kustomization::parse(dir, file, text, &mut self.report) else {
            return Ok(());
        };
        let has_wrong_kind = match role {
            Role::Root => false,
            Role::Base => kustomization.is_component,
            Role::Component => !kustomization.is_component,
        };
        if has_wrong_kind {
            let message = if role == Role::Base {
                "This is a component. List it under components."
            } else {
                "This is not a component. List it under resources."
            };
            self.report
                .error(Code::InvalidKustomization, message, reference);
            return Ok(());
        }

        self.open.push(dir.to_owned());
        self.read_sort_options(&kustomization, role);
        for field in ["resources", "bases"] {
            for (location, path) in kustomization.list::<String>(field, &mut self.report) {
                self.add_resource(dir, &path, resources, &location)?;
            }
        }
        self.run_generators(&kustomization, resources)?;
        for (location, path) in kustomization.list::<String>("components", &mut self.report) {
            match load_directory(self.files, dir, &path) {
                Ok(component) if self.is_open(&component) => self.report_cycle(&location),
                Ok(component) => {
                    self.accumulate(&component, resources, Role::Component, &location)?;
                }
                Err(problem) => self.report_path(problem, &location),
            }
        }
        self.transform(&kustomization, resources)?;
        self.open.pop();
        Ok(())
    }

    fn read_sort_options(&mut self, kustomization: &Kustomization<'_>, role: Role) {
        if !kustomization.has("sortOptions") {
            return;
        }
        let location = kustomization.at("sortOptions");
        if role == Role::Root {
            let options = kustomization.field("sortOptions", &mut self.report);
            self.sort_options = Some((location, options));
        } else {
            self.report.add(
                Severity::Info,
                Code::InvalidKustomization,
                "Kustomize only uses the sortOptions of the kustomization it builds.",
                &location,
                None,
            );
        }
    }

    /// Kustomize refuses a directory that is open or that contains an open one.
    fn is_open(&self, dir: &str) -> bool {
        self.open.iter().any(|open| is_within(open, dir))
    }

    fn report_cycle(&mut self, location: &Location) {
        self.report.error(
            Code::ReferenceCycle,
            "The kustomization includes itself or a directory above it.",
            location,
        );
    }

    fn report_path(&mut self, problem: PathProblem, location: &Location) {
        self.report
            .error(problem.code(), problem.message(), location);
    }

    fn add_resource(
        &mut self,
        dir: &str,
        reference: &str,
        resources: &mut Vec<Resource>,
        location: &Location,
    ) -> Result<(), Halt> {
        match load_resource(self.files, dir, reference) {
            Err(problem) => self.report_path(problem, location),
            Ok(Target::Directory(base)) if self.is_open(&base) => self.report_cycle(location),
            Ok(Target::Directory(base)) => {
                let mut added = Vec::new();
                self.accumulate(&base, &mut added, Role::Base, location)?;
                self.append(resources, added, location)?;
            }
            Ok(Target::File { path, text }) => {
                let name = path.rsplit('/').next().unwrap_or(&path);
                if FILE_NAMES.contains(&name) {
                    self.report.error(
                        Code::InvalidKustomization,
                        "Name the directory of a kustomization, not its file.",
                        location,
                    );
                    return Ok(());
                }
                let added = self.read_objects(&path, text, location)?;
                self.append(resources, added, location)?;
            }
        }
        Ok(())
    }

    fn read_objects(
        &mut self,
        path: &str,
        text: &str,
        location: &Location,
    ) -> Result<Vec<Resource>, Halt> {
        self.report.charge(text.len(), location)?;
        let origin = |line| PlanItemOrigin {
            path: path.to_owned(),
            line: Some(line),
        };
        let objects = match parse_objects(text, &mut self.report.budget.yaml) {
            Ok(objects) => objects,
            Err(problem) => {
                let place = Location {
                    origin: origin(problem.line),
                    field_path: None,
                };
                self.report.error(problem.code, problem.message, &place);
                return Ok(Vec::new());
            }
        };
        let mut resources = Vec::with_capacity(objects.len());
        for mut object in objects {
            // YAML aliases can make an object much larger than its text.
            self.report.charge(size(&object.value), location)?;
            read_octal_modes(&mut object.value);
            resources.push(Resource::new(object.value, origin(object.line)));
        }
        Ok(resources)
    }

    /// Adds objects and leaves out those whose identity is taken.
    fn append(
        &mut self,
        resources: &mut Vec<Resource>,
        added: Vec<Resource>,
        location: &Location,
    ) -> Result<(), Halt> {
        let first_added = resources.len();
        resources.extend(added);
        self.drop_duplicates(resources, first_added, location);
        if resources.len() > MAX_OBJECTS {
            return Err(self.report.halt(
                "The kustomization renders more than 2,000 objects.",
                location,
            ));
        }
        Ok(())
    }

    /// Kustomize refuses two objects with the same identity. The first one stays.
    fn drop_duplicates(
        &mut self,
        resources: &mut Vec<Resource>,
        first_checked: usize,
        location: &Location,
    ) {
        let mut seen = HashSet::with_capacity(resources.len());
        let mut duplicates = Vec::new();
        for (index, resource) in resources.iter().enumerate() {
            let identity = resource.current();
            let is_new = seen.insert((
                identity.api_version,
                identity.kind,
                identity.effective_namespace(),
                identity.name,
            ));
            if !is_new && index >= first_checked {
                duplicates.push(index);
            }
        }
        for index in duplicates.into_iter().rev() {
            let duplicate = resources.remove(index);
            self.report.object_error(
                Code::DuplicateIdentity,
                "The kustomization already has an object with this kind, namespace and name.",
                location,
                duplicate.reference(),
            );
        }
    }

    fn run_generators(
        &mut self,
        kustomization: &Kustomization<'_>,
        resources: &mut Vec<Resource>,
    ) -> Result<(), Halt> {
        let shared: GeneratorOptions = kustomization.field("generatorOptions", &mut self.report);
        for (field, kind) in [
            ("configMapGenerator", GeneratorKind::ConfigMap),
            ("secretGenerator", GeneratorKind::Secret),
        ] {
            for (location, args) in kustomization.list::<GeneratorArgs>(field, &mut self.report) {
                let generated = generate(
                    self.files,
                    &kustomization.dir,
                    kind,
                    args,
                    &shared,
                    location.origin.clone(),
                );
                match generated {
                    Ok((resource, bytes)) => {
                        // The text, its base64 form and the copy that is hashed.
                        self.report.charge(bytes * 3 + VISIT_COST, &location)?;
                        self.absorb(resources, resource, &location)?;
                    }
                    Err(GeneratorProblem::Path(problem)) => self.report_path(problem, &location),
                    Err(GeneratorProblem::Invalid(message)) => {
                        self.report
                            .error(Code::InvalidKustomization, message, &location);
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds a generated object, or merges it into or puts it in place of an existing one.
    fn absorb(
        &mut self,
        resources: &mut Vec<Resource>,
        mut generated: Resource,
        location: &Location,
    ) -> Result<(), Halt> {
        self.report.charge(resources.len() * VISIT_COST, location)?;
        let wanted = generated.current();
        let matching: Vec<_> = resources
            .iter()
            .enumerate()
            .filter(|(_, resource)| resource.any_identity(|identity| identity.same_as(&wanted)))
            .map(|(index, _)| index)
            .collect();
        let message = match (matching.as_slice(), generated.behavior) {
            ([], Behavior::Create) => {
                return self.append(resources, vec![generated], location);
            }
            ([], Behavior::Merge | Behavior::Replace) => {
                "There is no object that this generator could merge into or replace."
            }
            ([_], Behavior::Create) => {
                "The object already exists. The generator needs the behavior merge or replace."
            }
            ([index], behavior) => {
                let old = &mut resources[*index];
                self.report.charge(size(&old.value), location)?;
                if behavior == Behavior::Merge {
                    merge_data(&mut generated, old);
                    generated.origin = old.origin.clone();
                }
                generated.inherit(old.clone());
                *old = generated;
                return Ok(());
            }
            _ => "Several objects fit this generator.",
        };
        self.report
            .object_error(Code::PatchFailed, message, location, generated.reference());
        Ok(())
    }

    fn transform(
        &mut self,
        kustomization: &Kustomization<'a>,
        resources: &mut Vec<Resource>,
    ) -> Result<(), Halt> {
        let mut patcher = Patcher {
            files: self.files,
            kustomization,
            report: &mut self.report,
        };
        patcher.strategic_merge_patches(resources)?;
        patcher.patches(resources)?;

        let namespace: String = kustomization.field("namespace", &mut self.report);
        if !namespace.is_empty() {
            let location = kustomization.at("namespace");
            self.each(resources, &location, namespace.len(), |resource| {
                set_namespace(resource, &namespace)
            })?;
        }
        let prefix: String = kustomization.field("namePrefix", &mut self.report);
        self.each(
            resources,
            &kustomization.at("namePrefix"),
            prefix.len(),
            |resource| {
                add_name_prefix(resource, &prefix);
                Ok(())
            },
        )?;
        let suffix: String = kustomization.field("nameSuffix", &mut self.report);
        self.each(
            resources,
            &kustomization.at("nameSuffix"),
            suffix.len(),
            |resource| {
                add_name_suffix(resource, &suffix);
                Ok(())
            },
        )?;
        self.set_metadata(kustomization, resources)?;

        Patcher {
            files: self.files,
            kustomization,
            report: &mut self.report,
        }
        .json_patches(resources)?;
        self.set_replicas_and_images(kustomization, resources)?;
        for (location, args) in replacements::load(self.files, kustomization, &mut self.report) {
            replacements::apply(resources, &args, &location, &mut self.report)?;
        }
        // Several fields can give two objects the same name.
        self.drop_duplicates(resources, 0, &kustomization.top());
        Ok(())
    }

    fn set_metadata(
        &mut self,
        kustomization: &Kustomization<'_>,
        resources: &mut [Resource],
    ) -> Result<(), Halt> {
        // A label can go to several places in one object.
        const LABEL_PLACES: usize = 8;
        let bytes = |entries: &Strings| -> usize {
            entries
                .iter()
                .map(|(key, value)| key.len() + value.len() + VISIT_COST)
                .sum()
        };
        for (location, labels) in kustomization.list::<LabelArgs>("labels", &mut self.report) {
            let cost = bytes(&labels.pairs) * (LABEL_PLACES + labels.fields.len());
            self.each(resources, &location, cost, |resource| {
                set_labels(resource, &labels)
            })?;
        }
        let labels: Strings = kustomization.field("commonLabels", &mut self.report);
        self.each(
            resources,
            &kustomization.at("commonLabels"),
            bytes(&labels) * LABEL_PLACES,
            |resource| set_common_labels(resource, &labels),
        )?;
        let annotations: Strings = kustomization.field("commonAnnotations", &mut self.report);
        self.each(
            resources,
            &kustomization.at("commonAnnotations"),
            bytes(&annotations) * LABEL_PLACES,
            |resource| set_common_annotations(resource, &annotations),
        )
    }

    fn set_replicas_and_images(
        &mut self,
        kustomization: &Kustomization<'_>,
        resources: &mut [Resource],
    ) -> Result<(), Halt> {
        for (location, args) in kustomization.list::<ReplicaArgs>("replicas", &mut self.report) {
            self.report
                .charge(resources.len() * VISIT_COST, &location)?;
            let problem = match set_replicas(resources, &args) {
                Ok(true) => continue,
                Ok(false) => "No object with this name has replicas.",
                Err(problem) => problem,
            };
            self.report.error(Code::PatchFailed, problem, &location);
        }
        for field in ["images", "imageTags"] {
            for (location, args) in kustomization.list::<ImageArgs>(field, &mut self.report) {
                let Some(change) = ImageChange::new(&args) else {
                    self.report.error(
                        Code::InvalidKustomization,
                        "The image name is not a valid pattern.",
                        &location,
                    );
                    continue;
                };
                let cost = args.new_name.len()
                    + args.new_tag.len()
                    + args.tag_suffix.len()
                    + args.digest.len();
                self.each(resources, &location, cost, |resource| {
                    change.apply(resource)
                })?;
            }
        }
        Ok(())
    }

    /// Applies one field to every object. `cost` is what it adds to each at most.
    fn each(
        &mut self,
        resources: &mut [Resource],
        location: &Location,
        cost: usize,
        mut change: impl FnMut(&mut Resource) -> Result<(), Problem>,
    ) -> Result<(), Halt> {
        self.report
            .charge(resources.len().saturating_mul(cost + VISIT_COST), location)?;
        for resource in resources {
            if let Err(message) = change(resource) {
                self.report.object_error(
                    Code::InvalidKustomization,
                    message,
                    location,
                    resource.reference(),
                );
            }
        }
        Ok(())
    }

    /// What kustomize does once, after the root kustomization.
    fn finish(&mut self, mut resources: Vec<Resource>) -> Result<Vec<RenderedObject>, Halt> {
        for resource in &mut resources {
            if resource.needs_hash
                && let Some(hash) = name_hash(resource)
            {
                resource.remember_identity();
                let name = format!("{}-{hash}", resource.name());
                resource.set_name(&name);
            }
        }
        for problem in update_references(&mut resources) {
            let resource = &resources[problem.resource];
            let place = object_place(resource);
            self.report.object_error(
                Code::InvalidKustomization,
                problem.message,
                &place,
                resource.reference(),
            );
        }
        resources.retain(|resource| !is_local_config(resource));
        let (location, options) = self.sort_options.take().unzip();
        if let (Err(message), Some(location)) = (sort(&mut resources, options.as_ref()), location) {
            self.report
                .error(Code::InvalidKustomization, message, &location);
        }

        let mut objects = Vec::with_capacity(resources.len());
        for mut resource in resources {
            resource.clean_annotations();
            if resource.withhold_secret_values() {
                self.report.add(
                    Severity::Warning,
                    Code::SecretWithheld,
                    "KubeCove withholds the values of this Secret, so the object is not complete.",
                    &object_place(&resource),
                    Some(resource.reference()),
                );
            }
            objects.push(RenderedObject {
                value: resource.value,
                origin: resource.origin,
            });
        }
        Ok(objects)
    }
}

fn object_place(resource: &Resource) -> Location {
    Location {
        origin: resource.origin.clone(),
        field_path: None,
    }
}

/// Such an object only configures tools and is not part of the output.
fn is_local_config(resource: &Resource) -> bool {
    resource
        .value
        .pointer("/metadata/annotations")
        .and_then(|annotations| annotations.get(LOCAL_CONFIG))
        .is_some_and(|value| value.as_str() != Some("false"))
}
