// SPDX-License-Identifier: CC0-1.0

//! How the RETRIEVAL and the SESSION-MESSAGE write refuse input outside a constraint this
//! model declares, over the wire, for requests signed for the `wisdom` endpoint identity
//! this model serves.
//!
//! The rule under test: for these two operations EVERY input-constraint refusal is the
//! service's own — HTTP 400 with the error code they declare for input they will not accept
//! (`ValidationException`; `smithy_query(query="operation",operation="Retrieve,SendMessage")`
//! lists `AccessDeniedException`, `ConflictException`, `DependencyFailedException`,
//! `RequestTimeoutException`, `ResourceNotFoundException`, `ServiceQuotaExceededException`,
//! `ThrottlingException` and `ValidationException`, and `BadRequestException` is not among
//! them) — carrying AWS's constraint-violation sentence: the violation count, the value the
//! request submitted where the member is not `@sensitive`, the member path it sat at and the
//! requirement it broke. That holds whichever class the value broke and wherever it
//! travelled, so the layer ahead of the handlers (which states one fixed sentence naming
//! neither member, value nor bound, and which `tests/all/body_schema_refusal.rs` pins for the
//! operations whose own answers come from it) never answers for one of these two.
//!
//! It holds for a bound no walk ahead of the handler reports, too: the `@length` the
//! knowledge source's list of association ids declares on a member of a UNION, and the
//! minimum of one `numberOfResults` is held to although the model snapshot declares no range
//! for it. A request outside either is refused in the same sentence rather than served.
//!
//! The rows differ along what the rule generalises over: the operation, the class broken (a
//! `@length` maximum, a `@length` minimum, an enumerated type's value set, a bound on the
//! VALUE), the SIZE of the overshoot, where the member sits (the body's top level, nested
//! inside a structure and a union), the FORM of the rejected value (an unknown token, a
//! declared value in the wrong case, a long run, an empty string, a collection), how many
//! constraints one request breaks, and whether the member's value is withheld.
//!
//! The harness is the one `tests/all/body_schema_refusal.rs` owns, so both halves of this
//! endpoint's refusal layering are asserted through the same wire path: the same
//! `MultiServiceRouter` the production emulator mounts, with the error code read off
//! `x-amzn-errortype`, which is what a restJson1 client resolves the error shape from.

use serde_json::{json, Value};

use super::body_schema_refusal::{call, router, BAD_REQUEST, ID, VALIDATION};

/// The published bounds these rows sit on, each read off the model
/// (`smithy_query(query="operation",operation="Retrieve,SendMessage")` and
/// `smithy_query(query="shape",shape="SensitiveString")`): `Retrieve.retrievalQuery` targets
/// `NonEmptySensitiveString` (`len 1..4096`, `@sensitive`), `SendMessage.clientToken` targets
/// `ClientToken` (`len 1..4096`) and `TextMessage.value` targets `SensitiveString`
/// (`len 0..25000`, `@sensitive`).
const RETRIEVAL_QUERY_MAX: usize = 4096;
const RETRIEVAL_QUERY_MIN: usize = 1;
const CLIENT_TOKEN_MIN: usize = 1;
const TEXT_MESSAGE_MAX: usize = 25_000;

/// The fewest results `Retrieve` may be asked for. The endpoint's own published bound: the
/// model snapshot declares no range for `RetrievalConfiguration$numberOfResults`
/// (`smithy_query(query="shape",shape="RetrievalConfiguration")` reports the member as a
/// plain `Integer`), and a request asking for fewer is refused naming this minimum.
const NUMBER_OF_RESULTS_MIN: i64 = 1;

/// The `@length` bound the knowledge source's list of association ids declares
/// (`smithy_query(query="shape",shape="KnowledgeSource")`: `assistantAssociationIds` is
/// `len 1..5`).
const ASSOCIATION_IDS_MIN: usize = 1;
const ASSOCIATION_IDS_MAX: usize = 5;

/// Every value `MessageType` admits, as this endpoint lists an admissible set — sorted. The
/// model declares them in an order of its own
/// (`smithy_query(query="shape",shape="MessageType")` reads TEXT, TOOL_USE_RESULT, DATA),
/// which is a fact about the model and not about the type.
const MESSAGE_TYPES: &str = "[DATA, TEXT, TOOL_USE_RESULT]";

/// The `Retrieve` route, whose `assistantId` label this suite never has to resolve: every row
/// is refused before any lookup runs.
fn retrieve_uri() -> String {
    format!("/assistants/{ID}/retrieve")
}

/// The `SendMessage` route, under the same two labels.
fn send_message_uri() -> String {
    format!("/assistants/{ID}/sessions/{ID}/message")
}

