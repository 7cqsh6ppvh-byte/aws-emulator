// SPDX-License-Identifier: CC0-1.0

//! The axes of this endpoint's body-`@length` refusal class that its siblings do not vary:
//! how far past the bound the value is, which operation and member carried it, and the
//! PUBLISHED bound itself.
//!
//! The rule under test is the one `tests/all/body_schema_refusal.rs` and
//! `tests/all/enum_value_refusal.rs` state: a value a request carries in its BODY that is
//! outside the `@length` bound its target shape declares is refused by the layer AHEAD of the
//! handlers — HTTP 400, the error code [`BAD_REQUEST`] and the one fixed sentence
//! [`INVALID_REQUEST_BODY`], which names neither the member, the value nor the bound — while
//! the same bound broken by a value carried OUTSIDE the body stays the service's own modelled
//! [`VALIDATION`] refusal, naming the member and the requirement.
//!
//! Those suites pin the CLASSES and the depths; this one holds the `@length` class still and
//! adds the axes they leave fixed, sharing their harness rather than restating it:
//!
//! * the SIZE of the overshoot — a value many times past the maximum is the same refusal as
//!   one a single character past it, and still states nothing of the value;
//! * two more members and operations carrying the bound (`description`, and
//!   `CreateAssistantAssociation`'s `clientToken`), so the rule is the shape's and not a
//!   per-operation case;
//! * the published bound ITSELF: a `name` at `Name`'s minimum, one under its maximum and
//!   exactly AT its maximum is ADMITTED and reads back through `GetAssistant`, and one
//!   character more is the body layer's refusal;
//! * the query-string counter-direction on a member whose bound is NOT `NonEmptyString`'s
//!   (`ListAssistants`' `nextToken` targets `NextToken`, `len 1..2048`).
//!
//! Every assertion goes over the wire, signed for `wisdom`: this model is the view of that
//! endpoint the router dispatches that traffic to (see `src/service.rs`).

use serde_json::{json, Value};

use super::body_schema_refusal::{
    call, router, BAD_REQUEST, ID, INVALID_REQUEST_BODY, VALIDATION,
};

/// The published `@length` bounds these rows sit on, each read off the model
/// (`smithy_query(query="shape",shape="Name,Description,ClientToken,NextToken")`): `Name` and
/// `Description` are `len 1..255` with pattern `^[a-zA-Z0-9\s_.,-]+`, `ClientToken`
/// `len 1..4096` with no pattern, and `NextToken` — which `ListAssistants` binds to the query
/// string — `len 1..2048`.
const NAME_MAX: usize = 255;
const DESCRIPTION_MAX: usize = 255;
const CLIENT_TOKEN_MAX: usize = 4096;
const NEXT_TOKEN_MAX: usize = 2048;

/// A filler run of `len` characters every `@pattern` of the members below admits, so a row's
/// only fault is the `@length` bound it was built to break.
fn filler(len: usize) -> String {
    "x".repeat(len)
}

/// One row: the case, the request it makes, and the error code the answer must carry.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
}

/// RULE: how far past the bound the value is, and which operation and member carried it, do
/// not change the refusal — the layer ahead of the handlers answers the one fixed sentence.
#[tokio::test]
async fn the_overshoot_and_the_carrying_member_do_not_change_the_body_refusal() {
    let router = router();

    let rows = vec![
        Row {
            case: "CreateAssistant with a name many times past the Name maximum",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({"name": filler(NAME_MAX * 4), "type": "AGENT"})),
        },
        Row {
            case: "CreateAssistant with a description one past the Description maximum",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({
                "name": "length-axis-description",
                "type": "AGENT",
                "description": filler(DESCRIPTION_MAX + 1)
            })),
        },
        Row {
            case: "CreateAssistant with a clientToken one past the ClientToken maximum",
            method: "POST",
            uri: "/assistants".to_string(),
            body: Some(json!({
                "name": "length-axis-client-token",
                "type": "AGENT",
                "clientToken": filler(CLIENT_TOKEN_MAX + 1)
            })),
        },
        Row {
            case: "CreateAssistantAssociation with a clientToken past its maximum",
            method: "POST",
            uri: format!("/assistants/{ID}/associations"),
            body: Some(json!({
                "associationType": "KNOWLEDGE_BASE",
                "association": {"knowledgeBaseId": ID},
                "clientToken": filler(CLIENT_TOKEN_MAX + 1)
            })),
        },
    ];

    for Row {
        case,
        method,
        uri,
        body,
    } in rows
    {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, BAD_REQUEST),
            "case {case:?}: expected HTTP 400 {BAD_REQUEST:?}, got {status} {code:?} ({parsed})"
        );
        assert_eq!(
            message, INVALID_REQUEST_BODY,
            "case {case:?}: expected the sentence {INVALID_REQUEST_BODY:?}, got {message:?}"
        );
        // Nothing of what was refused reaches the caller ANYWHERE in the answer — not only in
        // the sentence: no member the request carried the value at, no bound, no character of
        // the value and no clause of the constraint it broke, in any member of the body.
        let whole = parsed.to_string();
        for unstated in [
            "name",
            "clientToken",
            "description",
            "validation error",
            "failed to satisfy constraint",
            "255",
            "4096",
            "xxx",
        ] {
            assert!(
                !whole.contains(unstated),
                "case {case:?}: the body refusal discloses nothing of the request, got \
                 {unstated:?} in {whole}"
            );
        }
    }
}

