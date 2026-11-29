// SPDX-License-Identifier: CC0-1.0

//! What a write whose `AllowedPattern` is no regular expression is refused with, end to end
//! over the front door.
//!
//! RULE under test: **an `AllowedPattern` the service cannot read as a regular expression is
//! refused with the one fixed sentence naming the request member whose expression could not be
//! read — "The syntax of the allowedPattern parameter is invalid." — carrying nothing of the
//! request: neither the expression nor any account of what is wrong with it.** The reason an
//! expression would not compile belongs to the regular-expression engine of whoever evaluates
//! it, so a client that displays or matches the text reads one sentence for the whole class.
//!
//! The modelled class is `InvalidAllowedPatternException`, "the request doesn't meet the
//! regular expression requirement" (`smithy_query(query="operation",
//! operation="PutParameter")`). The rows differ along WHICH way the expression is not one — an
//! unclosed class, an unclosed group, a repetition with no expression to repeat, a reversed
//! class range, an impossible repetition count — rather than the single expression a recorded
//! unit happened to send.
//!
//! The two refusals of this operation that are about expressions mean opposite things, so both
//! are driven here: a well-formed pattern the VALUE fails is the value's fault and is reported
//! as the pattern mismatch it is, and a value that satisfies it is served.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body. Nothing reaches into the
//! state struct: every refusal is followed by the read that shows nothing was stored.

use serde_json::json;

use crate::parameter_store::{call, error_code, error_message, router};

/// The modelled class a pattern that is no regular expression is refused as (httpError 400,
/// awsQueryError `InvalidAllowedPatternException`).
const INVALID_PATTERN: &str = "InvalidAllowedPatternException";

/// The one sentence that refusal carries.
const INVALID_PATTERN_MESSAGE: &str = "The syntax of the allowedPattern parameter is invalid.";

/// A pattern the service cannot read is refused with the one sentence, and stores nothing.
#[tokio::test]
async fn an_unreadable_allowed_pattern_states_only_that_its_syntax_is_invalid() {
    let router = router();

    // (case, the expression the put carries)
    let unreadable: &[(&str, &str)] = &[
        ("an unclosed character class", "^[0-9+$"),
        ("an unclosed group", "^([0-9]+$"),
        ("a repetition with nothing to repeat", "*"),
        ("a reversed class range", "^[z-a]$"),
        ("a repetition whose bounds cannot be met", "^a{2,1}$"),
        ("a dangling escape", r"^\"),
    ];

    for (index, (case, pattern)) in unreadable.iter().enumerate() {
        let name = format!("/allowedpattern/unreadable/{index}");
        let (status, body) = call(
            &router,
            "PutParameter",
            &json!({
                "Name": name,
                "Type": "String",
                "Value": "anything",
                "AllowedPattern": pattern,
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (
                400,
                INVALID_PATTERN.to_string(),
                INVALID_PATTERN_MESSAGE.to_string()
            ),
            "case {case:?} ({pattern}): expected the one syntax sentence, got {status} {body}"
        );
        // Fixed text: neither the expression nor the parameter it was sent for is in it.
        let message = error_message(&body);
        assert!(
            !message.contains(pattern) && !message.contains(&name),
            "case {case:?}: the sentence carries nothing of the request, got {message:?}"
        );
        let (status, read) = call(&router, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (400, "ParameterNotFound"),
            "case {case:?}: the refused put must store nothing, got {status} {read}"
        );
    }
}

/// A pattern the service CAN read is a different matter: a value that fails it is refused as
/// the value's own fault, and one that satisfies it is served — so the sentence above belongs
/// to the expression and not to every pattern.
#[tokio::test]
async fn a_readable_pattern_judges_the_value_instead() {
    let router = router();
    let pattern = r"^[0-9]+$";

    let (status, refused) = call(
        &router,
        "PutParameter",
        &json!({
            "Name": "/allowedpattern/readable/mismatch",
            "Type": "String",
            "Value": "not-a-number",
            "AllowedPattern": pattern,
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ParameterPatternMismatchException"),
        "case \"a value the pattern rejects\": expected the value to be refused, got {status} \
         {refused}"
    );
    assert_ne!(
        error_message(&refused),
        INVALID_PATTERN_MESSAGE,
        "case \"a value the pattern rejects\": the expression is readable, so the syntax \
         sentence must not be used, got {refused}"
    );

    let name = "/allowedpattern/readable/served";
    let (status, served) = call(
        &router,
        "PutParameter",
        &json!({
            "Name": name,
            "Type": "String",
            "Value": "100",
            "AllowedPattern": pattern,
        }),
    )
    .await;
    assert_eq!(
        (status, served["Version"].as_i64()),
        (200, Some(1)),
        "case \"a value the pattern accepts\": expected the put to be served, got {status} \
         {served}"
    );
    let (status, read) = call(&router, "GetParameter", &json!({ "Name": name })).await;
    assert_eq!(
        (status, read["Parameter"]["Value"].as_str()),
        (200, Some("100")),
        "case \"a value the pattern accepts\": expected the value to read back, got {status} \
         {read}"
    );
}
