# ADR 0037: Revoke session credentials and reauthorize reviewed actions

## Decision

Amend ADRs 0022 and 0024. When a server session closes, expires or shuts down, permanently close its resource-action review store and bearer slot before notifying cancellation listeners or draining requests. A detached socket in its reconnect grace period still owns a live session. A transient credential clear during sign-in refresh remains recoverable.

In forwarding mode, ordinary Kubernetes clients must also require a live bearer at each dispatch. Disable retries below the credential check. A missing, expired or syntactically invalid bearer stops the request locally. Keep the existing stricter credential binding for reviewed actions. Clients outside forwarding mode retain kubeconfig authentication.

For the Actions tab, allow five minutes from preview start on a monotonic clock, including time preparing and executing the review. Check the deadline when completing and consuming a review and again before handing a live write to kube-rs. After the repeated dry run succeeds, require a fresh SelfSubjectAccessReview on the same client for the exact group, version, resource, namespace, name and mutation verb. Only an unambiguous allow permits handoff. Keep the existing identity checks, delete preconditions and single-use semantics.

## Consequences

Each successful execution adds one API round trip and requires permission to create SelfSubjectAccessReviews. A failed check consumes the review. This policy covers execute_resource_action. YAML apply and Argo CD keep their own contracts. Kubernetes still authorizes each write. Closing a session cannot recall work already handed off, and the authorization check and write are separate API requests.

## Failure modes to verify

- A cached client sends a request after credential loss, falls back to another identity, retries with a stale header, or fails to accept a valid refresh.
- A late refresh or preview restores authority during teardown, or closing one session revokes a sibling session.
- A slow preview extends the window, an expired confirmation reaches the cluster, or authorization finishes after expiry or session closure.
- A live patch or delete follows a denial, ambiguous status, failed permission request or review for the wrong target. A failed confirmation can be replayed.
