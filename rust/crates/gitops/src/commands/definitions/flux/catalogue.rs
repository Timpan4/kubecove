//! The Flux objects of one context, read once, with the drafts laid over them.
use super::super::Subject;
use super::super::live::{Reader, unread};
use super::Key;
use crate::models::{AppError, AppErrorKind, DefinitionPartial};
use kube::api::{DynamicObject, TypeMeta};
use kubecove_kube::commands::list_projection::bounded_join_all;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

const CONCURRENT_LISTS: usize = 4;

const SOURCE: &str = "source.toolkit.fluxcd.io";
const EXTENSIONS: &str = "source.extensions.fluxcd.io";
const IMAGE: &str = "image.toolkit.fluxcd.io";
const NOTIFICATION: &str = "notification.toolkit.fluxcd.io";

type Kind = (&'static str, &'static str);

const CONTENT_KINDS: &[Kind] = &[
    (SOURCE, "GitRepository"),
    (SOURCE, "OCIRepository"),
    (SOURCE, "HelmRepository"),
    (SOURCE, "HelmChart"),
    (SOURCE, "Bucket"),
    (SOURCE, "ExternalArtifact"),
    (EXTENSIONS, "ArtifactGenerator"),
    ("kustomize.toolkit.fluxcd.io", "Kustomization"),
    ("helm.toolkit.fluxcd.io", "HelmRelease"),
];
const IMAGE_KINDS: &[Kind] = &[
    (IMAGE, "ImageRepository"),
    (IMAGE, "ImagePolicy"),
    (IMAGE, "ImageUpdateAutomation"),
];
const NOTIFICATION_KINDS: &[Kind] = &[
    (NOTIFICATION, "Provider"),
    (NOTIFICATION, "Alert"),
    (NOTIFICATION, "Receiver"),
];

/// Only what can be linked to `kinds`, so a denied list that does not matter is no gap.
fn related<'a>(kinds: impl Iterator<Item = &'a str>) -> Vec<Kind> {
    let kinds: BTreeSet<&str> = kinds.collect();
    let any = |known: &[&str]| known.iter().any(|kind| kinds.contains(kind));
    let notifies = any(&["Provider", "Alert", "Receiver"]);
    let mut related = CONTENT_KINDS.to_vec();
    if notifies
        || any(&[
            "GitRepository",
            "ImageRepository",
            "ImagePolicy",
            "ImageUpdateAutomation",
        ])
    {
        related.extend(IMAGE_KINDS);
    }
    if notifies {
        related.extend(NOTIFICATION_KINDS);
    }
    related
}

pub(super) struct Catalogue {
    objects: Vec<DynamicObject>,
    index: HashMap<Key, usize>,
    /// Lists that could not be read. Consumers may be missing.
    pub(super) gaps: Vec<DefinitionPartial>,
    unread: BTreeSet<&'static str>,
}

impl Catalogue {
    /// `own` names the objects under review: their kinds decide what is read, and their namespaces
    /// are read when a list across all of them is denied.
    pub(super) async fn read(reader: &Reader, own: &[Key]) -> Result<Self, AppError> {
        let kinds = related(own.iter().map(|key| key.kind.as_str()));
        let namespaces: BTreeSet<&str> = own.iter().map(|key| key.namespace.as_str()).collect();
        // Collected first, so that no lazy iterator is held across the await.
        let lists: Vec<_> = kinds
            .iter()
            .map(|(group, kind)| list(reader, group, kind, &namespaces))
            .collect();
        let mut catalogue = Self {
            objects: Vec::new(),
            index: HashMap::new(),
            gaps: Vec::new(),
            unread: BTreeSet::new(),
        };
        let reads = bounded_join_all(lists, CONCURRENT_LISTS).await;
        for ((_, kind), read) in kinds.iter().zip(reads) {
            let (objects, gap) = read?;
            for object in objects {
                catalogue.put(object);
            }
            if let Some(gap) = gap {
                catalogue.unread.insert(*kind);
                catalogue.gaps.push(gap);
            }
        }
        Ok(catalogue)
    }

    fn put(&mut self, object: DynamicObject) {
        let key = Key::of(&object);
        if let Some(at) = self.index.get(&key) {
            self.objects[*at] = object;
        } else {
            self.index.insert(key, self.objects.len());
            self.objects.push(object);
        }
    }

    /// Lays the drafts over the live objects. What Flux last reported stays readable.
    pub(super) fn lay_over(&mut self, subjects: &[Subject]) {
        for subject in subjects {
            self.put(drafted(subject));
        }
    }

    pub(super) fn get(&self, key: &Key) -> Option<&DynamicObject> {
        self.index.get(key).map(|at| &self.objects[*at])
    }

    pub(super) fn objects(&self) -> &[DynamicObject] {
        &self.objects
    }

    pub(super) fn of_kind<'a>(
        &'a self,
        kind: &'a str,
    ) -> impl Iterator<Item = &'a DynamicObject> + 'a {
        self.objects.iter().filter(move |object| {
            object
                .types
                .as_ref()
                .is_some_and(|types| types.kind == kind)
        })
    }

    /// Whether an absent object of `kind` is known not to exist.
    pub(super) fn covers(&self, kind: &str) -> bool {
        !self.unread.contains(kind)
            && CONTENT_KINDS
                .iter()
                .chain(IMAGE_KINDS)
                .chain(NOTIFICATION_KINDS)
                .any(|(_, known)| *known == kind)
    }
}

fn drafted(subject: &Subject) -> DynamicObject {
    let mut object = subject.draft.object.clone();
    object.types = Some(TypeMeta {
        api_version: subject.draft.reference.api_version.clone(),
        kind: subject.draft.reference.kind.clone(),
    });
    if let Some(live) = &subject.live {
        object.metadata.uid.clone_from(&live.metadata.uid);
        object.metadata.generation = live.metadata.generation;
        if let (Some(status), Some(fields)) = (live.data.get("status"), object.data.as_object_mut())
        {
            fields.insert("status".into(), Value::clone(status));
        }
    }
    object
}

async fn list(
    reader: &Reader,
    group: &str,
    kind: &str,
    namespaces: &BTreeSet<&str>,
) -> Result<(Vec<DynamicObject>, Option<DefinitionPartial>), AppError> {
    let error = match reader.list(group, kind, None).await {
        Ok(objects) => return Ok((objects, None)),
        Err(error) => error,
    };
    let denied = error.kind == AppErrorKind::Forbidden;
    let what = format!("The list of {kind} objects in every namespace");
    let gap = unread(error, &what, None)?;
    let mut objects = Vec::new();
    if denied {
        for namespace in namespaces {
            match reader.list(group, kind, Some(namespace)).await {
                Ok(found) => objects.extend(found),
                // Covered by the gap already, unless the whole read has to end.
                Err(error) => drop(unread(error, &what, None)?),
            }
        }
    }
    Ok((objects, Some(gap)))
}
