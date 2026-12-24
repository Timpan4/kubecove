use super::*;
use crate::commands::operations::tests::MockHandle;

async fn answer_review(
    handle: &mut MockHandle,
    verb: &str,
    group: &str,
    resource: &str,
    response: Result<Value, u16>,
    before_reply: impl Future<Output = ()>,
) {
    let (request, send) = handle.next_request().await.expect("final permission check");
    assert_eq!(request.method(), Method::POST);
    assert_eq!(
        request.uri().path(),
        "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews"
    );
    let mut body: Value =
        serde_json::from_slice(&request.into_body().collect_bytes().await.unwrap()).unwrap();
    assert_eq!(
        body["spec"],
        json!({"resourceAttributes":{
            "group": group, "version":"v1", "resource":resource, "verb":verb,
            "namespace":"default", "name":"api"
        }})
    );
    before_reply.await;
    match response {
        Ok(status) => {
            body["status"] = status;
            send.send_response(json_response(201, body));
        }
        Err(code) => send.send_response(json_response(code, json!({
            "kind":"Status", "status":"Failure", "code":code, "reason":"Forbidden", "message":"private detail"
        }))),
    }
}

pub(super) async fn allow_action(handle: &mut MockHandle, verb: &str, group: &str, resource: &str) {
    answer_review(
        handle,
        verb,
        group,
        resource,
        Ok(json!({"allowed":true})),
        async {},
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn expired_confirmation_never_resolves_a_client() {
    let (cluster, handle) = mock_cluster();
    drop(handle);
    let (reviews, confirmation) =
        reviewed(execution_request("delete"), "uid-1", "7", None, None, None);
    tokio::time::advance(Duration::from_mins(5)).await;
    let error = cluster
        .scope()
        .run(execute_resource_action(confirmation, State::new(&reviews)))
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ConfirmationRequired);
    assert_eq!(cluster.intents(), Vec::<ClientIntent>::new());
}

async fn refused_delete(
    response: Result<Value, u16>,
    before_reply: impl AsyncFnOnce(&ResourceActionReviewStore),
    expected: AppErrorKind,
) {
    let (cluster, mut handle) = mock_cluster();
    let (reviews, confirmation) =
        reviewed(execution_request("delete"), "uid-1", "7", None, None, None);
    tokio::time::advance(Duration::from_secs(299)).await;
    let operation = cluster.scope().run(execute_resource_action(
        confirmation.clone(),
        State::new(&reviews),
    ));
    let responder = async {
        let (request, send) = handle.next_request().await.unwrap();
        assert_eq!(request.method(), Method::GET);
        send.send_response(json_response(200, configmap()));
        let (request, send) = handle.next_request().await.unwrap();
        assert_eq!(request.method(), Method::DELETE);
        let body: Value =
            serde_json::from_slice(&request.into_body().collect_bytes().await.unwrap()).unwrap();
        assert_eq!(body["dryRun"][0], "All");
        send.send_response(json_response(
            200,
            json!({"kind":"Status","status":"Success","code":200}),
        ));
        answer_review(
            &mut handle,
            "delete",
            "",
            "configmaps",
            response,
            before_reply(&reviews),
        )
        .await;
    };
    let (result, ()) = Box::pin(await_mock(async { tokio::join!(operation, responder) })).await;
    let error = result.unwrap_err();
    assert_eq!(error.kind, expected);
    assert!(!error.message.contains("private detail"));
    assert!(handle.poll_request().is_pending());
    assert!(reviews.consume(&confirmation.review_id).is_err());
}

#[tokio::test(start_paused = true)]
async fn denied_ambiguous_or_failed_authorization_never_reaches_a_live_delete() {
    for response in [
        Ok(json!({"allowed":false})),
        Ok(json!({"allowed":true,"denied":true})),
        Ok(json!({"allowed":true,"evaluationError":"private detail"})),
        Ok(Value::Null),
        Err(403),
    ] {
        refused_delete(response, async |_| {}, AppErrorKind::Forbidden).await;
    }
}

#[tokio::test(start_paused = true)]
async fn approval_at_the_deadline_cannot_authorize_a_consumed_review() {
    refused_delete(
        Ok(json!({"allowed":true})),
        async |_| {
            tokio::time::advance(Duration::from_secs(1)).await;
        },
        AppErrorKind::ConfirmationRequired,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn closing_while_authorization_is_pending_stops_the_write() {
    refused_delete(
        Ok(json!({"allowed":true})),
        async |reviews| {
            reviews.close();
        },
        AppErrorKind::ConfirmationRequired,
    )
    .await;
}
