//! Renders a kustomization in memory: no disk, no network, no plugins and no other programs.
//!
//! The reference is kustomize v5.8.1, the version inside kubectl 1.37. The result matches
//! `kustomize build` for the supported fields. Its source is
//! <https://github.com/kubernetes-sigs/kustomize/tree/kustomize/v5.8.1>, and the fields are
//! described at <https://kubectl.docs.kubernetes.io/references/kustomize/kustomization/>.
//!
//! What kustomize refuses and what `KubeCove` does not support is an error diagnostic. The other
//! objects are still returned, so a result with an error is partial and must not be applied.
//!
//! Secret values never leave this module. `Resource::withhold_secret_values` is the only place
//! that takes them out, and it runs last.

mod config;
mod field_path;
mod field_specs;
mod files;
mod generators;
mod json_patch;
mod kinds;
mod merge;
mod merge_keys;
mod object_path;
mod objects;
mod order;
mod patches;
mod references;
mod render;
mod replacements;
mod report;
mod resource;
mod selector;
mod transform;
mod yaml;

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod refusal_tests;

pub use render::render;
pub use report::Budget;