/// RULE: the bound the layer holds a value to is the PUBLISHED one — a name at `Name`'s
/// minimum, one under its maximum and exactly at its maximum are admitted and read back,
/// while one character more is the body layer's refusal.
#[tokio::test]
async fn a_name_at_the_published_bound_is_admitted_and_reads_back() {
    let router = router();

    // (case, the name's length, whether the create is admitted)
    let rows: [(&str, usize, bool); 4] = [
        ("a name at the Name minimum", 1, true),
        ("a name one under the Name maximum", NAME_MAX - 1, true),
        ("a name exactly at the Name maximum", NAME_MAX, true),
        ("a name one past the Name maximum", NAME_MAX + 1, false),
    ];

    for (case, len, admitted) in rows {
        // Each row's name differs in length, so no two rows name the same assistant.
        let name = filler(len);
        let (status, code, message, parsed) = call(
            &router,
            "POST",
            "/assistants",
            Some(&json!({"name": name, "type": "AGENT"})),
        )
        .await;
        if !admitted {
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (400, BAD_REQUEST, INVALID_REQUEST_BODY),
                "case {case:?}: expected the body layer's refusal, got {status} {code:?} \
                 ({parsed})"
            );
            continue;
        }
        assert_eq!(
            (status, code.as_str()),
            (200, ""),
            "case {case:?}: expected the create to be admitted, got {status} {code:?} \
             ({parsed})"
        );
        let assistant_id = parsed
            .pointer("/assistant/assistantId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !assistant_id.is_empty(),
            "case {case:?}: expected a minted assistantId, got {parsed}"
        );

        let (status, code, _, fetched) =
            call(&router, "GET", &format!("/assistants/{assistant_id}"), None).await;
        assert_eq!(
            (status, code.as_str()),
            (200, ""),
            "case {case:?}: expected GetAssistant to answer the created assistant, got \
             {status} {code:?} ({fetched})"
        );
        assert_eq!(
            fetched.pointer("/assistant/name").and_then(Value::as_str),
            Some(name.as_str()),
            "case {case:?}: expected the name read back to be the one created, got {fetched}"
        );
    }
}

/// RULE: the counter-direction holds for a member bound to the QUERY STRING whatever its own
/// bound is — `ListAssistants`' `nextToken` is refused by the service, in its modelled
/// wording, naming the member.
#[tokio::test]
async fn a_query_string_length_refusal_stays_the_services_modelled_one() {
    let router = router();

    // (case, the nextToken's length)
    let rows: [(&str, usize); 2] = [
        ("one character past the NextToken maximum", NEXT_TOKEN_MAX + 1),
        ("many times past the NextToken maximum", NEXT_TOKEN_MAX * 3),
    ];

    for (case, len) in rows {
        let uri = format!("/assistants?nextToken={}", filler(len));
        let (status, code, message, parsed) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
        );
        assert!(
            message.contains("validation error")
                && message.contains("failed to satisfy constraint: ")
                && message.contains("nextToken"),
            "case {case:?}: expected the service's own constraint sentence naming the member, \
             got {message:?}"
        );
        assert_ne!(
            message, INVALID_REQUEST_BODY,
            "case {case:?}: this refusal is not the body layer's, so it may not state that \
             layer's sentence"
        );
    }
}
