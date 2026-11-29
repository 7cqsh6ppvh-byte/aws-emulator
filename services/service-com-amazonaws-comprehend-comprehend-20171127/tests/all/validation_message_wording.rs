// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a request its model refuses before any handler runs, and
//! how it words a per-request count ceiling the model documents in prose.
//!
//! The refusal is a `ValidationException` (HTTP 400) carrying the
//! `<N> validation error(s) detected: ` envelope over one clause per violated member,
//! and every clause names the MEMBER and the REQUIREMENT and interpolates no value the
//! request carried. Three renderings are pinned here, each over a SET of operations and
//! members rather than one request:
//!
//! * a constraint broken on an ELEMENT of a collection is reported on the COLLECTION
//!   member, with the element's requirement nested in
//!   `Member must satisfy constraint: [...]`, so neither the element's index nor its
//!   contents reach the sentence;
//! * an enumerated value set is enumerated in the order this service reports that set
//!   in, which for the twelve-language `LanguageCode` type is not the order the model
//!   declares;
//! * a `@pattern` names the expression without the full-match anchors the Smithy trait
//!   wraps it in.
//!
//! The last suite covers the segment ceiling `DetectToxicContent` enforces: the service
//! states the ceiling and instructs the caller to send fewer, and states nothing about
//! the request that broke it.

use serde_json::{json, Value};

use crate::comprehend_client::{error_code, error_message, Comprehend, ACCOUNT_ID, REGION};

/// The error code the request validator answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The envelope a single-clause refusal carries.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause a refusal states: the member and the requirement, with no value.
fn clause(member_path: &str, requirement: &str) -> String {
    format!("Value at '{member_path}' failed to satisfy constraint: {requirement}")
}

/// A document long enough to analyse and well inside every per-document quota.
const DOCUMENT: &str = "Seattle is rainy in November.";

// ============================================================================
// A constraint broken on an element of a collection
// ============================================================================

/// Every operation whose `TextList` targets `CustomerInputStringList`
/// (`smithy_query(query="operation",operation="BatchDetectDominantLanguage,\
/// BatchDetectEntities,BatchDetectKeyPhrases,BatchDetectSentiment,BatchDetectSyntax,\
/// BatchDetectTargetedSentiment")`: the list is `@length` min 1 and its member
/// `CustomerInputString` is `@length` min 1 and `@sensitive`), paired with a list that
/// breaks the MEMBER's minimum.
///
/// Rows differ along the operation, the enumerated type its `LanguageCode` targets
/// (`BatchDetectDominantLanguage` has no such member at all), the list's length, and
/// WHERE the empty string sits in it — first, middle, last, and deep inside a full
/// batch — because the member reported and the sentence must not vary with any of
/// that. Each row is `(case, operation, body)`.
fn empty_element_requests() -> Vec<(&'static str, &'static str, Value)> {
    let full_batch: Vec<&str> = (0..25)
        .map(|index| if index == 12 { "" } else { DOCUMENT })
        .collect();
    vec![
        (
            "BatchDetectKeyPhrases, empty string in the middle",
            "BatchDetectKeyPhrases",
            json!({ "LanguageCode": "en", "TextList": [DOCUMENT, "", DOCUMENT] }),
        ),
        (
            "BatchDetectSyntax, empty string in the middle",
            "BatchDetectSyntax",
            json!({ "LanguageCode": "en", "TextList": [DOCUMENT, "", DOCUMENT] }),
        ),
        (
            "BatchDetectSyntax, empty string first",
            "BatchDetectSyntax",
            json!({ "LanguageCode": "de", "TextList": ["", DOCUMENT] }),
        ),
        (
            "BatchDetectSentiment, empty string last",
            "BatchDetectSentiment",
            json!({ "LanguageCode": "es", "TextList": [DOCUMENT, DOCUMENT, ""] }),
        ),
        (
            "BatchDetectEntities, sole element empty",
            "BatchDetectEntities",
            json!({ "LanguageCode": "en", "TextList": [""] }),
        ),
        (
            "BatchDetectTargetedSentiment, empty string in a full batch",
            "BatchDetectTargetedSentiment",
            json!({ "LanguageCode": "en", "TextList": full_batch }),
        ),
        (
            "BatchDetectDominantLanguage, no language member, empty string first",
            "BatchDetectDominantLanguage",
            json!({ "TextList": ["", DOCUMENT, DOCUMENT] }),
        ),
    ]
}