/// The retrieval configuration every `Retrieve` row carries, which breaks nothing: one
/// assistant-association id, the only member `KnowledgeSource` declares
/// (`smithy_query(query="shape",shape="RetrievalConfiguration,KnowledgeSource")`).
fn retrieval_configuration() -> Value {
    json!({"knowledgeSource": {"assistantAssociationIds": [ID]}})
}

/// That same configuration asking for `number_of_results` results.
fn retrieval_configuration_of(number_of_results: i64) -> Value {
    json!({
        "knowledgeSource": {"assistantAssociationIds": [ID]},
        "numberOfResults": number_of_results,
    })
}

/// That same configuration naming `count` distinct association ids, with the ids it named.
fn retrieval_configuration_naming(count: usize) -> (Value, Vec<String>) {
    let ids: Vec<String> = (0..count)
        .map(|at| format!("{at:08x}-2222-3333-4444-555555555555"))
        .collect();
    (
        json!({"knowledgeSource": {"assistantAssociationIds": ids}}),
        ids,
    )
}

/// The message every `SendMessage` row carries, which breaks nothing
/// (`smithy_query(query="shape",shape="MessageInput,MessageData,TextMessage")`).
fn text_message(value: &str) -> Value {
    json!({"value": {"text": {"value": value}}})
}

/// One row: the case, the request, and the WHOLE sentence the refusal states.
type Row = (&'static str, &'static str, String, Option<Value>, String);

/// RULE: a value either operation carries outside a constraint its input declares is refused
/// 400 `ValidationException` with AWS's constraint-violation sentence — the violation count,
/// the submitted value where the member is not `@sensitive`, the member path it sat at and
/// the requirement it broke — whichever class it broke and wherever it travelled.
#[tokio::test]
async fn an_input_constraint_violation_is_refused_with_the_aws_constraint_sentence() {
    let router = router();

    let one_past_the_query_maximum = "q".repeat(RETRIEVAL_QUERY_MAX + 1);
    let far_past_the_query_maximum = "q".repeat(RETRIEVAL_QUERY_MAX * 3);
    let one_past_the_text_maximum = "t".repeat(TEXT_MESSAGE_MAX + 1);
    // Built ONCE, so the request and the collection the clause must quote cannot diverge.
    let (one_source_too_many, sources_sent) =
        retrieval_configuration_naming(ASSOCIATION_IDS_MAX + 1);

    let rows: Vec<Row> = vec![
        (
            "Retrieve with a retrievalQuery one character past its maximum",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": one_past_the_query_maximum,
                "retrievalConfiguration": retrieval_configuration(),
            })),
            format!(
                "1 validation error detected: Value at 'retrievalQuery' failed to satisfy \
                 constraint: Member must have length less than or equal to \
                 {RETRIEVAL_QUERY_MAX}"
            ),
        ),
        (
            // How far past the bound the value is is not part of the sentence.
            "Retrieve with a retrievalQuery many times past its maximum",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": far_past_the_query_maximum,
                "retrievalConfiguration": retrieval_configuration(),
            })),
            format!(
                "1 validation error detected: Value at 'retrievalQuery' failed to satisfy \
                 constraint: Member must have length less than or equal to \
                 {RETRIEVAL_QUERY_MAX}"
            ),
        ),
        (
            "Retrieve with an empty retrievalQuery, under its minimum",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "",
                "retrievalConfiguration": retrieval_configuration(),
            })),
            format!(
                "1 validation error detected: Value at 'retrievalQuery' failed to satisfy \
                 constraint: Member must have length greater than or equal to \
                 {RETRIEVAL_QUERY_MIN}"
            ),
        ),
        (
            "SendMessage with a type outside MessageType",
            "POST",
            send_message_uri(),
            Some(json!({"type": "VOICE", "message": text_message("hello")})),
            format!(
                "1 validation error detected: Value 'VOICE' at 'type' failed to satisfy \
                 constraint: Member must satisfy enum value set: {MESSAGE_TYPES}"
            ),
        ),
        (
            "SendMessage with a declared MessageType value in the wrong case",
            "POST",
            send_message_uri(),
            Some(json!({"type": "text", "message": text_message("hello")})),
            format!(
                "1 validation error detected: Value 'text' at 'type' failed to satisfy \
                 constraint: Member must satisfy enum value set: {MESSAGE_TYPES}"
            ),
        ),
        (
            // `clientToken` is not `@sensitive`, so the clause quotes what was sent.
            "SendMessage with an empty clientToken, under its minimum",
            "POST",
            send_message_uri(),
            Some(json!({
                "type": "TEXT",
                "message": text_message("hello"),
                "clientToken": "",
            })),
            format!(
                "1 validation error detected: Value '' at 'clientToken' failed to satisfy \
                 constraint: Member must have length greater than or equal to \
                 {CLIENT_TOKEN_MIN}"
            ),
        ),
        (
            "SendMessage with a text value past its maximum, nested inside a structure and \
             a union",
            "POST",
            send_message_uri(),
            Some(json!({
                "type": "TEXT",
                "message": text_message(&one_past_the_text_maximum),
            })),
            format!(
                "1 validation error detected: Value at 'message.value.text.value' failed to \
                 satisfy constraint: Member must have length less than or equal to \
                 {TEXT_MESSAGE_MAX}"
            ),
        ),
        (
            // A member nested inside the request's configuration structure, and a bound on
            // the VALUE rather than on a length: the clause names the path the request
            // carried it at and the minimum it had to reach.
            "Retrieve asking for no results at all",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": retrieval_configuration_of(0),
            })),
            format!(
                "1 validation error detected: Value '0' at \
                 'retrievalConfiguration.numberOfResults' failed to satisfy constraint: \
                 Member must have value greater than or equal to {NUMBER_OF_RESULTS_MIN}"
            ),
        ),
        (
            "Retrieve asking for a negative number of results",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": retrieval_configuration_of(-7),
            })),
            format!(
                "1 validation error detected: Value '-7' at \
                 'retrievalConfiguration.numberOfResults' failed to satisfy constraint: \
                 Member must have value greater than or equal to {NUMBER_OF_RESULTS_MIN}"
            ),
        ),
        (
            // A COLLECTION outside its bound: the clause quotes the collection the request
            // submitted, which is what AWS states such a bound against.
            "Retrieve naming one knowledge source more than the bound admits",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": one_source_too_many,
            })),
            format!(
                "1 validation error detected: Value '[{}]' at \
                 'retrievalConfiguration.knowledgeSource.assistantAssociationIds' failed to \
                 satisfy constraint: Member must have length less than or equal to \
                 {ASSOCIATION_IDS_MAX}",
                sources_sent.join(", ")
            ),
        ),
        (
            "Retrieve naming no knowledge source at all",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": retrieval_configuration_naming(0).0,
            })),
            format!(
                "1 validation error detected: Value '[]' at \
                 'retrievalConfiguration.knowledgeSource.assistantAssociationIds' failed to \
                 satisfy constraint: Member must have length greater than or equal to \
                 {ASSOCIATION_IDS_MIN}"
            ),
        ),
    ];

    for (case, method, uri, body, expected_message) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
        );
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected {expected_message:?}, got {message:?}"
        );
        assert_ne!(
            code, BAD_REQUEST,
            "case {case:?}: neither operation declares {BAD_REQUEST:?}, got {message:?}"
        );
    }
}

