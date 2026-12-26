// Failure modes: a byte route that skips the sign-in, origin or session check; an unreviewed
// transfer that starts; a body limit that applies before the review does; a session that ended and
// still streams.
use crate::{api_tests::state, router};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::Value;
use std::sync::Arc;
use tower::ServiceExt;

#[tokio::test]
async fn the_byte_routes_need_a_sign_in_the_origin_a_session_and_a_review() {
    let state = state();
    let session = state.sessions.authenticate_as(None, None).await.unwrap();
    let app = router(Arc::clone(&state));
    for action in ["download", "upload"] {
        let send = |token: &str, origin: &str, session: Option<&str>| {
            let mut request = Request::builder()
                .method("POST")
                .uri(format!("/api/v1/container-files/unknown/{action}"))
                .header(header::HOST, "localhost:1234")
                .header(header::ORIGIN, origin)
                .header(header::AUTHORIZATION, format!("Bearer {token}"));
            if let Some(session) = session {
                request = request.header("x-kubecove-session", session);
            }
            // Past axum's default limit of 2 MiB.
            let body = Body::from(vec![0; 3 * 1024 * 1024]);
            app.clone().oneshot(request.body(body).unwrap())
        };
        let own = "http://localhost:1234";
        let resume = Some(session.resume_token.as_str());
        for (response, expected) in [
            (send("wrong", own, resume), StatusCode::UNAUTHORIZED),
            (
                send("test-token", "http://evil.example", resume),
                StatusCode::FORBIDDEN,
            ),
            (send("test-token", own, None), StatusCode::CONFLICT),
            (
                send("test-token", own, resume),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            assert_eq!(response.await.unwrap().status(), expected, "{action}");
        }
        let refused = send("test-token", own, resume).await.unwrap();
        let body = to_bytes(refused.into_body(), usize::MAX).await.unwrap();
        let error: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(error["kind"], "confirmationRequired");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .starts_with("Nothing was copied.")
        );
    }
}