#[tokio::test]
async fn a_constraint_broken_on_a_list_element_is_reported_on_the_collection_member() {
    let comprehend = Comprehend::new();

    // The member's `@length` minimum is 1 for every row, so one sentence is expected
    // of all of them: the collection member, and the element's requirement nested.
    let expected = one_error(&clause(
        "textList",
        "Member must satisfy constraint: [Member must have length greater than or \
         equal to 1]",
    ));

    for (case, operation, body) in empty_element_requests() {
        let (status, response) = comprehend.call(operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message, expected,
            "case {case:?}: unexpected validation message"
        );
        // The same rule as the property it is: which element broke the constraint
        // leaves no trace in the sentence — no indexed path, no step into the member.
        assert!(
            !message.contains(".member") && !message.contains("textList."),
            "case {case:?}: the refusal named an element of the collection: {message:?}"
        );
    }
}

#[tokio::test]
async fn an_empty_collection_is_reported_on_the_collection_member_directly() {
    let comprehend = Comprehend::new();

    // The other side of the same rule: a constraint broken by the COLLECTION itself —
    // `CustomerInputStringList` is `@length` min 1 — is already reported on the
    // collection member, so it carries no nested wrapper.
    for (case, operation, body) in [
        (
            "BatchDetectKeyPhrases with an empty TextList",
            "BatchDetectKeyPhrases",
            json!({ "LanguageCode": "en", "TextList": [] }),
        ),
        (
            "BatchDetectDominantLanguage with an empty TextList",
            "BatchDetectDominantLanguage",
            json!({ "TextList": [] }),
        ),
    ] {
        let (status, response) = comprehend.call(operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_message(&response),
            one_error(&clause(
                "textList",
                "Member must have length greater than or equal to 1"
            )),
            "case {case:?}: unexpected validation message"
        );
    }
}

// ============================================================================
// An enumerated value set
// ============================================================================

/// The order the twelve-language value set is enumerated in.
///
/// Not a list of this suite's own: it is what the shared derivation
/// (`service_common::validation_message::hashed_enum_order` over the declared values —
/// each value's 31-polynomial string hash modulo the table's width, ascending, two
/// values sharing a bucket read back-to-front) produces for `LanguageCode`
/// (`smithy_query(query="shape",shape="LanguageCode")`: `en, es, fr, de, it, pt, ar, hi,
/// ja, ko, zh, zh-TW`), and it is the order AWS is recorded stating for that type. The
/// row is written out here so the suite pins the SENTENCE a caller compares rather than
/// re-running the derivation it is asserting.
const REPORTED_LANGUAGE_CODES: &str = "hi, de, zh-TW, ko, pt, en, it, fr, zh, es, ar, ja";

/// The same derivation over the narrower syntax value set
/// (`smithy_query(query="shape",shape="SyntaxLanguageCode")`: `en, es, fr, de, it, pt`),
/// whose buckets order it `de, pt, en, it, fr, es` — neither the model's declaration
/// order nor lexicographic. The row this suite did not take from a recording, and the
/// one that shows the order is derived from the TYPE rather than looked up per member.
const SYNTAX_LANGUAGE_CODES: &str = "de, pt, en, it, fr, es";

