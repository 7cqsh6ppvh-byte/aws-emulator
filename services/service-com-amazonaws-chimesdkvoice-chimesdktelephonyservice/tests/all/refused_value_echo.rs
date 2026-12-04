// SPDX-License-Identifier: CC0-1.0

//! What a constraint refusal of this service QUOTES: the value the request carried, however
//! long it was.
//!
//! The rule, over the whole surface rather than one request: a value outside a bound its
//! member declares is refused with the counted validation report, and the clause's value half
//! is the bytes the caller submitted — byte for byte, with no ceiling of the server's own
//! applied to it and no marker standing in for the rest of it. The message is the only place
//! the server reports the offending input back, so a caller comparing the echo against what
//! it sent must find its own value there.
//!
//! The table below spans what the rule generalises over: the operation, the member, the form
//! the value reached the server in (a body member and a URI label), the declared maximum it
//! broke (256 and 1024), the length of the value (just past the bound, far past it), its
//! encoding (ASCII and multi-byte characters, which the bound counts as characters while the
//! server's own ceiling counted bytes) and the number of violations one request states. Two
//! edges are pinned beside it: the declared maximum ITSELF is admitted, and a value the
//! validating walk withholds — a member the model marks `@sensitive` — is still quoted by
//! nothing at all.
//!
//! The harness is the sibling suites' (`crate::voice_connector_lifecycle`): one shared
//! engine, the service, and the router dispatching signed restJson1 requests to it, so
//! routing, deserialization, the modelled constraints and the response envelope are all
//! exercised.

use serde_json::{json, Value};

use crate::voice_connector_lifecycle::{call, emulator, Reply, MODELLED_RULE_CLASS};

/// A `VoiceConnectorId` inside the pattern its shape declares (`^([a-z0-9]{21,22}|<uuid>)$`,
/// `smithy_query(query="operation", operation="StartVoiceToneAnalysisTask")`), so a case
/// below breaks only the rule it is about. It names no stored connector, which the
/// input-validation layer runs ahead of.
const WELL_FORMED_CONNECTOR_ID: &str = "abcdef0123456789abcde";

/// The only value `LanguageCode` admits, so naming it breaks no rule of its own.
/// Source: `smithy_query(query="shape", shape="LanguageCode")`.
const LANGUAGE_CODE: &str = "en-US";

/// `NonEmptyString256`'s declared maximum — the shape `TransactionId` and
/// `VoiceToneAnalysisTaskId` target (`@length(min: 1, max: 256)`).
/// Source: `smithy_query(query="operation",
/// operation="StartVoiceToneAnalysisTask,StopVoiceToneAnalysisTask")`.
const NON_EMPTY_STRING_256_MAX: usize = 256;

/// `VoiceProfileDomainName`'s declared maximum (`@length(min: 1, max: 256)`).
/// Source: `smithy_query(query="operation", operation="CreateVoiceProfileDomain")`.
const DOMAIN_NAME_MAX: usize = 256;

/// `VoiceProfileDomainDescription`'s declared maximum (`@length(min: 0, max: 1024)`).
/// Source: `smithy_query(query="operation", operation="CreateVoiceProfileDomain")`.
const DOMAIN_DESCRIPTION_MAX: usize = 1024;

/// `Arn`'s declared maximum (`@length(min: 1, max: 1024)`), the shape a domain's `KmsKeyArn`
/// targets — and the model marks it `@sensitive`.
/// Source: `smithy_query(query="shape", shape="Arn")`.
const ARN_MAX: usize = 1024;

/// A `KmsKeyArn` inside the expression `Arn` declares, so an encryption configuration a case
/// only needs to be well formed breaks no rule of its own.
const WELL_FORMED_KEY_ARN: &str = "arn:aws:kms:us-east-1:000000000000:key/abcd1234";

/// The marker the framework's own constraint walk puts in place of the bytes it dropped. Wire
/// text AWS never emits, so no message of this service may carry it.
const ELISION_MARKER: &str = " bytes]";

/// The `message` member of a refusal body, which is where the validation report travels.
fn report(reply: &Reply, case: &str) -> String {
    reply.json(case)["message"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a lowercase `message` member, got {}",
                reply.json(case)
            )
        })
        .to_string()
}

/// `count` of `unit` as a string of one repeated character — the submitted value a case is
/// about, built here rather than pasted, so a row states the LENGTH it is testing.
fn repeated(unit: &str, count: usize) -> String {
    unit.repeat(count)
}

/// The report a single over-long value is refused with.
fn too_long(value: &str, path: &str, max: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{path}' failed to satisfy \
         constraint: Member must have length less than or equal to {max}"
    )
}

/// One row: the request, and the whole report it must be refused with.
struct Row {
    case: String,
    method: &'static str,
    path: String,
    body: Option<Value>,
    expected: String,
}

/// The encryption configuration a domain create must carry, with `arn` as its key.
fn encryption(arn: &str) -> Value {
    json!({ "KmsKeyArn": arn })
}