/// RULE: the violation COUNT the sentence opens with is the number of clauses that follow —
/// a request breaking two constraints at once is stated in the one envelope, each clause as
/// the rows above state it alone.
#[tokio::test]
async fn two_violations_of_one_request_are_stated_in_one_envelope() {
    let case = "SendMessage with a type outside MessageType and an empty clientToken";
    let router = router();

    let (status, code, message, parsed) = call(
        &router,
        "POST",
        &send_message_uri(),
        Some(&json!({
            "type": "VOICE",
            "message": text_message("hello"),
            "clientToken": "",
        })),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION),
        "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
    );
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case {case:?}: expected the envelope to count both violations, got {message:?}"
    );
    for clause in [
        format!(
            "Value 'VOICE' at 'type' failed to satisfy constraint: Member must satisfy enum \
             value set: {MESSAGE_TYPES}"
        ),
        format!(
            "Value '' at 'clientToken' failed to satisfy constraint: Member must have length \
             greater than or equal to {CLIENT_TOKEN_MIN}"
        ),
    ] {
        assert!(
            message.contains(&clause),
            "case {case:?}: expected the envelope to state {clause:?}, got {message:?}"
        );
    }
}

/// One withholding row: the case, the request, the value the request submitted at the member
/// under test, and whether the refusal's clause may quote that value at all.
type WithholdingRow<'r> = (
    &'static str,
    &'static str,
    String,
    Option<Value>,
    &'r str,
    bool,
);

