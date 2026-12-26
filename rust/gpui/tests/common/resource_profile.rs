//! Resource profiles exported from `tauri-dev-mock-profile.ts`, with that mock's own rules for a
//! profile that is off and for a CRD that is gone.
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
            .flatten()
            .and_then(|profile| self.visible_profile(&target, profile));
        self.timing
            .read("get_resource_profile", &context, &key, found)
    }

    fn visible_profile(
        &self,
        target: &ProfileTarget,
        mut profile: ResourceProfile,
    ) -> Option<ResourceProfile> {
        let area = &self.areas.resource_profiles;
        if let Some(own) = area.covering(&target.api_version, &target.kind) {
            if target.disabled.contains(&own.id) {
                return None;
            }
            if area.is_removed(&own.id) {
                profile.conditions.clear();
                profile.facts.clear();
                profile.links.clear();
                profile.fallback = Some(format!(
                    "Showing the generic view: this cluster does not serve {} {}.",
                    target.api_version, target.kind
                ));
            }
            return Some(profile);
        }
        let hidden: Vec<_> = area
            .catalog
            .iter()
            .filter(|own| target.disabled.contains(&own.id) || area.is_removed(&own.id))
            .collect();
        profile.links.retain(|link| {
            let covering = link
                .object
                .as_ref()
                .and_then(|object| area.covering(&object.api_version, &object.kind));
            covering.is_none_or(|own| hidden.iter().all(|hidden| hidden.id != own.id))
        });
        profile
            .notes
            .retain(|note| !hidden.iter().any(|own| note.starts_with(&own.title)));
        (!profile.links.is_empty() || !profile.notes.is_empty()).then_some(profile)
    }
}

/// The `Backend` method of `Fixture` that this module answers.
macro_rules! fixture {
    () => {
        fn resource_profile(
            &self,
            context: String,
            target: kubecove_lib::models::ProfileTarget,
        ) -> Read<Option<kubecove_lib::models::ResourceProfile>> {
            self.resource_profile_fixture(context, target)
        }
    };
}
pub(super) use fixture;
