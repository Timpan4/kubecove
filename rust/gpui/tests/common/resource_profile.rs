//! Resource profiles exported from `tauri-dev-mock-profile.ts`.
use super::*;
use kubecove_lib::models::{ProfileTarget, ResourceProfile};

impl Fixture {
    pub(super) fn resource_profile_fixture(
        &self,
        context: String,
        target: ProfileTarget,
    ) -> Read<Option<ResourceProfile>> {
        let namespace = target.namespace.as_deref().unwrap_or_default();
        let key = format!(
            "{}/{}/{namespace}/{}",
            target.api_version, target.kind, target.name
        );
        let found = (context == "mock-dev")
            .then(|| self.resource_profiles.get(&key).cloned())
            .flatten();
        self.timing
            .read("get_resource_profile", &context, &key, found)
    }
}
