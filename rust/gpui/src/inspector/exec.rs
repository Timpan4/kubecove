//! The Exec tab, which starts terminal sessions, and the sessions themselves in the
//! session dock: their buffer, input, selection, resize and the prompt that guards
//! leaving the workspace with one running. The rest of the inspector uses the two types exported here and
//! the `Inspector` methods the family marks `pub(in crate::inspector)`.

mod attach;
mod buffer;
mod cursor_move;
mod custom;
mod drag;
mod edge_scroll;
mod input;
mod keys;
mod leave;
mod menu;
mod pod_state;
mod reflow;
mod resize;
mod selection;
mod state;
#[cfg(test)]
#[path = "../../tests/native/terminal_buffer.rs"]
mod terminal_buffer_tests;
mod view;
mod workspace_leave;

pub(super) use leave::LeaveIntent;
pub(super) use pod_state::{PodState, PodTarget, details_uid};
pub(super) use state::ExecState;

fn container_names(
    detail: &kubecove_lib::models::ResourceDetailsFull,
) -> impl Iterator<Item = &str> {
    detail
        .status
        .as_ref()
        .into_iter()
        .flat_map(|status| {
            ["containerStatuses", "ephemeralContainerStatuses"]
                .into_iter()
                .flat_map(|key| status[key].as_array().into_iter().flatten())
        })
        .filter_map(|container| container["name"].as_str())
}