/// RULE: a refusal of a member this model marks `@sensitive` states the member path and the
/// requirement and withholds the bytes the caller sent — at the top level and nested inside a
/// structure and a union alike — while a member the model does not mark is quoted back.
#[tokio::test]
async fn a_sensitive_member_is_refused_without_its_value() {
    let router = router();

    let long_query = "q".repeat(RETRIEVAL_QUERY_MAX + 1);
    let long_text = "t".repeat(TEXT_MESSAGE_MAX + 1);
    let short_token = "";

    // (case, method, uri, body, the value submitted, whether the clause may quote it)
    let rows: Vec<WithholdingRow> = vec![
        (
            "Retrieve's @sensitive retrievalQuery",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": long_query.clone(),
                "retrievalConfiguration": retrieval_configuration(),
            })),
            long_query.as_str(),
            false,
        ),
        (
            "SendMessage's @sensitive text value, nested inside a structure and a union",
            "POST",
            send_message_uri(),
            Some(json!({"type": "TEXT", "message": text_message(&long_text)})),
            long_text.as_str(),
            false,
        ),
        (
            "SendMessage's clientToken, which the model does not mark @sensitive",
            "POST",
            send_message_uri(),
            Some(json!({
                "type": "TEXT",
                "message": text_message("hello"),
                "clientToken": short_token,
            })),
            short_token,
            true,
        ),
    ];

    for (case, method, uri, body, submitted, quoted) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION),
            "case {case:?}: expected HTTP 400 {VALIDATION:?}, got {status} {code:?} ({parsed})"
        );
        assert_eq!(
            message.contains(&format!("Value '{submitted}' at ")),
            quoted,
            "case {case:?}: expected the clause to quote the submitted value: {quoted}, got \
             {message:?}"
        );
        // Nothing of a withheld value reaches the caller ANYWHERE in the answer, not only in
        // the sentence.
        if !quoted {
            let head = &submitted[..64];
            assert!(
                !parsed.to_string().contains(head),
                "case {case:?}: a @sensitive member's value must not travel back in the \
                 refusal, got a body of {} characters",
                parsed.to_string().chars().count()
            );
        }
    }
}

/// RULE: a value every constraint the model declares admits is NOT refused as a constraint
/// violation — the controls for the rows above, at each published bound and at every value
/// `MessageType` declares.
#[tokio::test]
async fn a_value_the_model_admits_is_not_refused_as_a_constraint_violation() {
    let router = router();

    // (case, method, uri, body)
    let rows: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "Retrieve with a retrievalQuery exactly at its maximum",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "q".repeat(RETRIEVAL_QUERY_MAX),
                "retrievalConfiguration": retrieval_configuration(),
            })),
        ),
        (
            "Retrieve with a retrievalQuery exactly at its minimum",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "q".repeat(RETRIEVAL_QUERY_MIN),
                "retrievalConfiguration": retrieval_configuration(),
            })),
        ),
        (
            "Retrieve asking for exactly the fewest results it may be asked for",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": retrieval_configuration_of(NUMBER_OF_RESULTS_MIN),
            })),
        ),
        (
            "Retrieve naming exactly as many knowledge sources as the bound admits",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": retrieval_configuration_naming(
                    ASSOCIATION_IDS_MAX,
                ).0,
            })),
        ),
        (
            "Retrieve naming exactly as few knowledge sources as the bound admits",
            "POST",
            retrieve_uri(),
            Some(json!({
                "retrievalQuery": "escalation",
                "retrievalConfiguration": retrieval_configuration_naming(
                    ASSOCIATION_IDS_MIN,
                ).0,
            })),
        ),
        (
            "SendMessage with the MessageType value TEXT",
            "POST",
            send_message_uri(),
            Some(json!({"type": "TEXT", "message": text_message("hello")})),
        ),
        (
            "SendMessage with the MessageType value DATA",
            "POST",
            send_message_uri(),
            Some(json!({"type": "DATA", "message": {"value": {"data": {"a": 1}}}})),
        ),
        (
            "SendMessage with the MessageType value TOOL_USE_RESULT",
            "POST",
            send_message_uri(),
            Some(json!({
                "type": "TOOL_USE_RESULT",
                "message": {"value": {"data": {"a": 1}}},
            })),
        ),
        (
            "SendMessage with a clientToken exactly at its minimum",
            "POST",
            send_message_uri(),
            Some(json!({
                "type": "TEXT",
                "message": text_message("hello"),
                "clientToken": "c".repeat(CLIENT_TOKEN_MIN),
            })),
        ),
        (
            "SendMessage with a text value exactly at its maximum",
            "POST",
            send_message_uri(),
            Some(json!({
                "type": "TEXT",
                "message": text_message(&"t".repeat(TEXT_MESSAGE_MAX)),
            })),
        ),
    ];

    for (case, method, uri, body) in rows {
        let (status, code, message, parsed) = call(&router, method, &uri, body.as_ref()).await;
        assert_ne!(
            code, VALIDATION,
            "case {case:?}: a value the model admits must not be refused as a constraint \
             violation, got HTTP {status} {code:?} {message:?} ({parsed})"
        );
        assert_ne!(
            status, 400,
            "case {case:?}: a value the model admits must not be refused 400, got {code:?} \
             {message:?} ({parsed})"
        );
    }
}
