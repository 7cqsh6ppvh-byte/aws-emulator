// SPDX-License-Identifier: CC0-1.0

//! How this service states a refusal of a value one of its `@pattern`s does not
//! admit, driven over the wire (restJson1) through the same router the emulator
//! boots.
//!
//! The RULE under test: a `@pattern` violation is stated as the input POSITION
//! that failed and the expression the value had to satisfy — with NO value quoted
//! back, whatever member it was and whether or not that member is `@sensitive` —
//! and the expression is the one the service publishes rather than the model's
//! text for it: the pair of anchors a model wraps a whole-value match in (the
//! leading `^` and the trailing `$` of the whole expression) is how Smithy turns
//! a find into a full match, so it is dropped when the requirement is quoted,
//! while every anchor the expression writes around its own branches stays.
//!
//! The table spans the class rather than one recorded call: every `@pattern`ed
//! shape this model declares (`Identifier`, `Arn`, `UUID`, `Email`), each of the
//! places a value is bound (an `@httpLabel`, a body member, an element of a body
//! list), both of the forms the anchor pair takes (one expression with a
//! top-level alternation whose branches carry anchors of their own, and three
//! that carry none), the near-misses a caller makes (letter case, a missing
//! separator, a value of the wrong form entirely), and a `@sensitive` member
//! beside the members that are not.

use serde_json::{json, Value};

use crate::app_bundle_ingestion_lifecycle::{arn_of, encode, unknown_uuid, Emulator};
use crate::pagination_token_lifetime::message;
use crate::resource_tags::tag_list;
use crate::validation_refusal_shape::field_list;

/// `com.amazonaws.appfabric#Identifier`'s expression as the MODEL declares it,
/// from `smithy_query(query="shape", shape="Identifier")`.
const IDENTIFIER_PATTERN: &str =
    "^arn:.+$|^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$";

/// The same expression as a refusal quotes it: the model's leading `^` and
/// trailing `$` gone, the anchors its two branches carry between them left where
/// they are.
const IDENTIFIER_QUOTED: &str =
    "arn:.+$|^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}";

/// `com.amazonaws.appfabric#Arn`'s expression, from `smithy_query(query="shape",
/// shape="Arn")`, and as a refusal quotes it.
const ARN_PATTERN: &str = "^arn:.+$";
const ARN_QUOTED: &str = "arn:.+";

/// `com.amazonaws.appfabric#UUID`'s expression, from `smithy_query(query="shape",
/// shape="UUID")`, and as a refusal quotes it.
const UUID_PATTERN: &str = "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$";
const UUID_QUOTED: &str = "[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}";

/// `com.amazonaws.appfabric#Email`'s expression, from `smithy_query(query="shape",
/// shape="Email")` — the one `@sensitive` member among these — and as a refusal
/// quotes it.
const EMAIL_PATTERN: &str = r"^[a-zA-Z0-9.!#$%&’*+/=?^_`{|}~-]+@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*$";
const EMAIL_QUOTED: &str = r"[a-zA-Z0-9.!#$%&’*+/=?^_`{|}~-]+@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*";

/// An address the `Email` pattern admits, for the rows whose subject is another
/// member of the same request.
const LEGAL_EMAIL: &str = "user@example.com";

/// The clause a refusal states for ONE member outside its expression: the
/// position and the requirement, with no value.
fn pattern_clause(member: &str, expression: &str) -> String {
    format!(
        "Value at '{member}' failed to satisfy constraint: \
         Member must satisfy regular expression pattern: {expression}"
    )
}

/// The whole `message` of a refusal carrying exactly one such clause.
fn one_clause_envelope(member: &str, expression: &str) -> String {
    format!(
        "1 validation error detected: {}",
        pattern_clause(member, expression)
    )
}

/// One refused call: how it is made, which member it faults, and the two
/// renderings of that member's expression — the model's text, which must NOT
/// appear, and the text a refusal quotes.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
    declared: &'static str,
    quoted: &'static str,
    /// The value the row submitted, which must appear nowhere in the answer.
    submitted: String,
}

