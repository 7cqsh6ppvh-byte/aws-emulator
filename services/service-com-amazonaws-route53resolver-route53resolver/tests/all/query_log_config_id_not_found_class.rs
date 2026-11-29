// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CLASS a query-logging call is refused with when the
//! `ResolverQueryLogConfigId` it names resolves to nothing.
//!
//! The rule under test: an operation that resolves one of this service's own
//! resource ids refuses a well-formed id the store holds no resource under as a
//! resource the caller cannot ADDRESS — HTTP 400 `ResourceNotFoundException`,
//! that fault's coded sentence and the type of the missing resource — while
//! `InvalidParameterException` and the boundary validator's `ValidationException`
//! are for a member whose VALUE breaks a modelled constraint. The two are
//! different faults: a caller that cannot address a configuration creates or
//! waits for one, a caller whose request is malformed fixes the request.
//!
//! The rows differ along what the rule generalises over: WHICH operation
//! resolves the id (a write that makes an association, a read, a delete), and
//! the form and length of the id that resolves to nothing — the form this
//! service mints, the form of another of its resources, no Resolver form at all,
//! a near miss of a stored id, an id differing from a stored one only by case,
//! and both published bounds of the modelled `ResourceId`'s length 1..64
//! (`smithy_query(query="shape",shape="ResourceId")`). The contrast rows take
//! that same length one step past each bound.
//!
//! Every case goes over the wire the service actually speaks (awsJson1_1,
//! `POST /` with `X-Amz-Target: Route53Resolver.<OperationName>`), through the
//! shared [`super::harness`].

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::harness::{call, emulator, error_type, ok, string_member, traced_message};
use super::resolver_query_log_config_associations::{association_count, config_id};

/// A VPC of the account every associate row names, so a refusal is about the
/// configuration the request could not address and never about the VPC.
const HELD_VPC: &str = "vpc-0123456789abcdef0";

/// The sentence a configuration the store holds nothing under is refused with:
/// fixed text behind that fault's own service error code, naming no id.
const CONFIG_GONE_SENTENCE: &str =
    "[RSLVR-01601] The specified query logging configuration doesn't exist.";

/// The modelled resource type a missing query logging configuration is named
/// by.
const CONFIG_RESOURCE_TYPE: &str = "ResolverQueryLogConfig";

/// One path that resolves a `ResolverQueryLogConfigId`: the operation and the
/// request body naming the id it is driven with.
struct Path {
    operation: &'static str,
    body: fn(&str) -> Value,
}

/// Each operation that resolves a `ResolverQueryLogConfigId`.
const PATHS: &[Path] = &[
    Path {
        operation: "AssociateResolverQueryLogConfig",
        body: |id| json!({ "ResolverQueryLogConfigId": id, "ResourceId": HELD_VPC }),
    },
    Path {
        operation: "GetResolverQueryLogConfig",
        body: |id| json!({ "ResolverQueryLogConfigId": id }),
    },
    Path {
        operation: "DeleteResolverQueryLogConfig",
        body: |id| json!({ "ResolverQueryLogConfigId": id }),
    },
];

/// Ids that are well formed for the modelled `ResourceId` (length 1..64) and
/// that no create ever minted, spanning the forms and lengths one takes.
///
/// `stored` is the id of a configuration the store DOES hold, so a row can be a
/// near miss of it.
fn unknown_ids(stored: &str) -> Vec<(String, String)> {
    vec![
        (
            "the id form this service mints".to_string(),
            "rqlc-0123456789abcdef0".to_string(),
        ),
        (
            "the id form of an association".to_string(),
            "rqlca-0123456789abcdef0".to_string(),
        ),
        (
            "the id form of a Resolver rule".to_string(),
            "rslvr-rr-0123456789abcdef0".to_string(),
        ),
        ("no Resolver form at all".to_string(), "not-a-config-id".to_string()),
        (
            "a near miss of a stored id".to_string(),
            stored[..stored.len() - 1].to_string(),
        ),
        (
            "a stored id in upper case".to_string(),
            stored.to_uppercase(),
        ),
        (
            "the shortest ResourceId (length 1)".to_string(),
            "c".to_string(),
        ),
        (
            "the longest ResourceId (length 64)".to_string(),
            "c".repeat(64),
        ),
    ]
}

