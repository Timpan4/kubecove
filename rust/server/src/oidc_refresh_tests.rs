use super::*;
use crate::oidc::OidcConfig;
use futures_util::FutureExt;
use std::time::Duration;

fn bind_expired_token_without_refresh(oidc: &Oidc) -> String {
    let key = oidc.insert_identity_for_test(
        "https://id.example",
        "user",
        unix_now() + REFRESH_MARGIN_SECONDS,
    );
    *oidc.credentials.lock().unwrap().tokens_mut_for_test(&key) = Some(Tokens {
        id_token: "never-forwarded-expired-token".into(),
        id_expires_unix: 0,
        refresh_token: None,
        nonce: String::new(),
        subject: "user".into(),
    });
    oidc.bind(
        &OidcCredential(key.clone()),
        &key,
        SessionScope::new(None),
        &CancellationToken::new(),
    )
    .unwrap();
    key
}

#[tokio::test(start_paused = true)]
async fn stalled_renewal_does_not_block_other_sign_ins_or_later_ticks() {
    let config = OidcConfig::new(
        "https://id.example".into(),
        "client".into(),
        None,
        Duration::from_secs(REFRESH_MARGIN_SECONDS),
    )
    .unwrap();
    let oidc = Oidc::new_for_test(config, "https://app.example").unwrap();
    let mut keys = [
        bind_expired_token_without_refresh(&oidc),
        bind_expired_token_without_refresh(&oidc),
    ];
    keys.sort_unstable();
    let gate = Arc::clone(
        &oidc
            .credentials
            .lock()
            .unwrap()
            .get(&keys[0])
            .unwrap()
            .refreshing,
    );
    let _stalled = gate.lock().await;
    let revoked = oidc
        .credentials
        .lock()
        .unwrap()
        .get(&keys[1])
        .unwrap()
        .revoked
        .clone();
    let mut renewals = std::pin::pin!(oidc.refresh_forever());
    assert!(renewals.as_mut().now_or_never().is_none());
    tokio::time::advance(REFRESH_INTERVAL).await;
    assert!(renewals.as_mut().now_or_never().is_none());
    // An explicit missing-refresh refusal must be processed despite the first
    // credential's stalled renewal. No network or wall-clock timing is involved.
    assert!(
        revoked.is_cancelled(),
        "the first tick did not reach the other sign-in"
    );

    let later = bind_expired_token_without_refresh(&oidc);
    let revoked = oidc
        .credentials
        .lock()
        .unwrap()
        .get(&later)
        .unwrap()
        .revoked
        .clone();
    tokio::time::advance(REFRESH_INTERVAL).await;
    assert!(renewals.as_mut().now_or_never().is_none());
    assert!(
        revoked.is_cancelled(),
        "a pending renewal blocked subsequent ticks"
    );
}

#[test]
fn kubernetes_access_never_outlives_the_cap() {
    use super::super::sign_in_expiry;
    let (now, cap) = (
        1_000,
        1_000 + super::super::FORWARDING_SESSION_CAP.as_secs(),
    );
    let week = now + 7 * 24 * 3600;
    assert_eq!(sign_in_expiry(now + 60, Some(true), now), cap);
    assert_eq!(sign_in_expiry(week, Some(false), now), cap);
    assert_eq!(sign_in_expiry(now + 60, Some(false), now), now + 60);
    // The shared account's sessions follow the ID token, as before.
    assert_eq!(sign_in_expiry(week, None, now), week);
}