/// Every row of the table, over a bundle the fixture created (so a row whose
/// subject is one member names a real resource in the others).
fn rows(bundle: &str) -> Vec<Row> {
    let upper_uuid = unknown_uuid().to_uppercase();
    let bundle_label = encode(bundle);
    vec![
        // `Identifier` as an `@httpLabel`, on each of the two labels an
        // ingestion call binds, with the near-miss the class is about: a UUID
        // that is legal but for its letter case.
        Row {
            case: "an uppercase uuid at the app bundle label of a bundle read",
            method: "GET",
            uri: format!("/appbundles/{}", encode(&upper_uuid)),
            body: None,
            member: "appBundleIdentifier",
            declared: IDENTIFIER_PATTERN,
            quoted: IDENTIFIER_QUOTED,
            submitted: upper_uuid.clone(),
        },
        Row {
            case: "an uppercase uuid at the ingestion label of a start",
            method: "POST",
            uri: format!(
                "/appbundles/{bundle_label}/ingestions/{}/start",
                encode(&upper_uuid)
            ),
            body: Some(json!({})),
            member: "ingestionIdentifier",
            declared: IDENTIFIER_PATTERN,
            quoted: IDENTIFIER_QUOTED,
            submitted: upper_uuid.clone(),
        },
        Row {
            case: "an uppercase uuid at the app bundle label of a stop",
            method: "POST",
            uri: format!(
                "/appbundles/{}/ingestions/{}/stop",
                encode(&upper_uuid),
                encode(&unknown_uuid())
            ),
            body: Some(json!({})),
            member: "appBundleIdentifier",
            declared: IDENTIFIER_PATTERN,
            quoted: IDENTIFIER_QUOTED,
            submitted: upper_uuid.clone(),
        },
        // The same shape as a BODY member.
        Row {
            case: "an uppercase uuid in the body of a user access search",
            method: "POST",
            uri: "/useraccess/start".to_string(),
            body: Some(json!({
                "appBundleIdentifier": upper_uuid.clone(),
                "email": LEGAL_EMAIL,
            })),
            member: "appBundleIdentifier",
            declared: IDENTIFIER_PATTERN,
            quoted: IDENTIFIER_QUOTED,
            submitted: upper_uuid.clone(),
        },
        Row {
            case: "a key identifier that is neither an arn nor a uuid",
            method: "POST",
            uri: "/appbundles".to_string(),
            body: Some(json!({"customerManagedKeyIdentifier": "neither-an-arn-nor-a-uuid"})),
            member: "customerManagedKeyIdentifier",
            declared: IDENTIFIER_PATTERN,
            quoted: IDENTIFIER_QUOTED,
            submitted: "neither-an-arn-nor-a-uuid".to_string(),
        },
        // `Email`: the one `@sensitive` member, whose value a refusal never
        // echoes either way — the near-miss is an address with no `@`.
        Row {
            case: "an address with no at sign",
            method: "POST",
            uri: "/useraccess/start".to_string(),
            body: Some(json!({
                "appBundleIdentifier": bundle.to_string(),
                "email": "user.example.com",
            })),
            member: "email",
            declared: EMAIL_PATTERN,
            quoted: EMAIL_QUOTED,
            submitted: "user.example.com".to_string(),
        },
        Row {
            case: "an address whose domain is empty",
            method: "POST",
            uri: "/useraccess/start".to_string(),
            body: Some(json!({
                "appBundleIdentifier": bundle.to_string(),
                "email": "user@",
            })),
            member: "email",
            declared: EMAIL_PATTERN,
            quoted: EMAIL_QUOTED,
            submitted: "user@".to_string(),
        },
        // `Arn` as an `@httpLabel`, on the tagging route: a value that is no ARN
        // at all, and one that differs from a legal ARN only in the case of the
        // prefix the expression spells in lower case.
        Row {
            case: "a tag write naming no arn at all",
            method: "POST",
            uri: "/tags/not-an-arn".to_string(),
            body: Some(json!({"tags": tag_list(&[("owner", "platform")])})),
            member: "resourceArn",
            declared: ARN_PATTERN,
            quoted: ARN_QUOTED,
            submitted: "not-an-arn".to_string(),
        },
        Row {
            case: "a tag write naming an arn with an uppercase prefix",
            method: "POST",
            uri: format!("/tags/{}", encode(&bundle.to_uppercase())),
            body: Some(json!({"tags": tag_list(&[("owner", "platform")])})),
            member: "resourceArn",
            declared: ARN_PATTERN,
            quoted: ARN_QUOTED,
            submitted: bundle.to_uppercase(),
        },
        // `UUID`: a body member, and an ELEMENT of a body list, whose position is
        // part of the member path the clause names.
        Row {
            case: "a client token that is not a uuid",
            method: "POST",
            uri: "/appbundles".to_string(),
            body: Some(json!({"clientToken": "not-a-uuid"})),
            member: "clientToken",
            declared: UUID_PATTERN,
            quoted: UUID_QUOTED,
            submitted: "not-a-uuid".to_string(),
        },
        Row {
            case: "an uppercase task id inside the polled list",
            method: "POST",
            uri: "/useraccess/batchget".to_string(),
            body: Some(json!({
                "appBundleIdentifier": bundle.to_string(),
                "taskIdList": [upper_uuid.clone()],
            })),
            member: "taskIdList.1.member",
            declared: UUID_PATTERN,
            quoted: UUID_QUOTED,
            submitted: upper_uuid,
        },
    ]
}