/// Every operation that resolves a `ResolverQueryLogConfigId` reports an id the
/// store holds no configuration under as a MISSING RESOURCE: HTTP 400,
/// `ResourceNotFoundException`, the fault's coded sentence closed with the trace
/// clause of the request, and the type of the resource that is missing — and the
/// refusal writes nothing.
#[tokio::test]
async fn every_path_reports_an_unknown_config_id_as_a_missing_resource() {
    let router = emulator();
    router.hold_vpcs([HELD_VPC]);
    // A configuration the store DOES hold, so every row is about the one id that
    // resolves to nothing rather than about an empty store.
    let stored = config_id(&router, "known-config").await;

    let mut sentences: BTreeSet<String> = BTreeSet::new();
    for (id_case, unknown) in unknown_ids(&stored) {
        assert!(
            !unknown.is_empty() && unknown.len() <= 64,
            "case {id_case:?}: the id must satisfy the modelled length 1..64, it is {} characters",
            unknown.len()
        );
        assert_ne!(
            unknown, stored,
            "case {id_case:?}: the id must name no stored configuration"
        );

        for path in PATHS {
            let operation = path.operation;
            let case = format!("{id_case} / {operation}");
            let (status, parsed) = call(&router, operation, (path.body)(&unknown)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status}: {parsed}"
            );
            let answered = error_type(&parsed);
            assert!(
                answered.contains("ResourceNotFoundException"),
                "case {case:?}: expected ResourceNotFoundException, got {answered:?}: {parsed}"
            );
            assert!(
                !answered.contains("InvalidParameterException"),
                "case {case:?}: an id the store holds nothing under is not a parameter \
                 violation, got {answered:?}: {parsed}"
            );
            assert!(
                parsed.get("FieldName").is_none(),
                "case {case:?}: a missing resource names no member at fault, got {parsed}"
            );
            assert_eq!(
                string_member(&parsed, "ResourceType"),
                CONFIG_RESOURCE_TYPE,
                "case {case:?}: expected ResourceType {CONFIG_RESOURCE_TYPE}, got {parsed}"
            );

            let message = string_member(&parsed, "Message");
            let (stated, _) = traced_message(&message).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the refusal must close with the trace clause of the request, \
                     got {message:?}"
                )
            });
            assert_eq!(
                stated, CONFIG_GONE_SENTENCE,
                "case {case:?}: expected the sentence {CONFIG_GONE_SENTENCE:?}, got {message:?}"
            );
            sentences.insert(stated.to_string());
        }
    }

    // The sentence names nothing of the request, so every row above states
    // exactly the same one.
    assert_eq!(
        sentences.len(),
        1,
        "every unresolvable id must state the one fixed sentence, got {sentences:?}"
    );

    // Nothing was written by any refusal: no association exists, and the stored
    // configuration is still there with no VPC on it.
    let listed = ok(&router, "ListResolverQueryLogConfigAssociations", json!({})).await;
    assert_eq!(
        listed.get("TotalCount").and_then(Value::as_i64),
        Some(0),
        "a refused associate must write no association, got {listed}"
    );
    assert_eq!(
        association_count(&router, &stored).await,
        0,
        "the stored configuration must count no association after the refusals"
    );
    let read = ok(
        &router,
        "GetResolverQueryLogConfig",
        json!({ "ResolverQueryLogConfigId": stored.clone() }),
    )
    .await;
    assert_eq!(
        read.get("ResolverQueryLogConfig")
            .map(|config| string_member(config, "Id")),
        Some(stored),
        "the stored configuration must still read back, got {read}"
    );
}

/// A `ResolverQueryLogConfigId` OUTSIDE the modelled length is a different
/// fault: the request is malformed, so it is refused as a constraint violation
/// and never as a missing resource — which is what makes the rule above about
/// ids that are well formed and merely unknown.
#[tokio::test]
async fn a_config_id_outside_the_modelled_length_is_not_reported_as_a_missing_resource() {
    let router = emulator();
    router.hold_vpcs([HELD_VPC]);

    for (id_case, malformed) in [
        ("empty, which length 1..64 excludes", String::new()),
        ("one character past the maximum", "c".repeat(65)),
        ("far past the maximum", "c".repeat(200)),
    ] {
        for path in PATHS {
            let operation = path.operation;
            let case = format!("{id_case} / {operation}");
            let (status, parsed) = call(&router, operation, (path.body)(&malformed)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status}: {parsed}"
            );
            let answered = error_type(&parsed);
            assert!(
                !answered.contains("ResourceNotFoundException"),
                "case {case:?}: a value outside the modelled constraint is not a missing \
                 resource, got {answered:?}: {parsed}"
            );
            assert!(
                answered.contains("ValidationException"),
                "case {case:?}: expected ValidationException, got {answered:?}: {parsed}"
            );
        }
    }
}