#[tokio::test]
async fn an_enum_violation_names_the_value_set_and_echoes_no_value() {
    let comprehend = Comprehend::new();

    // Rows differ along the operation, the enumerated type the member targets — the
    // twelve-language `LanguageCode` and the six-language `SyntaxLanguageCode` — and
    // the rejected code, including a code that IS a member of the wider type but not
    // of the narrower one. Each row is `(case, operation, body, value set)`.
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "DetectSentiment with an unmodelled code",
            "DetectSentiment",
            json!({ "Text": DOCUMENT, "LanguageCode": "ru" }),
            REPORTED_LANGUAGE_CODES,
        ),
        (
            "DetectKeyPhrases with an unmodelled code",
            "DetectKeyPhrases",
            json!({ "Text": DOCUMENT, "LanguageCode": "xx" }),
            REPORTED_LANGUAGE_CODES,
        ),
        (
            "BatchDetectEntities with an unmodelled code",
            "BatchDetectEntities",
            json!({ "TextList": [DOCUMENT], "LanguageCode": "nb" }),
            REPORTED_LANGUAGE_CODES,
        ),
        (
            "DetectToxicContent with an unmodelled code",
            "DetectToxicContent",
            json!({ "TextSegments": [{ "Text": DOCUMENT }], "LanguageCode": "ru" }),
            REPORTED_LANGUAGE_CODES,
        ),
        (
            "DetectSyntax with an unmodelled code",
            "DetectSyntax",
            json!({ "Text": DOCUMENT, "LanguageCode": "ru" }),
            SYNTAX_LANGUAGE_CODES,
        ),
        (
            "BatchDetectSyntax with a code of the wider type only",
            "BatchDetectSyntax",
            json!({ "TextList": [DOCUMENT], "LanguageCode": "ko" }),
            SYNTAX_LANGUAGE_CODES,
        ),
    ];

    for (case, operation, body, value_set) in rows {
        let (status, response) = comprehend.call(operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message,
            one_error(&clause(
                "languageCode",
                &format!("Member must satisfy enum value set: [{value_set}]")
            )),
            "case {case:?}: unexpected validation message"
        );
        // The same rule as the property it is: the rejected code is quoted nowhere.
        let submitted = body["LanguageCode"].as_str().expect("the row sends a code");
        assert!(
            !message.contains(&format!("'{submitted}'")),
            "case {case:?}: the refusal echoed the rejected value {submitted:?}: \
             {message:?}"
        );
    }
}

// ============================================================================
// A `@pattern`
// ============================================================================
/// A string that matches no ARN pattern at all.
const NOT_AN_ARN: &str = "sim2real-probe-not-an-arn";

/// A well-formed Comprehend ARN of `resource_type` — pattern-conforming for the member
/// that names THAT resource type, and not for any other.
fn arn(resource_type: &str) -> String {
    format!("arn:aws:comprehend:{REGION}:{ACCOUNT_ID}:{resource_type}/probe-resource")
}