/// RULE: a `@pattern` violation is refused HTTP 400 `ValidationException` whose
/// message states the member at fault and the expression that member's value had
/// to satisfy — the expression without the anchor pair the model wraps a
/// whole-value match in, and no value quoted back — with the same clause repeated
/// in the `fieldList` entry for that member.
#[tokio::test]
async fn a_pattern_refusal_quotes_the_expression_without_the_wrapping_anchors() {
    let emulator = Emulator::new();
    let bundle = arn_of(
        &emulator.create_app_bundle(json!({})).await.body,
        "appBundle",
    );

    for row in rows(&bundle) {
        let case = row.case;
        let answer = emulator.call(row.method, &row.uri, row.body.clone()).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {}",
            answer.body
        );
        let stated = message(&answer);
        let expected = one_clause_envelope(row.member, row.quoted);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected message {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains(row.declared),
            "case {case:?}: the message must not quote the model's anchored expression \
             {:?}, got {stated:?}",
            row.declared
        );
        assert!(
            !answer.body.to_string().contains(&row.submitted),
            "case {case:?}: the answer must not echo the submitted value {:?}, got {}",
            row.submitted,
            answer.body
        );
        let fields = field_list(&answer);
        let faulted = pattern_clause(row.member, row.quoted);
        assert!(
            fields
                .iter()
                .any(|(name, clause)| name.as_str() == row.member && *clause == faulted),
            "case {case:?}: expected a fieldList entry {:?} -> {faulted:?}, got {fields:?}",
            row.member
        );
    }
}

/// RULE, over a request that breaks TWO of them at once: each member's clause is
/// stated the same way inside the envelope that counts them, so the rendering is
/// a property of the clause and not of a refusal carrying exactly one.
#[tokio::test]
async fn two_pattern_violations_of_one_request_are_each_stated_the_same_way() {
    let emulator = Emulator::new();
    let refused = emulator
        .call(
            "POST",
            "/useraccess/start",
            Some(json!({
                "appBundleIdentifier": unknown_uuid().to_uppercase(),
                "email": "user.example.com",
            })),
        )
        .await;

    assert_eq!(
        refused.status, 400,
        "expected HTTP 400, got {} with body {}",
        refused.status, refused.body
    );
    let stated = message(&refused);
    assert!(
        stated.starts_with("2 validation errors detected: "),
        "expected the two-violation envelope, got {stated:?}"
    );
    for (member, declared, quoted) in [
        ("appBundleIdentifier", IDENTIFIER_PATTERN, IDENTIFIER_QUOTED),
        ("email", EMAIL_PATTERN, EMAIL_QUOTED),
    ] {
        let clause = pattern_clause(member, quoted);
        assert!(
            stated.contains(&clause),
            "case {member:?}: expected the clause {clause:?}, got {stated:?}"
        );
        assert!(
            !stated.contains(declared),
            "case {member:?}: the message must not quote the model's anchored expression \
             {declared:?}, got {stated:?}"
        );
    }
}
