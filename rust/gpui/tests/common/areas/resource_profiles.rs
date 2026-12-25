//! The bundled resource profiles and their compatibility checks, exported from
//! `tauri-dev-mock-resource-profiles.ts`.
use super::super::*;
use kubecove_lib::models::{ProfileCompatibility, ProfileSummary, ProfileSupport};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ResourceProfilesFixture {
    pub catalog: Vec<ProfileSummary>,
    checks: Vec<ProfileCompatibility>,
    /// The id of the profile whose CRD a scenario removed.
    #[serde(skip)]
    pub removed_crd: Mutex<Option<String>>,
}

fn group(api_version: &str) -> &str {
    api_version.split('/').next().unwrap_or_default()
}

impl ResourceProfilesFixture {
    /// The profile that covers a kind, at whatever version.
    pub fn covering(&self, api_version: &str, kind: &str) -> Option<&ProfileSummary> {
        self.catalog.iter().find(|profile| {
            profile.kind == kind && group(&profile.api_versions[0]) == group(api_version)
        })
    }

    pub fn is_removed(&self, id: &str) -> bool {
        self.removed_crd.lock().unwrap().as_deref() == Some(id)
    }

    pub fn check(&self, id: &str) -> ProfileCompatibility {
        let check = self.checks.iter().find(|check| check.id == id).unwrap();
        if !self.is_removed(id) {
            return check.clone();
        }
        let profile = self.catalog.iter().find(|own| own.id == id).unwrap();
        ProfileCompatibility {
            support: ProfileSupport::NotServed,
            summary: format!(
                "This cluster has no {} {} CRD, so there is nothing to show.",
                group(&profile.api_versions[0]),
                profile.kind
            ),
            served_versions: Vec::new(),
            reads: Vec::new(),
            ..check.clone()
        }
    }
}

macro_rules! fixture {
    () => {
        fn resource_profile_catalog(&self) -> Read<Vec<kubecove_lib::models::ProfileSummary>> {
            let catalog = self.areas.resource_profiles.catalog.clone();
            Box::pin(async move { Ok(catalog) })
        }
        fn preview_resource_profile(
            &self,
            context: String,
            id: String,
            namespaces: Vec<String>,
        ) -> Read<kubecove_lib::models::ProfileCompatibility> {
            assert!(
                namespaces.is_empty(),
                "the exported checks cover all namespaces"
            );
            let check = self.areas.resource_profiles.check(&id);
            self.timing
                .read("preview_resource_profile", &context, &id, check)
        }
    };
}
pub(crate) use fixture;