#[tokio::test]
async fn a_pattern_violation_names_the_expression_without_its_anchors_and_echoes_no_value() {
    let comprehend = Comprehend::new();

    // Every row's expression is the member's `@pattern` with the leading `^` and
    // trailing `$` removed, from
    // `smithy_query(query="shape",shape="EntityRecognizerArn,DocumentClassifierArn,\
    // ComprehendEndpointName")`. Rows differ along the operation, the member, the
    // expression, and HOW the value breaks it: a well-formed ARN of the wrong resource
    // type, a string that is no ARN at all, and a name carrying characters the
    // expression excludes. Each row is `(case, operation, body, member path,
    // expression)`.
    let entity_recognizer = "arn:aws(-[^:]+)?:comprehend:[a-zA-Z0-9-]*:[0-9]{12}:\
                             entity-recognizer/[a-zA-Z0-9](-*[a-zA-Z0-9])*\
                             (/version/[a-zA-Z0-9](-*[a-zA-Z0-9])*)?";
    let document_classifier = "arn:aws(-[^:]+)?:comprehend:[a-zA-Z0-9-]*:[0-9]{12}:\
                               document-classifier/[a-zA-Z0-9](-*[a-zA-Z0-9])*\
                               (/version/[a-zA-Z0-9](-*[a-zA-Z0-9])*)?";
    let endpoint_name = "[a-zA-Z0-9](-*[a-zA-Z0-9])*";
    let rows: Vec<(&str, &str, Value, &str, &str)> = vec![
        (
            "StopTrainingEntityRecognizer given a classifier ARN",
            "StopTrainingEntityRecognizer",
            json!({ "EntityRecognizerArn": arn("document-classifier") }),
            "entityRecognizerArn",
            entity_recognizer,
        ),
        (
            "StopTrainingEntityRecognizer given no ARN at all",
            "StopTrainingEntityRecognizer",
            json!({ "EntityRecognizerArn": NOT_AN_ARN }),
            "entityRecognizerArn",
            entity_recognizer,
        ),
        (
            "DescribeEntityRecognizer given an ARN with too short an account id",
            "DescribeEntityRecognizer",
            json!({
                "EntityRecognizerArn":
                    format!("arn:aws:comprehend:{REGION}:00000000000:entity-recognizer/probe"),
            }),
            "entityRecognizerArn",
            entity_recognizer,
        ),
        (
            "StopTrainingDocumentClassifier given a recognizer ARN",
            "StopTrainingDocumentClassifier",
            json!({ "DocumentClassifierArn": arn("entity-recognizer") }),
            "documentClassifierArn",
            document_classifier,
        ),
        (
            "CreateEndpoint given a name with excluded characters",
            "CreateEndpoint",
            json!({ "EndpointName": "probe endpoint!", "DesiredInferenceUnits": 1 }),
            "endpointName",
            endpoint_name,
        ),
    ];

    for (case, operation, body, member_path, expression) in rows {
        let (status, response) = comprehend.call(operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message,
            one_error(&clause(
                member_path,
                &format!("Member must satisfy regular expression pattern: {expression}")
            )),
            "case {case:?}: unexpected validation message"
        );
        // The same rule as the properties it is: the expression carries neither
        // full-match anchor, and the rejected value is quoted nowhere.
        assert!(
            !message.contains("pattern: ^") && !message.ends_with('$'),
            "case {case:?}: the refusal kept a full-match anchor: {message:?}"
        );
        let submitted = body
            .as_object()
            .and_then(|members| members.values().find_map(Value::as_str))
            .expect("the row sends a string member");
        assert!(
            !message.contains(submitted),
            "case {case:?}: the refusal echoed the rejected value {submitted:?}: \
             {message:?}"
        );
    }
}

#[tokio::test]
async fn a_constraint_broken_inside_a_structure_element_keeps_the_path_the_walk_built() {
    let comprehend = Comprehend::new();

    // The boundary of the collection rule: it holds for a constraint broken by a
    // collection's own ELEMENT, which the validating walk reports at
    // `<collection>.<position>.member`. A constraint broken on a MEMBER OF a structure
    // element is reported deeper than that — `<collection>.<position>.member.<field>` —
    // and names the field, so it keeps the path the walk built and is not moved to the
    // collection. `CreateDocumentClassifier.InputDataConfig.AugmentedManifests` is a list
    // of `AugmentedManifestsListItem`, whose `S3Uri` member carries the `@pattern` of
    // `smithy_query(query="shape",shape="S3Uri")`; every other member of this request is
    // well-formed, so that pattern is the only constraint it breaks.
    let rejected = "not-an-s3-uri";
    let body = json!({
        "DocumentClassifierName": "probe-classifier",
        "DataAccessRoleArn": format!("arn:aws:iam::{ACCOUNT_ID}:role/probe-role"),
        "LanguageCode": "en",
        "InputDataConfig": {
            "DataFormat": "AUGMENTED_MANIFEST",
            "AugmentedManifests": [{
                "S3Uri": rejected,
                "AttributeNames": ["probe-annotation"],
            }],
        },
    });
    let (status, response) = comprehend.call("CreateDocumentClassifier", &body).await;
    assert_eq!(
        status, 400,
        "expected 400 for an S3 URI outside its @pattern, got {status}: {response}"
    );
    assert_eq!(
        error_code(&response),
        VALIDATION_EXCEPTION,
        "expected {VALIDATION_EXCEPTION}, got {response}"
    );
    let message = error_message(&response);
    assert_eq!(
        message,
        one_error(&clause(
            "inputDataConfig.augmentedManifests.1.member.s3Uri",
            "Member must satisfy regular expression pattern: \
             s3://[a-z0-9][\\.\\-a-z0-9]{1,61}[a-z0-9](/.*)?"
        )),
        "a constraint broken on a member of a structure element must keep the path the \
         walk built, got {message:?}"
    );
    assert!(
        !message.contains(rejected),
        "the refusal echoed the rejected value {rejected:?}: {message:?}"
    );
}

