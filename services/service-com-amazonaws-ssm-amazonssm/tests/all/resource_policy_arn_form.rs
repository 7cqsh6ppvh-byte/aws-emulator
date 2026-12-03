// SPDX-License-Identifier: CC0-1.0

//! The FORM of the `ResourceArn` a resource-policy call carries, read before any resource is.
//!
//! RULE: a `ResourceArn` naming a PARAMETER is an ARN only up to the 1011 characters a
//! parameter's fully qualified name may have, the ARN prefix that precedes it included — "the
//! maximum length for a parameter name that you specify is 1011 characters. This count of 1011
//! characters includes the characters in the ARN that precede the name you specify"
//! (`smithy_query(query="doc",shape="PutParameterRequest",member="Name")`). A longer value
//! names no parameter Parameter Store could ever hold, so every one of the three
//! resource-policy calls refuses it as the malformed input it is — 400 `ValidationException`
//! with `Invalid arn: <arn>` — instead of reading it as a parameter that happens not to exist.
//!
//! The rows span what the rule generalises over: WHICH of the three calls carries the ARN,
//! and WHERE the ARN sits relative to that bound (at it, one character past it, far past it,
//! and up to the modelled ceiling of `ResourceArnString`). The other direction is pinned too:
//! an ARN at or under the bound is answered about the RESOURCE — the not-found of a parameter
//! this account does not hold — so the form check refuses nothing the service resolves.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router, ACCOUNT, REGION};

/// The most characters a parameter's fully qualified name may have, the ARN prefix included
/// (`crate::…`'s source is the member doc quoted in this file's header).
const MAX_PARAMETER_ARN_CHARS: usize = 1011;

/// The modelled ceiling of `ResourceArnString`
/// (`smithy_query(query="shape",shape="ResourceArnString")`: `length 20..2048`), so a row can
/// sit inside the modelled band and outside the published one.
const MAX_RESOURCE_ARN_CHARS: usize = 2048;

/// A `PolicyId` of the form a delete addresses a policy by, so a row about the ARN breaks
/// nothing else.
const A_POLICY_ID: &str = "00000000-0000-4000-8000-000000000000";

/// A parameter ARN of exactly `length` characters: the prefix every parameter of this
/// endpoint is addressed under, then a name padded to that length.
fn parameter_arn_of_length(length: usize) -> String {
    let prefix = format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter/probe-");
    assert!(
        prefix.len() < length,
        "a parameter ARN of {length} characters cannot be built from a {} character prefix",
        prefix.len()
    );
    let arn = format!("{prefix}{}", "a".repeat(length - prefix.len()));
    assert_eq!(arn.chars().count(), length, "the padded ARN is {length} characters");
    arn
}

/// A policy document the resource-policy plane reads, so a row about the ARN is not refused
/// for its document instead.
fn a_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": "arn:aws:iam::111122223333:root" },
            "Action": "ssm:GetParameter",
            "Resource": "*",
        }],
    })
    .to_string()
}

/// The three calls that carry a `ResourceArn`, each with the rest of its request filled in.
fn calls(resource_arn: &str, policy_hash: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "PutResourcePolicy",
            json!({ "ResourceArn": resource_arn, "Policy": a_policy() }),
        ),
        (
            "GetResourcePolicies",
            json!({ "ResourceArn": resource_arn }),
        ),
        (
            "DeleteResourcePolicy",
            json!({
                "ResourceArn": resource_arn,
                "PolicyId": A_POLICY_ID,
                "PolicyHash": policy_hash,
            }),
        ),
    ]
}

/// RULE: a parameter ARN past the published maximum is refused as a malformed ARN by every
/// one of the three calls.
#[tokio::test]
async fn a_parameter_arn_past_the_published_maximum_is_not_an_arn() {
    let router = router();
    let policy_hash = "f".repeat(64);

    // (case, the ARN the call carries)
    let rows: Vec<(&str, String)> = vec![
        (
            "one character past the published maximum",
            parameter_arn_of_length(MAX_PARAMETER_ARN_CHARS + 1),
        ),
        (
            "well past it, inside the modelled band",
            parameter_arn_of_length((MAX_PARAMETER_ARN_CHARS + MAX_RESOURCE_ARN_CHARS) / 2),
        ),
        (
            "at the modelled ceiling of the member",
            parameter_arn_of_length(MAX_RESOURCE_ARN_CHARS),
        ),
    ];

    for (case, resource_arn) in &rows {
        for (operation, body) in calls(resource_arn, &policy_hash) {
            let (status, response) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ValidationException"),
                "case {case:?} on {operation}: expected 400 ValidationException, got {status} \
                 {response}"
            );
            let expected = format!("Invalid arn: {resource_arn}");
            let stated = error_message(&response);
            assert_eq!(
                stated, expected,
                "case {case:?} on {operation}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}

/// The other direction: an ARN at or under the published maximum is answered about the
/// RESOURCE, so the form check refuses nothing the service resolves.
#[tokio::test]
async fn a_parameter_arn_at_the_published_maximum_is_answered_about_the_parameter() {
    let router = router();
    let policy_hash = "f".repeat(64);

    // (case, the ARN the call carries)
    let rows: Vec<(&str, String)> = vec![
        (
            "exactly at the published maximum",
            parameter_arn_of_length(MAX_PARAMETER_ARN_CHARS),
        ),
        (
            "one character under it",
            parameter_arn_of_length(MAX_PARAMETER_ARN_CHARS - 1),
        ),
        (
            "a parameter ARN of an ordinary length",
            parameter_arn_of_length(80),
        ),
    ];

    for (case, resource_arn) in &rows {
        for (operation, body) in calls(resource_arn, &policy_hash) {
            let (status, response) = call(&router, operation, &body).await;
            let code = error_code(&response);
            assert_eq!(
                (status, code.as_str()),
                (400, "ResourceNotFoundException"),
                "case {case:?} on {operation}: an ARN the service resolves is answered about \
                 the parameter, got {status} {response}"
            );
            let stated = error_message(&response);
            assert_eq!(
                stated,
                format!("Parameter {resource_arn} not found"),
                "case {case:?} on {operation}: expected the parameter's own not-found, got \
                 {stated:?}"
            );
        }
    }
}
