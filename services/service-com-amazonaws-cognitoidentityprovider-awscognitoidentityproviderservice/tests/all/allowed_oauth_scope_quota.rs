// SPDX-License-Identifier: CC0-1.0

//! How this service refuses an app client asked for more allowed OAuth scopes than a user
//! pool admits, over the wire, driven exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: the number of allowed OAuth scopes an app client may be given is a
//! QUOTA of the user pool, and a request past it is refused as a quota — HTTP 400
//! `InvalidParameterException` with `The limit for user pool total allowed oauth scopes is:
//! <the limit>.` — rather than as a constraint clause about the member, so the refusal names
//! the bound it broke and carries none of the submitted list. The limit is the maximum the
//! model declares for the member: `AllowedOAuthScopes` targets `ScopeListType`, `@length`
//! 0..50 on both writes
//! (`smithy_query(query="operation",operation="CreateUserPoolClient,UpdateUserPoolClient")`).
//!
//! The rows differ along what the rule generalises over: which write carries the member
//! (the create and the update), how far past the quota the request is (one scope and ten),
//! and the boundary — exactly the quota, under it, and none at all, none of which is a quota
//! refusal. A request that breaks another member's rule as well is refused for that member,
//! which is the other boundary.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};

use crate::log_delivery_configuration::{call, error_code, error_message, router};

/// The error every refusal below carries.
const INVALID_PARAMETER_EXCEPTION: &str = "InvalidParameterException";

/// The most allowed OAuth scopes a user pool admits for one app client: `ScopeListType`'s
/// `@length` maximum (`smithy_query(query="shape",shape="ScopeListType")`).
const SCOPE_QUOTA: usize = 50;

/// A `UserPoolId` inside `UserPoolIdType`'s rules: a request refused for the quota never
/// reaches a handler, so no pool has to exist.
const POOL_ID: &str = "us-east-1_scopequotapool";

/// A `ClientId` inside `ClientIdType`'s rules, for the update.
const CLIENT_ID: &str = "1h57kf5cpq17m0eml12EXAMPLE";

/// A `ClientName` inside `ClientNameType`'s rules.
const CLIENT_NAME: &str = "scope-quota-client";

/// The sentence a request past the quota is refused with, over the limit it names.
fn quota_sentence(limit: usize) -> String {
    format!("The limit for user pool total allowed oauth scopes is: {limit}.")
}

/// `count` scopes, each inside `ScopeType`'s `@length` 1..256 and its expression, so what
/// each row turns on is the COUNT alone.
fn scopes(count: usize) -> Vec<String> {
    (1..=count)
        .map(|position| format!("sim-resource-server/scope{position:02}"))
        .collect()
}

/// The two writes that carry `AllowedOAuthScopes`, each asking for `requested` scopes.
fn requests(requested: &[String]) -> Vec<(&'static str, Value)> {
    vec![
        (
            "CreateUserPoolClient",
            json!({
                "UserPoolId": POOL_ID,
                "ClientName": CLIENT_NAME,
                "AllowedOAuthScopes": requested,
            }),
        ),
        (
            "UpdateUserPoolClient",
            json!({
                "UserPoolId": POOL_ID,
                "ClientId": CLIENT_ID,
                "AllowedOAuthScopes": requested,
            }),
        ),
    ]
}

#[tokio::test]
async fn a_request_past_the_scope_quota_is_refused_as_a_quota() {
    let router = router();

    // (case, how many scopes the request asks for)
    let rows: [(&str, usize); 3] = [
        ("one scope past the quota", SCOPE_QUOTA + 1),
        ("ten scopes past the quota", SCOPE_QUOTA + 10),
        ("twice the quota", SCOPE_QUOTA * 2),
    ];
    let expected = quota_sentence(SCOPE_QUOTA);
    for (case, requested) in rows {
        let asked = scopes(requested);
        for (operation, body) in requests(&asked) {
            let (status, payload) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&payload)),
                (400, INVALID_PARAMETER_EXCEPTION),
                "case {case:?} on {operation}: expected a 400 {INVALID_PARAMETER_EXCEPTION}, \
                 got {status} with {payload}"
            );
            let message = error_message(&payload);
            assert_eq!(
                message, expected,
                "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
            );
            // The refusal names the limit and nothing the request carried, so it does not
            // grow with the list it refuses.
            let rendered = payload.to_string();
            assert!(
                !rendered.contains(&asked[0]) && !rendered.contains("validation error"),
                "case {case:?} on {operation}: the refusal must carry none of the submitted \
                 list, got {rendered:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_request_within_the_scope_quota_is_not_refused_for_it() {
    let router = router();

    // The boundary: at the quota, under it and with none at all, nothing about the quota is
    // reported — each request is answered by what it addresses, a pool this suite never
    // created.
    let rows: [(&str, usize); 3] = [
        ("exactly the quota", SCOPE_QUOTA),
        ("one under the quota", SCOPE_QUOTA - 1),
        ("no scope at all", 0),
    ];
    let quota = quota_sentence(SCOPE_QUOTA);
    for (case, requested) in rows {
        for (operation, body) in requests(&scopes(requested)) {
            let (_, payload) = call(&router, operation, &body).await;
            let message = error_message(&payload);
            assert_ne!(
                message, quota,
                "case {case:?} on {operation}: no quota refusal is owed here, got {payload}"
            );
            assert!(
                !message.contains("allowedOAuthScopes"),
                "case {case:?} on {operation}: no clause may name the member, got {payload}"
            );
        }
    }
}

#[tokio::test]
async fn a_request_breaking_another_members_rule_too_is_refused_for_that_member() {
    let router = router();

    // The quota sentence is the whole refusal, so it stands only for a request refused for
    // the quota and nothing else: here the client name is also past its own maximum
    // (`ClientNameType` is `@length` 1..128,
    // `smithy_query(query="shape",shape="ClientNameType")`), which is a refusal of more than
    // the quota reports.
    let body = json!({
        "UserPoolId": POOL_ID,
        "ClientName": "n".repeat(129),
        "AllowedOAuthScopes": scopes(SCOPE_QUOTA + 1),
    });
    let (status, payload) = call(&router, "CreateUserPoolClient", &body).await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, INVALID_PARAMETER_EXCEPTION),
        "expected a 400 {INVALID_PARAMETER_EXCEPTION}, got {status} with {payload}"
    );
    let message = error_message(&payload);
    assert_ne!(
        message,
        quota_sentence(SCOPE_QUOTA),
        "a request breaking another member's rule is not refused for the quota alone, \
         got {payload}"
    );
    assert!(
        message.contains("clientName"),
        "the refusal must report the member that was also broken, got {message:?}"
    );
}