/// Start a voice tone analysis task on the well-formed connector id, with `transaction` as
/// the transaction analysed.
fn start_task_body(transaction: &str) -> Value {
    json!({ "TransactionId": transaction, "LanguageCode": LANGUAGE_CODE })
}

/// RULE: the clause quotes the value the request carried, in full, whatever the operation,
/// the member, the form it arrived in, the bound it broke or its length.
#[tokio::test]
async fn a_refused_value_is_quoted_exactly_as_submitted() {
    let router = emulator();

    // Just past the bound, far past it, and multi-byte: `@length` counts a string's
    // characters, while the ceiling this rule exists to undo counted bytes, so a value of
    // 300 two-byte characters is both over the bound and well over that ceiling.
    let past_by_one = repeated("a", NON_EMPTY_STRING_256_MAX + 1);
    let far_past = repeated("b", 1000);
    let multi_byte = repeated("é", 300);
    let label_past_by_one = repeated("k", NON_EMPTY_STRING_256_MAX + 1);
    let label_far_past = repeated("z", 600);
    let over_long_name = repeated("n", DOMAIN_NAME_MAX + 1);
    let over_long_description = repeated("d", DOMAIN_DESCRIPTION_MAX + 1);

    let rows: Vec<Row> = vec![
        Row {
            case: format!(
                "a body member one character past its maximum ({} characters)",
                past_by_one.chars().count()
            ),
            method: "POST",
            path: format!("/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/voice-tone-analysis-tasks"),
            body: Some(start_task_body(&past_by_one)),
            expected: too_long(&past_by_one, "transactionId", NON_EMPTY_STRING_256_MAX),
        },
        Row {
            case: format!(
                "a body member far past its maximum ({} characters)",
                far_past.chars().count()
            ),
            method: "POST",
            path: format!("/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/voice-tone-analysis-tasks"),
            body: Some(start_task_body(&far_past)),
            expected: too_long(&far_past, "transactionId", NON_EMPTY_STRING_256_MAX),
        },
        Row {
            case: format!(
                "a body member of {} multi-byte characters ({} bytes)",
                multi_byte.chars().count(),
                multi_byte.len()
            ),
            method: "POST",
            path: format!("/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/voice-tone-analysis-tasks"),
            body: Some(start_task_body(&multi_byte)),
            expected: too_long(&multi_byte, "transactionId", NON_EMPTY_STRING_256_MAX),
        },
        Row {
            case: format!(
                "a URI label one character past its maximum ({} characters)",
                label_past_by_one.chars().count()
            ),
            method: "POST",
            path: format!(
                "/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/voice-tone-analysis-tasks/\
                 {label_past_by_one}?operation=stop"
            ),
            body: None,
            expected: too_long(
                &label_past_by_one,
                "voiceToneAnalysisTaskId",
                NON_EMPTY_STRING_256_MAX,
            ),
        },
        Row {
            case: format!(
                "a URI label far past its maximum ({} characters)",
                label_far_past.chars().count()
            ),
            method: "POST",
            path: format!(
                "/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/voice-tone-analysis-tasks/\
                 {label_far_past}?operation=stop"
            ),
            body: None,
            expected: too_long(
                &label_far_past,
                "voiceToneAnalysisTaskId",
                NON_EMPTY_STRING_256_MAX,
            ),
        },
        Row {
            case: format!(
                "a name one character past its maximum ({} characters)",
                over_long_name.chars().count()
            ),
            method: "POST",
            path: "/voice-profile-domains".to_string(),
            body: Some(json!({
                "Name": over_long_name,
                "ServerSideEncryptionConfiguration": encryption(WELL_FORMED_KEY_ARN),
            })),
            expected: too_long(&over_long_name, "name", DOMAIN_NAME_MAX),
        },
        Row {
            case: format!(
                "a member whose maximum is {DOMAIN_DESCRIPTION_MAX}, one character past it"
            ),
            method: "POST",
            path: "/voice-profile-domains".to_string(),
            body: Some(json!({
                "Name": "a-domain",
                "Description": over_long_description,
                "ServerSideEncryptionConfiguration": encryption(WELL_FORMED_KEY_ARN),
            })),
            expected: too_long(&over_long_description, "description", DOMAIN_DESCRIPTION_MAX),
        },
        Row {
            // A value SHORTER than any ceiling, refused for a different requirement: the
            // clause quoted it before this rule and quotes it still.
            case: "a short value outside its member's expression".to_string(),
            method: "POST",
            path: format!("/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/voice-tone-analysis-tasks"),
            body: Some(start_task_body(" ")),
            expected: "1 validation error detected: Value ' ' at 'transactionId' failed to \
                       satisfy constraint: Member must satisfy regular expression pattern: \\S"
                .to_string(),
        },
    ];

    for row in rows {
        let Row {
            case,
            method,
            path,
            body,
            expected,
        } = row;
        let reply = call(&router, method, &path, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.error_type.as_deref(),
            Some(MODELLED_RULE_CLASS),
            "case {case:?}: expected the error class {MODELLED_RULE_CLASS}, got {:?}",
            reply.error_type
        );
        let stated = report(&reply, &case);
        assert!(
            !stated.contains(ELISION_MARKER),
            "case {case:?}: expected no elision marker in the report, got {stated:?}"
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE, with more than one violation in one request: each clause quotes its own member's
/// value in full, and the report counts them.
#[tokio::test]
async fn every_clause_of_one_report_quotes_its_own_value() {
    let router = emulator();
    let transaction = repeated("a", NON_EMPTY_STRING_256_MAX + 1);
    let domain = repeated("b", 300);
    let case = "two members past the same maximum at once";

    let reply = call(
        &router,
        "POST",
        &format!("/voice-connectors/{WELL_FORMED_CONNECTOR_ID}/speaker-search-tasks"),
        Some(json!({
            "TransactionId": transaction,
            "VoiceProfileDomainId": domain,
        })),
    )
    .await;

    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let stated = report(&reply, case);
    assert!(
        stated.starts_with("2 validation errors detected: "),
        "case {case:?}: expected a report of two violations, got {stated:?}"
    );
    assert!(
        !stated.contains(ELISION_MARKER),
        "case {case:?}: expected no elision marker in the report, got {stated:?}"
    );
    for (member, value) in [
        ("transactionId", &transaction),
        ("voiceProfileDomainId", &domain),
    ] {
        let clause = format!(
            "Value '{value}' at '{member}' failed to satisfy constraint: Member must have \
             length less than or equal to {NON_EMPTY_STRING_256_MAX}"
        );
        assert!(
            stated.contains(&clause),
            "case {case:?}: expected the clause for {member} to quote its whole value, got \
             {stated:?}"
        );
    }
}

/// The bound's own edge: a value OF the declared maximum satisfies the constraint, so the
/// refusals above are the rule's edge and not a blanket rejection of a long value.
#[tokio::test]
async fn the_declared_maximum_itself_is_admitted() {
    let router = emulator();
    let seeded = call(
        &router,
        "POST",
        "/voice-connectors",
        Some(json!({ "Name": "echo-probe", "RequireEncryption": true })),
    )
    .await;
    assert_eq!(seeded.status, 201, "seeding the connector failed");
    let connector = seeded.json("seed")["VoiceConnector"]["VoiceConnectorId"]
        .as_str()
        .expect("a minted connector id")
        .to_string();

    let at_the_bound = repeated("a", NON_EMPTY_STRING_256_MAX);
    let case = format!("a transaction of exactly {NON_EMPTY_STRING_256_MAX} characters");
    let started = call(
        &router,
        "POST",
        &format!("/voice-connectors/{connector}/voice-tone-analysis-tasks"),
        Some(start_task_body(&at_the_bound)),
    )
    .await;
    assert_eq!(
        started.status, 201,
        "case {case:?}: expected the bound to be admitted, got {} with body {:?}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );

    // The same edge on the URI label: whatever the operation behind it answers, the
    // validation layer does not refuse a value of exactly the declared maximum.
    let label_case = format!("a task id of exactly {NON_EMPTY_STRING_256_MAX} characters");
    let stopped = call(
        &router,
        "POST",
        &format!(
            "/voice-connectors/{connector}/voice-tone-analysis-tasks/{at_the_bound}?operation=stop"
        ),
        None,
    )
    .await;
    assert_ne!(
        stopped.error_type.as_deref(),
        Some(MODELLED_RULE_CLASS),
        "case {label_case:?}: expected the bound to be admitted, got {} with body {:?}",
        stopped.status,
        String::from_utf8_lossy(&stopped.body)
    );
}

/// The other edge: a value the validating walk WITHHOLDS — a member the model marks
/// `@sensitive` — is quoted by nothing at all, however long it was, so restoring the value a
/// clause elided does not disclose one the walk dropped.
#[tokio::test]
async fn a_withheld_value_is_quoted_by_nothing() {
    let router = emulator();
    // Inside the expression `Arn` declares and one character past its maximum, so the only
    // rule this request breaks is that member's length.
    let over_long_arn = format!("arn:{}", repeated("a", ARN_MAX - 3));
    let case = format!("a sensitive member of {} characters", over_long_arn.len());
    let reply = call(
        &router,
        "POST",
        "/voice-profile-domains",
        Some(json!({
            "Name": "a-domain",
            "ServerSideEncryptionConfiguration": encryption(&over_long_arn),
        })),
    )
    .await;

    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let stated = report(&reply, &case);
    let expected = format!(
        "1 validation error detected: Value at 'serverSideEncryptionConfiguration.kmsKeyArn' \
         failed to satisfy constraint: Member must have length less than or equal to {ARN_MAX}"
    );
    assert_eq!(
        stated, expected,
        "case {case:?}: expected {expected:?}, got {stated:?}"
    );
    assert!(
        !stated.contains(ELISION_MARKER),
        "case {case:?}: expected no elision marker in the report, got {stated:?}"
    );
}
