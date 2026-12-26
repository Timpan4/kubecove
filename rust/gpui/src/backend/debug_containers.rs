//! Reviewed ephemeral debug containers (ADR 0048). Each backend keeps its own review, so a review
//! made on one runtime cannot be confirmed on another.
macro_rules! defaults {
    () => {
        fn debug_container_state(
            &self,
            _request: kubecove_lib::models::DebugContainerStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerState> {
            $crate::backend::settings_integrations::unavailable("Debug containers unavailable")
        }
        fn preview_debug_container(
            &self,
            _request: kubecove_lib::models::DebugContainerRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerPreview> {
            $crate::backend::settings_integrations::unavailable("Debug containers unavailable")
        }
        fn execute_debug_container(
            &self,
            _confirmation: kubecove_lib::models::DebugContainerConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerResult> {
            $crate::backend::settings_integrations::unavailable("Debug containers unavailable")
        }
        fn debug_container_status(
            &self,
            _request: kubecove_lib::models::DebugContainerStatusRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerObservation> {
            $crate::backend::settings_integrations::unavailable("Debug containers unavailable")
        }
        /// Dropping the returned stream detaches. The shell in the Pod keeps running.
        fn attach_debug_container(
            &self,
            _request: kubecove_lib::models::DebugAttachRequest,
        ) -> $crate::backend::Read<$crate::backend::ExecStream> {
            $crate::backend::session_controls::unavailable()
        }
    };
}
macro_rules! native {
    () => {
        fn debug_container_state(
            &self,
            request: kubecove_lib::models::DebugContainerStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerState> {
            self.read(kubecove_lib::commands::get_debug_container_state(request))
        }
        fn preview_debug_container(
            &self,
            request: kubecove_lib::models::DebugContainerRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerPreview> {
            let reviews = std::sync::Arc::clone(&self.debug_container_reviews);
            self.read(async move {
                kubecove_lib::commands::preview_debug_container(
                    request,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                )
                .await
            })
        }
        fn execute_debug_container(
            &self,
            confirmation: kubecove_lib::models::DebugContainerConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerResult> {
            let reviews = std::sync::Arc::clone(&self.debug_container_reviews);
            self.read(async move {
                kubecove_lib::commands::execute_debug_container(
                    confirmation,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                )
                .await
            })
        }
        fn debug_container_status(
            &self,
            request: kubecove_lib::models::DebugContainerStatusRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DebugContainerObservation> {
            self.read(kubecove_lib::commands::get_debug_container_status(request))
        }
        fn attach_debug_container(
            &self,
            request: kubecove_lib::models::DebugAttachRequest,
        ) -> $crate::backend::Read<$crate::backend::ExecStream> {
            $crate::backend::session_controls::attach_debug(self, request)
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        route!(
            debug_container_state(request: kubecove_lib::models::DebugContainerStateRequest)
                -> kubecove_lib::models::DebugContainerState,
            "get_debug_container_state",
            serde_json::json!({"request": request})
        );
        route!(
            preview_debug_container(request: kubecove_lib::models::DebugContainerRequest)
                -> kubecove_lib::models::DebugContainerPreview,
            "preview_debug_container",
            serde_json::json!({"request": request})
        );
        route!(
            execute_debug_container(confirmation: kubecove_lib::models::DebugContainerConfirmation)
                -> kubecove_lib::models::DebugContainerResult,
            "execute_debug_container",
            serde_json::json!({"confirmation": confirmation})
        );
        route!(
            debug_container_status(request: kubecove_lib::models::DebugContainerStatusRequest)
                -> kubecove_lib::models::DebugContainerObservation,
            "get_debug_container_status",
            serde_json::json!({"request": request})
        );
        /// Terminals belong to this host, as exec sessions do.
        fn attach_debug_container(
            &self,
            request: kubecove_lib::models::DebugAttachRequest,
        ) -> $crate::backend::Read<$crate::backend::ExecStream> {
            if self.selected() {
                $crate::backend::session_controls::unavailable()
            } else {
                self.local.attach_debug_container(request)
            }
        }
    };
}
pub(super) use {defaults, native, remote};
