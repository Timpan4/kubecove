//! What uses each source, exported from `tauri-dev-mock-source-consumers.ts`.
use super::*;
use kubecove_lib::models::{SourceConsumers, SourceConsumersScope, SourceConsumersTarget};
use std::collections::BTreeSet;

#[derive(Deserialize)]
pub(super) struct SourceConsumersFixture {
    scripted: Vec<Answer>,
    /// The answers for every source without its own entry.
    other: Vec<Answer>,
}

#[derive(Deserialize)]
struct Answer {
    /// The other contexts the lookup was asked to read.
    contexts: BTreeSet<String>,
    found: SourceConsumers,
}

impl Fixture {
    pub(super) fn source_consumers_fixture(
        &self,
        context: String,
        target: SourceConsumersTarget,
        scope: SourceConsumersScope,
    ) -> Read<SourceConsumers> {
        let contexts: BTreeSet<_> = scope.contexts.into_iter().collect();
        let asked =
            |entry: &&Answer| entry.contexts == contexts && entry.found.source.cluster == context;
        let fixture = &self.source_consumers;
        let scripted = fixture.scripted.iter().filter(asked).find(|entry| {
            let source = &entry.found.source;
            source.kind == target.kind
                && source.namespace.as_ref() == Some(&target.namespace)
                && source.name == target.name
        });
        let key = format!("{}/{}/{}", target.kind, target.namespace, target.name);
        let found = scripted.map_or_else(
            || {
                let other = fixture.other.iter().find(asked);
                let mut other = other
                    .unwrap_or_else(|| panic!("no exported scope {contexts:?} in {context}"))
                    .found
                    .clone();
                other.source.kind = target.kind;
                other.source.namespace = Some(target.namespace);
                other.source.name = target.name;
                other
            },
            |entry| entry.found.clone(),
        );
        self.timing
            .read("get_source_consumers", &context, &key, found)
    }
}