#[tokio::test]
async fn a_constraint_broken_on_an_element_of_a_nested_collection_is_stated_at_that_collection() {
    let comprehend = Comprehend::new();

    // The collection rule holds at whatever DEPTH the collection sits: a list declared
    // inside a structure element is still a collection whose elements' constraint is
    // stated at it. `AugmentedManifestsListItem.AttributeNames` is a list whose element
    // `AttributeNamesListItem` carries `@length` 1..63 and a `@pattern`
    // (`smithy_query(query="shape",shape="AttributeNamesList")`), so the clause names that
    // list and nests the element shape's WHOLE declared set — including the two
    // constraints the submitted name satisfied — rather than only the pattern it broke.
    let rejected = "attribute name!";
    let body = json!({
        "DocumentClassifierName": "probe-classifier",
        "DataAccessRoleArn": format!("arn:aws:iam::{ACCOUNT_ID}:role/probe-role"),
        "LanguageCode": "en",
        "InputDataConfig": {
            "DataFormat": "AUGMENTED_MANIFEST",
            "AugmentedManifests": [{
                "S3Uri": "s3://probe-bucket/manifests/one.manifest",
                "AttributeNames": [rejected],
            }],
        },
    });
    let (status, response) = comprehend.call("CreateDocumentClassifier", &body).await;
    assert_eq!(
        status, 400,
        "expected 400 for an attribute name outside its @pattern, got {status}: {response}"
    );
    let message = error_message(&response);
    assert_eq!(
        message,
        one_error(&clause(
            "inputDataConfig.augmentedManifests.1.member.attributeNames",
            "Member must satisfy constraint: [Member must have length less than or equal \
             to 63, Member must have length greater than or equal to 1, Member must \
             satisfy regular expression pattern: [a-zA-Z0-9](-*[a-zA-Z0-9])*]"
        )),
        "a constraint broken on an element of a nested collection must be stated at that \
         collection, got {message:?}"
    );
    assert!(
        !message.contains(rejected),
        "the refusal echoed the rejected value {rejected:?}: {message:?}"
    );
}

// ============================================================================
// The per-request segment ceiling
// ============================================================================

/// The segment ceiling `DetectToxicContent` enforces, from the modelled
/// `DetectToxicContentRequest$TextSegments` documentation ("A list of up to 10 text
/// strings").
const MAX_SEGMENTS: usize = 10;

#[tokio::test]
async fn a_request_past_the_segment_ceiling_is_refused_with_the_ceiling_and_no_count() {
    let comprehend = Comprehend::new();

    // The sentence states the ceiling and nothing about the request, so rows differing
    // only in HOW far past the ceiling they reach — one segment past, two past, and far
    // past — all read identically.
    let expected = format!(
        "Please use a smaller number of segments in a single request. Maximum \
         segments is {MAX_SEGMENTS}."
    );

    for count in [MAX_SEGMENTS + 1, MAX_SEGMENTS + 2, MAX_SEGMENTS * 3] {
        let segments: Vec<Value> = (0..count).map(|_| json!({ "Text": DOCUMENT })).collect();
        let body = json!({ "LanguageCode": "en", "TextSegments": segments });
        let (status, response) = comprehend.call("DetectToxicContent", &body).await;
        assert_eq!(
            status, 400,
            "case \"{count} segments\": expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "InvalidRequestException",
            "case \"{count} segments\": expected InvalidRequestException, got {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message, expected,
            "case \"{count} segments\": unexpected refusal message"
        );
        // The same rule as the property it is: the submitted count is reported nowhere.
        assert!(
            !message.contains(&count.to_string()),
            "case \"{count} segments\": the refusal echoed the submitted count: \
             {message:?}"
        );
    }
}
