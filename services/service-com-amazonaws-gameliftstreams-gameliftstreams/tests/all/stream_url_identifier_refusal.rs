// SPDX-License-Identifier: CC0-1.0

//! How this API refuses a `StreamUrlIdentifier` that names no stream URL.
//!
//! The rule under test, over the whole class of such values rather than one recorded
//! request: the refusal an identifier member gets when it resolves to no ARN of the
//! resource the operation addresses is worded for the CLASS of resource that member
//! names, and the stream-URL class is worded `<Member> is not a valid stream URL
//! ARN` — the member as the model spells it, unquoted, with the resource named the
//! way the API names it to a caller and no ARN resource-type segment in the text.
//! Every other class of this service keeps the generic
//! `'<Member>' is not a valid resource ARN of type '<resource type>'`, which is what
//! makes the two refusals of one request distinguishable by more than a substring.
//!
//! The model (`smithy_query(query="operation", operation="GetStreamUrl,RevokeStreamUrl")`)
//! binds `StreamUrlIdentifier` as an `@httpLabel` `Identifier` — `@required,
//! length 1..128, pattern ^(^[a-zA-Z0-9-]+$)|(^arn:aws:gameliftstreams:…$)$`,
//! documented "Specify a stream URL ID or Amazon Resource Name (ARN)" — so a value
//! that satisfies the shape but names another resource passes the model's own
//! constraints and is refused by the handler with `ValidationException` (HTTP 400).
//!
//! The rows differ along the operation that binds the member (both of them), along the
//! form the value takes (a bare id of no stream-URL form, another resource type's ARN,
//! a stream-URL ARN whose id is not a stream-URL id, an ARN of an unknown resource
//! type, an empty resource path, another Region and account), and — for the control
//! rows — along WHICH member of the same operation carries the bad value.

use serde_json::{json, Value};

use super::stream_workflow::{as_label, call, emulator, ACCOUNT, REGION};

/// The wire error code of this service's input-validation refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The member the stream-URL operations name a stream URL by, as the model spells it.
const STREAM_URL_IDENTIFIER: &str = "StreamUrlIdentifier";

/// An ARN of this service in this Region and account, over the resource path given.
fn arn(resource: &str) -> String {
    format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:{resource}")
}

/// A `RevokeStreamUrl` body naming the default revocation mode.
fn revoke_body() -> Value {
    json!({"RevocationMode": "REVOKE_URL"})
}

/// Assert one answer is a 400 `ValidationException` and return the modelled `Message`
/// it carries.
fn validation_message(case: &str, status: u16, body: &Value) -> String {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} {body}"
    );
    assert_eq!(
        body.get("__type").and_then(Value::as_str),
        Some(VALIDATION_EXCEPTION),
        "case {case:?}: expected a {VALIDATION_EXCEPTION} body, got {body}"
    );
    body.get("Message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no modelled Message member in {body}"))
        .to_string()
}

#[tokio::test]
async fn a_stream_url_identifier_that_names_no_stream_url_is_refused_in_the_services_words() {
    let router = emulator();

    // Every value here satisfies the `Identifier` shape and names no stream URL.
    let values: Vec<(&str, String)> = vec![
        ("a bare id of no stream-URL form", "nope".to_string()),
        ("a stream group ARN", arn("streamgroup/sg-1")),
        ("an application ARN", arn("application/a-1")),
        (
            "a stream-URL ARN whose id is not a stream-URL id",
            arn("streamurl/sg-1/nope"),
        ),
        ("an ARN of an unknown resource type", arn("gamesession/su-1")),
        ("a stream-URL ARN with an empty resource path", arn("streamurl/")),
        (
            "a stream-URL ARN in another Region and account",
            "arn:aws:gameliftstreams:eu-west-1:111122223333:streamurl/sg-1/nope".to_string(),
        ),
    ];

    // Both operations that bind the member, with the stream group named legally so the
    // only value under test is the stream URL's.
    let operations: Vec<(&str, &str, &str, Option<Value>)> = vec![
        ("GetStreamUrl", "GET", "", None),
        ("RevokeStreamUrl", "POST", "/revoke", Some(revoke_body())),
    ];

    let expected = format!("{STREAM_URL_IDENTIFIER} is not a valid stream URL ARN");

    for (operation, method, suffix, body) in &operations {
        for (form, value) in &values {
            let case = format!("{operation} with {form}");
            let (status, got) = call(
                &router,
                method,
                &format!("/streamgroups/sg-1/streamurls/{}{suffix}", as_label(value)),
                body.clone(),
            )
            .await;
            let message = validation_message(&case, status, &got);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the stream-URL wording, got {message:?}"
            );
            assert!(
                !message.contains("resource ARN of type"),
                "case {case:?}: the generic ARN-type wording is another class's, got \
                 {message:?}"
            );
            assert!(
                !message.contains("streamurl"),
                "case {case:?}: the ARN resource-type segment is internal, got {message:?}"
            );
            assert!(
                !message.contains("(Internal ID:"),
                "case {case:?}: a request-validation refusal carries no internal id, got \
                 {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_sibling_stream_group_member_keeps_the_generic_arn_type_wording() {
    let router = emulator();

    // The control for the rule: the `Identifier` label of the SAME two operations
    // names a stream group, whose class is worded the generic way — so the wording is
    // chosen by the resource class and not by the operation.
    let rows: Vec<(String, &str, String, Option<Value>)> = vec![
        (
            "GetStreamUrl with an application ARN as the stream group".to_string(),
            "GET",
            format!(
                "/streamgroups/{}/streamurls/su-1",
                as_label(&arn("application/a-1"))
            ),
            None,
        ),
        (
            "RevokeStreamUrl with an application ARN as the stream group".to_string(),
            "POST",
            format!(
                "/streamgroups/{}/streamurls/su-1/revoke",
                as_label(&arn("application/a-1"))
            ),
            Some(revoke_body()),
        ),
        (
            "RevokeStreamUrl with a bare id of no stream-group form".to_string(),
            "POST",
            "/streamgroups/nope/streamurls/su-1/revoke".to_string(),
            Some(revoke_body()),
        ),
    ];

    for (case, method, path, body) in &rows {
        let (status, got) = call(&router, method, path, body.clone()).await;
        let message = validation_message(case, status, &got);
        assert_eq!(
            message, "'Identifier' is not a valid resource ARN of type 'streamgroup'",
            "case {case:?}: expected the generic ARN-type wording, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_stream_url_identifier_that_can_name_a_stream_url_is_still_resolved() {
    let router = emulator();

    // The other side of the rule: a value that CAN name a stream URL is resolved, so
    // it reports the stream URL missing rather than refusing the value. Both forms the
    // member documents are tried — a bare `su-` id and a stream-URL ARN.
    let rows: Vec<(&str, String)> = vec![
        ("a bare stream-URL id", "su-1AB2C3De4".to_string()),
        ("a stream-URL ARN", as_label(&arn("streamurl/sg-1/su-1AB2C3De4"))),
    ];

    for (form, identifier) in &rows {
        for (operation, method, suffix, body) in [
            ("GetStreamUrl", "GET", "", None),
            ("RevokeStreamUrl", "POST", "/revoke", Some(revoke_body())),
        ] {
            let case = format!("{operation} with {form}");
            let (status, got) = call(
                &router,
                method,
                &format!("/streamgroups/sg-1/streamurls/{identifier}{suffix}"),
                body,
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?}: a resolvable identifier reports the stream URL missing, got \
                 {status} {got}"
            );
        }
    }
}
