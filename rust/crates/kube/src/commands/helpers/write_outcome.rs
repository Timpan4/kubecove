//! What an error on a write proves. A guarded write is never sent again unless the error shows
//! that nothing was stored.

use crate::models::{AppError, is_auth_error, never_sent};

/// Whether the error proves that nothing was stored: the API server refused the request, or it
/// was never sent. A 5xx can follow a stored write, and a gateway's JSON can come without a code.
pub fn not_stored(error: &kube::Error) -> bool {
    match error {
        kube::Error::Api(status) => (400..500).contains(&status.code) && status.code != 408,
        kube::Error::BuildRequest(_) | kube::Error::HttpError(_) => true,
        _ => is_auth_error(error) || never_sent(error),
    }
}

/// The code of a Kubernetes answer, or `None` when the error is not one.
pub fn status_code(error: &kube::Error) -> Option<u16> {
    match error {
        kube::Error::Api(status) => Some(status.code),
        _ => None,
    }
}

/// Keeps the kind and shows only the message of a Kubernetes answer, without its debug form.
pub fn plain_error(error: kube::Error) -> AppError {
    let message = match &error {
        kube::Error::Api(status) if !status.message.is_empty() => Some(status.message.clone()),
        _ => None,
    };
    let mut app_error = AppError::from(error);
    if let Some(message) = message {
        app_error.message = message;
    }
    app_error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::RequestRefused;
    use kube::core::Status;
    use std::io::ErrorKind;

    fn answer(code: u16) -> kube::Error {
        kube::Error::Api(Status::failure("refused", "Reason").with_code(code).boxed())
    }

    fn transport(kind: ErrorKind) -> kube::Error {
        kube::Error::Service(Box::new(std::io::Error::from(kind)))
    }

    #[test]
    fn only_a_clear_refusal_proves_that_nothing_was_stored() {
        for code in [400, 403, 404, 409, 422, 429] {
            assert!(not_stored(&answer(code)), "{code}");
        }
        for code in [0, 408, 500, 502, 503, 504] {
            assert!(!not_stored(&answer(code)), "{code}");
        }
        for kind in [ErrorKind::ConnectionRefused, ErrorKind::PermissionDenied] {
            assert!(not_stored(&transport(kind)), "{kind:?}");
        }
        // KubeCove refused it itself: the sign-in ended, or the deployment is read-only.
        assert!(not_stored(&kube::Error::Service(Box::new(RequestRefused(
            "ended".into()
        )))));
        for kind in [ErrorKind::TimedOut, ErrorKind::ConnectionReset] {
            assert!(!not_stored(&transport(kind)), "{kind:?}");
        }
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_ambiguous() {
        let error = serde_json::from_str::<Status>("<html>").unwrap_err();
        assert!(!not_stored(&kube::Error::SerdeError(error)));
    }
}
