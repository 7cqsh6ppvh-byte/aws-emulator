// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two refusals this service words itself: how it states a
//! value outside a modelled constraint, and how it refuses a stop that names a job which
//! has already finished.
//!
//! The rules under test:
//!
//! * a value outside a modelled constraint is refused in AWS's validation envelope —
//!   `N validation error(s) detected: ` over one clause per violated constraint — and the
//!   clause names the offending MEMBER PATH and the CONSTRAINT it broke (the pattern, the
//!   length bound, the numeric bound, the enum's value set), never the submitted value;
//! * the error code is chosen per violation class: text past its modelled length maximum
//!   is `TextSizeLimitExceededException`, every other bad value
//!   `InvalidRequestException`;
//! * the limit a submitted document is measured against is a number of CHARACTERS of that
//!   document, one per Unicode code point, so a document of as many code points as the
//!   limit allows is analysed however many bytes or UTF-16 code units encode it, and the
//!   count an answer REPORTS is a separate quantity from it;
//! * a data-access role ARN that was provided and does not fit the modelled IAM role ARN
//!   shape is refused with the service's own reason tag, which is what tells a caller to
//!   correct the string rather than the role;
//! * a stop naming a job in a terminal status is refused with `InvalidRequestException`
//!   and leaves the stored job exactly as it was;
//! * a submitted document whose JSON escapes a UTF-16 surrogate outside a pair is text in
//!   no valid encoding, and is refused by the OPERATION with the modelled
//!   `InvalidEncodingException` rather than by the codec with a code this service does not
//!   declare.
//!
//! Each table spans the class the rule generalises over — the constraint kind, the member
//! and its nesting, the operation and job family, both ends of each published bound, each
//! terminal status a job can be driven to — rather than one recorded request.
//!
//! Every request goes over the wire the service actually speaks (awsJson1_1, `POST /`
//! with `X-Amz-Target: ComprehendMedical_20181030.<Operation>`) through the same
//! `MultiServiceRouter` the emulator's front doors use, so these tests exercise routing,
//! validation, the handler and serialization together.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The `X-Amz-Target` prefix from the service's wire protocol.
const TARGET_PREFIX: &str = "ComprehendMedical_20181030";

/// The expression the model declares for `JobId` and for `ComprehendMedicalAsyncJobFilter$JobName`
/// (`smithy_query(query="shape",shape="JobId,ComprehendMedicalAsyncJobFilter")`).
const NAME_PATTERN: &str = r"^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$";

/// What the service reports for a data-access role ARN outside that shape.
const ROLE_ARN_INVALID: &str =
    "DATA_ACCESS_ROLE_ARN_INVALID: The provided dataAccessRoleArn is invalid.";

/// What the service reports for a stop that names a job which has already finished.
const ALREADY_TERMINAL: &str = "Job is already in terminal state.";

/// A well-formed data-access role ARN, inside `IamRoleArn`'s length and pattern.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/CMRole";

/// Wait out a transition the clock owes a job.
///
/// `std::thread::sleep` rather than `tokio::time::sleep`: the workspace pins tokio
/// without its `time` feature (see the root manifest), and each test awaits nothing else
/// while it waits.
fn wait(millis: u64) {
    std::thread::sleep(Duration::from_millis(millis));
}

/// A router carrying only this service, over its own engine, so each test observes
/// exactly the jobs it created.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_comprehendmedical_comprehendmedical_20181030::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// Call `operation` with `body` and return the HTTP status and the parsed JSON answer.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header("content-type", "application/x-amz-json-1.1")
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Call `operation` with `body` sent as the BYTES of the request, which is what a text
/// carrying an escape no Rust `String` can hold has to be submitted as.
async fn call_raw(router: &MultiServiceRouter, operation: &str, body: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header("content-type", "application/x-amz-json-1.1")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The message an answer carries, whichever casing its envelope spells the member with:
/// the boundary refusal renders the protocol's own `message`, while a modelled exception
/// renders the `Message` member the model declares.
fn error_message(answer: &Value) -> Option<&str> {
    answer["message"]
        .as_str()
        .or_else(|| answer["Message"].as_str())
}

/// One clause in AWS's envelope, for a member whose value is withheld.
fn one_error(path: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{path}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// A start call for the entities-detection family with everything the model requires,
/// plus whatever `extra` overrides.
fn start_body(extra: Vec<(&str, Value)>) -> Value {
    let mut body = json!({
        "InputDataConfig": {"S3Bucket": "in-bucket", "S3Key": "docs/"},
        "OutputDataConfig": {"S3Bucket": "out-bucket"},
        "DataAccessRoleArn": ROLE_ARN,
        "LanguageCode": "en",
    });
    for (member, value) in extra {
        body[member] = value;
    }
    body
}

/// Start an entities-detection job and return its `JobId`.
async fn start_job(router: &MultiServiceRouter) -> String {
    let (status, answer) = call(router, "StartEntitiesDetectionV2Job", &start_body(vec![])).await;
    assert_eq!(status, 200, "start a job: expected 200, got {status} {answer}");
    answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("start a job: expected a JobId, got {answer}"))
        .to_string()
}

/// Describe an entities-detection job and return its properties.
async fn describe_job(router: &MultiServiceRouter, job_id: &str) -> Value {
    let (status, answer) = call(
        router,
        "DescribeEntitiesDetectionV2Job",
        &json!({"JobId": job_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "describe {job_id}: expected 200, got {status} {answer}"
    );
    answer["ComprehendMedicalAsyncJobProperties"].clone()
}

/// RULE: a refused value is stated in AWS's envelope, naming the member path and the
/// constraint it broke — whichever constraint class it was, wherever the member is nested
/// and whichever operation carried it — and the code follows the violation class.
#[tokio::test]
async fn a_constraint_refusal_names_the_member_path_and_the_constraint() {
    // (case, operation, body, the code expected, the whole message expected)
    let cases: Vec<(&str, &str, Value, &str, String)> = vec![
        (
            "a job id outside its pattern",
            "DescribeEntitiesDetectionV2Job",
            json!({"JobId": "not#a#valid#job#id!"}),
            "InvalidRequestException",
            one_error(
                "jobId",
                &format!("Member must satisfy regular expression pattern: {NAME_PATTERN}"),
            ),
        ),
        (
            "the same member of another job family",
            "DescribePHIDetectionJob",
            json!({"JobId": "not#a#valid#job#id!"}),
            "InvalidRequestException",
            one_error(
                "jobId",
                &format!("Member must satisfy regular expression pattern: {NAME_PATTERN}"),
            ),
        ),
        (
            "a job id past its length maximum",
            "DescribeEntitiesDetectionV2Job",
            json!({"JobId": "j".repeat(33)}),
            "InvalidRequestException",
            one_error("jobId", "Member must have length less than or equal to 32"),
        ),
        (
            "a required member left out",
            "DescribeEntitiesDetectionV2Job",
            json!({}),
            "InvalidRequestException",
            "1 validation error detected: Value null at 'jobId' failed to satisfy constraint: \
             Member must not be null"
                .to_string(),
        ),
        (
            "a filter member outside its pattern, nested one level down",
            "ListEntitiesDetectionV2Jobs",
            json!({"Filter": {"JobName": "bad#name#!"}}),
            "InvalidRequestException",
            one_error(
                "filter.jobName",
                &format!("Member must satisfy regular expression pattern: {NAME_PATTERN}"),
            ),
        ),
        (
            "the same filter member of another job family",
            "ListPHIDetectionJobs",
            json!({"Filter": {"JobName": "bad#name#!"}}),
            "InvalidRequestException",
            one_error(
                "filter.jobName",
                &format!("Member must satisfy regular expression pattern: {NAME_PATTERN}"),
            ),
        ),
        (
            "a filter member past its length maximum",
            "ListEntitiesDetectionV2Jobs",
            json!({"Filter": {"JobName": "n".repeat(257)}}),
            "InvalidRequestException",
            one_error(
                "filter.jobName",
                "Member must have length less than or equal to 256",
            ),
        ),
        (
            "a page size above its range maximum",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 501}),
            "InvalidRequestException",
            one_error(
                "maxResults",
                "Member must have value less than or equal to 500",
            ),
        ),
        (
            "a page size below its range minimum",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 0}),
            "InvalidRequestException",
            one_error(
                "maxResults",
                "Member must have value greater than or equal to 1",
            ),
        ),
        (
            "a page size far below its range minimum",
            "ListPHIDetectionJobs",
            json!({"MaxResults": -7}),
            "InvalidRequestException",
            one_error(
                "maxResults",
                "Member must have value greater than or equal to 1",
            ),
        ),
        (
            "text past the entity-detection length maximum",
            "DetectEntitiesV2",
            json!({"Text": "a".repeat(20_001)}),
            "TextSizeLimitExceededException",
            one_error("text", "Member must have length less than or equal to 20000"),
        ),
        (
            "text past the ontology-linking length maximum",
            "InferRxNorm",
            json!({"Text": "a".repeat(10_001)}),
            "TextSizeLimitExceededException",
            one_error("text", "Member must have length less than or equal to 10000"),
        ),
        (
            "text past the narrower limit of the operation that was called",
            "InferSNOMEDCT",
            json!({"Text": "a".repeat(10_001)}),
            "TextSizeLimitExceededException",
            one_error("text", "Member must have length less than or equal to 5000"),
        ),
        (
            "text below its length minimum",
            "DetectEntitiesV2",
            json!({"Text": ""}),
            "InvalidRequestException",
            one_error("text", "Member must have length greater than or equal to 1"),
        ),
        (
            "a language code the enum does not carry",
            "StartEntitiesDetectionV2Job",
            start_body(vec![("LanguageCode", json!("fr"))]),
            "InvalidRequestException",
            one_error(
                "languageCode",
                "Member must satisfy enum value set: [en]",
            ),
        ),
        (
            "a request token outside its pattern",
            "StartEntitiesDetectionV2Job",
            start_body(vec![("ClientRequestToken", json!("bad token"))]),
            "InvalidRequestException",
            one_error(
                "clientRequestToken",
                r"Member must satisfy regular expression pattern: ^[a-zA-Z0-9-]+$",
            ),
        ),
    ];

    let router = router();
    for (case, operation, body, code, message) in cases {
        let (status, answer) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some(code),
            "case {case:?}: expected {code}, got {answer}"
        );
        assert_eq!(
            error_message(&answer),
            Some(message.as_str()),
            "case {case:?}: expected {message:?}, got {answer}"
        );
    }
}

/// RULE: every error body this service answers under one of its MODELLED error codes
/// reports its sentence in the `Message` member those shapes declare — the constraint
/// report the framework renders before any handler runs included — while a failure whose
/// class this model does not declare keeps the member the framework wrote it in.
///
/// The rows span the class the rule generalises over: each constraint kind (pattern, both
/// length bounds, the numeric bounds, the enum set, an absent member), the member and its
/// nesting, several operations and job families, both error codes this service names for a
/// bad value, and the sentences handlers serialize themselves.
#[tokio::test]
async fn every_modelled_error_reports_its_sentence_in_the_message_member() {
    let router = router();

    // The job a handler-produced refusal needs: a stop that names a job in a terminal
    // status is a modelled error a handler serialized, so it pins the same member on the
    // handler side of the walk.
    let terminal = start_job(&router).await;
    let (status, answer) = call(
        &router,
        "StopEntitiesDetectionV2Job",
        &json!({"JobId": terminal.clone()}),
    )
    .await;
    assert_eq!(
        status, 200,
        "stop a running job: expected 200, got {status} {answer}"
    );
    // Wait for the stop the clock owes, so the next stop of that job is the
    // already-terminal refusal rather than a second accepted stop.
    for _ in 0..600 {
        if describe_job(&router, &terminal).await["JobStatus"].as_str() == Some("STOPPED") {
            break;
        }
        wait(50);
    }

    // (case, operation, body, the code expected, the whole sentence expected)
    let cases: Vec<(&str, &str, Value, &str, String)> = vec![
        (
            "a job id outside its pattern",
            "DescribePHIDetectionJob",
            json!({"JobId": "bad$id!"}),
            "InvalidRequestException",
            one_error(
                "jobId",
                &format!("Member must satisfy regular expression pattern: {NAME_PATTERN}"),
            ),
        ),
        (
            "the same member of another job family, past its length maximum",
            "DescribeEntitiesDetectionV2Job",
            json!({"JobId": "j".repeat(33)}),
            "InvalidRequestException",
            one_error("jobId", "Member must have length less than or equal to 32"),
        ),
        (
            "a required member left out",
            "StopEntitiesDetectionV2Job",
            json!({}),
            "InvalidRequestException",
            "1 validation error detected: Value null at 'jobId' failed to satisfy constraint: \
             Member must not be null"
                .to_string(),
        ),
        (
            "a filter member outside its pattern, nested one level down",
            "ListPHIDetectionJobs",
            json!({"Filter": {"JobName": "bad#name#!"}}),
            "InvalidRequestException",
            one_error(
                "filter.jobName",
                &format!("Member must satisfy regular expression pattern: {NAME_PATTERN}"),
            ),
        ),
        (
            "a page size above its range maximum",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 501}),
            "InvalidRequestException",
            one_error(
                "maxResults",
                "Member must have value less than or equal to 500",
            ),
        ),
        (
            "a page size below its range minimum",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 0}),
            "InvalidRequestException",
            one_error(
                "maxResults",
                "Member must have value greater than or equal to 1",
            ),
        ),
        (
            "a language code the enum does not carry",
            "StartEntitiesDetectionV2Job",
            start_body(vec![("LanguageCode", json!("de"))]),
            "InvalidRequestException",
            one_error("languageCode", "Member must satisfy enum value set: [en]"),
        ),
        (
            "text past its length maximum, this service's other refusal code",
            "DetectEntitiesV2",
            json!({"Text": "a".repeat(20_001)}),
            "TextSizeLimitExceededException",
            one_error("text", "Member must have length less than or equal to 20000"),
        ),
        (
            "text below its length minimum",
            "InferRxNorm",
            json!({"Text": ""}),
            "InvalidRequestException",
            one_error("text", "Member must have length greater than or equal to 1"),
        ),
        (
            "a role ARN outside the modelled shape, worded by this service",
            "StartEntitiesDetectionV2Job",
            start_body(vec![("DataAccessRoleArn", json!("not-a-valid-arn"))]),
            "InvalidRequestException",
            ROLE_ARN_INVALID.to_string(),
        ),
        (
            "an unknown job, a sentence a handler serialized",
            "DescribeEntitiesDetectionV2Job",
            json!({"JobId": "nosuchjob"}),
            "ResourceNotFoundException",
            "Could not find specified job.".to_string(),
        ),
        (
            "a stop of a job that has finished, another handler's sentence",
            "StopEntitiesDetectionV2Job",
            json!({"JobId": terminal.clone()}),
            "InvalidRequestException",
            ALREADY_TERMINAL.to_string(),
        ),
    ];

    for (case, operation, body, code, sentence) in cases {
        let (status, answer) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some(code),
            "case {case:?}: expected {code}, got {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some(sentence.as_str()),
            "case {case:?}: expected {sentence:?} in the modelled Message member, got {answer}"
        );
        assert!(
            answer["message"].is_null(),
            "case {case:?}: the sentence must be carried under ONE member, got {answer}"
        );
    }

    // A failure whose class this model does not declare — the scaffold's own 501 — is
    // answered exactly as the framework rendered it, in the member it wrote.
    let (status, answer) = call(
        &router,
        "DetectEntities",
        &json!({"Text": "Known type 2 diabetes mellitus."}),
    )
    .await;
    assert_eq!(
        status, 501,
        "case a scaffolded operation: expected 501, got {status} {answer}"
    );
    assert!(
        answer["Message"].is_null() && answer["message"].is_string(),
        "case a scaffolded operation: expected the framework's own member, got {answer}"
    );
}

/// RULE: the clause states the member and the constraint, and never the value the caller
/// submitted — whatever member it was and however distinctive the value.
#[tokio::test]
async fn a_refusal_never_echoes_the_submitted_value() {
    // (case, operation, body, the submitted value no message may carry)
    let cases: Vec<(&str, &str, Value, String)> = vec![
        (
            "a job id",
            "DescribeEntitiesDetectionV2Job",
            json!({"JobId": "patient#4711#mrn!"}),
            "patient#4711#mrn!".to_string(),
        ),
        (
            "a filter job name",
            "ListEntitiesDetectionV2Jobs",
            json!({"Filter": {"JobName": "ward#3#oncology!"}}),
            "ward#3#oncology!".to_string(),
        ),
        (
            "clinical text past its limit",
            "DetectEntitiesV2",
            json!({"Text": format!("{}{}", "Mr Nemo takes 50 mg Ibuprofen. ", "a".repeat(20_001))}),
            "Mr Nemo takes 50 mg Ibuprofen.".to_string(),
        ),
        (
            "a page size",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 99_999}),
            "99999".to_string(),
        ),
    ];

    let router = router();
    for (case, operation, body, submitted) in cases {
        let (status, answer) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        let message = error_message(&answer).unwrap_or_default();
        assert!(
            !message.contains(&submitted),
            "case {case:?}: the refusal must not echo the submitted value, got {message:?}"
        );
        assert!(
            message.contains("failed to satisfy constraint: Member must"),
            "case {case:?}: the refusal must state the constraint, got {message:?}"
        );
    }
}

/// RULE: only a value OUTSIDE a published bound is refused — each bound's own extremes
/// are accepted and reach the operation, which answers whatever it answers for a valid
/// request.
#[tokio::test]
async fn a_value_at_a_published_bound_is_accepted() {
    // (case, operation, body, the status expected). 501 is the scaffold's own answer for
    // an operation nobody has implemented yet, and 400 the operation's OWN refusal of a
    // well-formed job id that names no job: the point of each row is that the request was
    // NOT refused at the boundary, which the message check below is what pins.
    let cases: Vec<(&str, &str, Value, u16)> = vec![
        (
            "the page-size minimum",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 1}),
            200,
        ),
        (
            "the page-size maximum",
            "ListEntitiesDetectionV2Jobs",
            json!({"MaxResults": 500}),
            200,
        ),
        (
            "a job id at its length maximum",
            "DescribeEntitiesDetectionV2Job",
            json!({"JobId": "j".repeat(32)}),
            400,
        ),
        (
            "a filter job name at its length maximum",
            "ListEntitiesDetectionV2Jobs",
            json!({"Filter": {"JobName": "n".repeat(256)}}),
            200,
        ),
        (
            "text at the entity-detection length maximum",
            "DetectEntitiesV2",
            json!({"Text": "a".repeat(20_000)}),
            501,
        ),
        (
            "text at the ontology-linking length maximum",
            "InferRxNorm",
            json!({"Text": "a".repeat(10_000)}),
            200,
        ),
        (
            "text at its length minimum",
            "InferRxNorm",
            json!({"Text": "a"}),
            200,
        ),
    ];

    let router = router();
    for (case, operation, body, expected) in cases {
        let (status, answer) = call(&router, operation, &body).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} {answer}"
        );
        let message = error_message(&answer).unwrap_or_default();
        assert!(
            !message.contains("failed to satisfy constraint"),
            "case {case:?}: a value at a published bound must reach the operation rather \
             than be refused at the boundary, got {message:?}"
        );
    }
}

/// RULE: the text-size limit of an operation is a number of CHARACTERS of the submitted
/// text, one per Unicode code point — so text of as many code points as the limit allows is
/// analysed however many bytes encode it and however many UTF-16 code units an SDK runtime
/// indexes it as, and only the code point PAST the limit is refused, with
/// `TextSizeLimitExceededException` naming that operation's own limit.
///
/// The rows span the class the rule generalises over: the encoded width of the character the
/// text is made of (two bytes and one UTF-16 code unit, three bytes and one code unit, and
/// four bytes and TWO code units, which is the case a UTF-16 count refuses early), the
/// operation and so the limit (20 000 characters for identifier detection, 10 000 for
/// ontology linking against RxNorm, 5 000 for SNOMED CT), and each side of that limit.
#[tokio::test]
async fn the_text_size_limit_counts_code_points_whatever_encodes_them() {
    // The characters a row's text is made of: a two-byte Latin letter, a three-byte CJK
    // ideograph, and an astral symbol, which is four bytes and two UTF-16 code units.
    let characters: [(&str, &str); 3] = [
        ("a two-byte character", "\u{e9}"),
        ("a three-byte character", "\u{4e2d}"),
        ("an astral character", "\u{1f321}"),
    ];
    // (operation, the limit it publishes, the status it answers an accepted text with)
    let operations: [(&str, usize, u16); 3] = [
        ("DetectPHI", 20_000, 200),
        ("InferRxNorm", 10_000, 200),
        ("InferSNOMEDCT", 5_000, 200),
    ];

    let router = router();
    for (character_case, character) in characters {
        for (operation, limit, accepted) in operations {
            // Text of exactly `limit` code points is analysed.
            let case = format!("{operation} at its limit in {character_case}");
            let (status, answer) = call(
                &router,
                operation,
                &json!({"Text": character.repeat(limit)}),
            )
            .await;
            assert_eq!(
                status, accepted,
                "case {case:?}: expected {accepted} for text of {limit} code points, got \
                 {status} {answer}"
            );

            // One code point past it is refused, in this service's own text-size class.
            let case = format!("{operation} one {character_case} past its limit");
            let (status, answer) = call(
                &router,
                operation,
                &json!({"Text": character.repeat(limit + 1)}),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400 for text of {} code points, got {status} {answer}",
                limit + 1
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("TextSizeLimitExceededException"),
                "case {case:?}: expected TextSizeLimitExceededException, got {answer}"
            );
            let expected = one_error(
                "text",
                &format!("Member must have length less than or equal to {limit}"),
            );
            assert_eq!(
                error_message(&answer),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {answer}"
            );
        }
    }
}

/// The characters a mixed-width document is built from, in rising encoded width: an ASCII
/// letter (one byte, one UTF-16 code unit), a Latin letter carrying a diacritic (two bytes,
/// one unit), a CJK ideograph (three bytes, one unit) and an astral symbol (four bytes, TWO
/// units). A document cycling through them is one code point per character while being longer
/// than that in both of the other two units.
const MIXED_WIDTH_CHARACTERS: [char; 4] = ['a', '\u{e9}', '\u{4e2d}', '\u{1f489}'];

/// How a row of the mixed-width table writes a document of a given number of code points.
type WriteDocument = fn(usize) -> String;

/// A document of exactly `code_points` Unicode code points whose characters differ in how
/// many bytes and UTF-16 code units encode them.
fn mixed_width_text(code_points: usize) -> String {
    MIXED_WIDTH_CHARACTERS
        .iter()
        .cycle()
        .take(code_points)
        .collect()
}

/// A document of exactly `code_points` Unicode code points that is ASCII except for its last
/// character, an astral symbol: exactly ONE UTF-16 code unit more than it has code points,
/// which is the narrowest text a UTF-16 count refuses at a limit a code-point count admits.
fn one_astral_character_text(code_points: usize) -> String {
    let mut text = "a".repeat(code_points.saturating_sub(1));
    text.push('\u{1f489}');
    text
}

/// RULE: the text-size limit of an operation is a number of CHARACTERS of the submitted
/// text, one per Unicode code point, so a document of as many code points as the limit
/// allows is analysed however its characters are encoded — including text whose UTF-16
/// encoding is LONGER than the limit — and only the code point past the limit is refused,
/// with `TextSizeLimitExceededException` naming that operation's own limit.
///
/// The rows span the class the rule generalises over where the homogeneous rows above do
/// not: documents MIXING characters of every encoded width (one, two, three and four bytes;
/// one and two UTF-16 code units), a document that is a single astral character away from
/// pure ASCII — one UTF-16 code unit past the limit, so the tightest discriminating case —
/// and every synchronous text operation this emulator serves, each with its own published
/// limit (20 000 characters for identifier detection, 10 000 for ontology linking against
/// ICD-10-CM and against RxNorm, 5 000 for SNOMED CT) and each side of it.
#[tokio::test]
async fn the_text_size_limit_counts_code_points_of_mixed_width_text() {
    // (case, how a document of a given number of code points is written)
    let documents: [(&str, WriteDocument); 2] = [
        ("characters of every encoded width", mixed_width_text),
        ("one astral character in ASCII", one_astral_character_text),
    ];
    // (operation, the limit it publishes)
    let operations: [(&str, usize); 4] = [
        ("DetectPHI", 20_000),
        ("InferICD10CM", 10_000),
        ("InferRxNorm", 10_000),
        ("InferSNOMEDCT", 5_000),
    ];

    let router = router();
    for (document_case, write) in documents {
        for (operation, limit) in operations {
            let text = write(limit);
            let code_points = text.chars().count();
            let units = text.encode_utf16().count();
            assert_eq!(
                code_points, limit,
                "case {operation} with {document_case}: the document must hold exactly {limit} \
                 code points, got {code_points}"
            );
            assert!(
                units > limit,
                "case {operation} with {document_case}: the document must encode to more than \
                 {limit} UTF-16 code units for the case to discriminate, got {units}"
            );

            // A document of exactly `limit` code points is analysed, whatever it encodes to.
            let case = format!("{operation} at its limit in {document_case}");
            let (status, answer) = call(&router, operation, &json!({"Text": text})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 for {code_points} code points ({units} UTF-16 \
                 code units), got {status} {answer}"
            );
            assert!(
                answer["Entities"].is_array(),
                "case {case:?}: expected the analysed entities, got {answer}"
            );
            assert!(
                answer["ModelVersion"]
                    .as_str()
                    .is_some_and(|version| !version.is_empty()),
                "case {case:?}: expected a non-empty ModelVersion, got {answer}"
            );

            // One code point past it is refused, naming the limit of the operation asked.
            let text = write(limit + 1);
            let case = format!("{operation} one code point past its limit in {document_case}");
            let (status, answer) = call(&router, operation, &json!({"Text": text})).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400 for {} code points, got {status} {answer}",
                limit + 1
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("TextSizeLimitExceededException"),
                "case {case:?}: expected TextSizeLimitExceededException, got {answer}"
            );
            let expected = one_error(
                "text",
                &format!("Member must have length less than or equal to {limit}"),
            );
            assert_eq!(
                error_message(&answer),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {answer}"
            );
        }
    }
}

/// RULE: the character count an answer REPORTS is a separate quantity from the limit the
/// request was measured against — `InferSNOMEDCT` reports the characters of the processed
/// document in the UTF-16 code units its offsets are in
/// (`smithy_query(query="shape",shape="Characters")`: `OriginalTextCharacters`), while the
/// limit it admitted the document against is a number of code points — so a document at the
/// limit is analysed AND reports a count above it.
#[tokio::test]
async fn the_reported_character_count_is_not_the_count_the_limit_is_measured_in() {
    // (case, the document, the limit it is at, the UTF-16 count expected)
    let rows: [(&str, String, usize); 3] = [
        (
            "an all-astral document at the limit",
            "\u{1f489}".repeat(5_000),
            5_000,
        ),
        (
            "a mixed-width document at the limit",
            mixed_width_text(5_000),
            5_000,
        ),
        (
            "an ASCII document at the limit",
            "a".repeat(5_000),
            5_000,
        ),
    ];

    let router = router();
    for (case, text, limit) in rows {
        let units = text.encode_utf16().count();
        let (status, answer) = call(&router, "InferSNOMEDCT", &json!({"Text": text})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 for a document of {limit} code points, got {status} \
             {answer}"
        );
        let reported = answer["Characters"]["OriginalTextCharacters"].as_u64();
        assert_eq!(
            reported,
            Some(u64::try_from(units).expect("a character count fits a u64")),
            "case {case:?}: expected the {units} UTF-16 code units of the document, got {answer}"
        );
    }
}

/// RULE: a data-access role ARN the caller provided outside the modelled IAM role ARN
/// shape is refused with the service's own reason tag — whichever of that member's
/// constraints it broke and whichever job family's start call carried it — while a
/// well-formed one is not refused and an absent one is stated as the absent member it is.
#[tokio::test]
async fn a_provided_data_access_role_arn_outside_its_shape_is_tagged() {
    // (case, operation, the ARN the request carried, the whole message expected)
    let malformed: Vec<(&str, &str, Value)> = vec![
        (
            "an ARN that is not an ARN at all",
            "StartEntitiesDetectionV2Job",
            json!("not-a-valid-arn"),
        ),
        (
            "an ARN of the right length outside the pattern",
            "StartEntitiesDetectionV2Job",
            json!("arn:aws:iam::123456789012:user/NotARole"),
        ),
        (
            "an ARN whose account id is not twelve digits",
            "StartEntitiesDetectionV2Job",
            json!("arn:aws:iam::12345:role/CMRole"),
        ),
        (
            "an ARN naming no role path",
            "StartEntitiesDetectionV2Job",
            json!("arn:aws:iam::123456789012:role/"),
        ),
        (
            "an ARN past the length maximum",
            "StartEntitiesDetectionV2Job",
            json!(format!("arn:aws:iam::123456789012:role/{}", "r".repeat(2048))),
        ),
        (
            "the same member of another job family",
            "StartPHIDetectionJob",
            json!("not-a-valid-arn"),
        ),
        (
            "the same member of the RxNorm job family",
            "StartRxNormInferenceJob",
            json!("short"),
        ),
    ];

    let router = router();
    for (case, operation, arn) in malformed {
        let body = start_body(vec![("DataAccessRoleArn", arn)]);
        let (status, answer) = call(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("InvalidRequestException"),
            "case {case:?}: expected InvalidRequestException, got {answer}"
        );
        assert_eq!(
            error_message(&answer),
            Some(ROLE_ARN_INVALID),
            "case {case:?}: expected {ROLE_ARN_INVALID:?}, got {answer}"
        );
        assert_eq!(
            error_message(&answer)
                .unwrap_or_default()
                .matches("dataAccessRoleArn")
                .count(),
            1,
            "case {case:?}: the member must be named once, got {answer}"
        );
    }

    // An absent ARN is a fact of the request's shape, not an ARN that was provided, so it
    // is stated as the absent member it is.
    let mut absent = start_body(vec![]);
    absent
        .as_object_mut()
        .expect("the start body is an object")
        .remove("DataAccessRoleArn");
    let (status, answer) = call(&router, "StartEntitiesDetectionV2Job", &absent).await;
    assert_eq!(
        status, 400,
        "case an absent role ARN: expected 400, got {status} {answer}"
    );
    assert_eq!(
        error_message(&answer),
        Some(
            "1 validation error detected: Value null at 'dataAccessRoleArn' failed to satisfy \
             constraint: Member must not be null"
        ),
        "case an absent role ARN: expected the absent-member clause, got {answer}"
    );

    // A well-formed ARN is not refused: every implemented job family starts the job.
    for (operation, expected) in [
        ("StartEntitiesDetectionV2Job", 200_u16),
        ("StartPHIDetectionJob", 200),
        ("StartICD10CMInferenceJob", 200),
        ("StartSNOMEDCTInferenceJob", 200),
        ("StartRxNormInferenceJob", 200),
    ] {
        let (status, answer) = call(&router, operation, &start_body(vec![])).await;
        assert_eq!(
            status, expected,
            "case a well-formed role ARN on {operation:?}: expected {expected}, got {status} \
             {answer}"
        );
    }
}

/// RULE: a stop naming a job that has already reached a terminal status is refused with
/// the modelled client error, and the stored job is unchanged by the refused call — while
/// a job still running is stopped, and repeating the stop before it takes effect is the
/// same request again.
#[tokio::test]
async fn stopping_a_job_in_a_terminal_status_is_refused() {
    let router = router();

    // The two terminal statuses a job of this emulator can be driven to: the one the
    // clock owes a started job, and the one a stop that took effect leaves behind.
    let failed = start_job(&router).await;
    let stopped = start_job(&router).await;

    // A job still running is stopped, and the repeated stop before it takes effect is
    // accepted: `STOP_REQUESTED` is not terminal.
    for attempt in ["the first stop", "the stop repeated while it is pending"] {
        let (status, answer) = call(
            &router,
            "StopEntitiesDetectionV2Job",
            &json!({"JobId": stopped.clone()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {attempt:?}: a job still running must be stoppable, got {status} {answer}"
        );
        assert_eq!(
            answer["JobId"].as_str(),
            Some(stopped.as_str()),
            "case {attempt:?}: expected the JobId back, got {answer}"
        );
    }

    // Both transitions are due on the clock: the stop's move to STOPPED, and the started
    // job's own move to its terminal status.
    wait(900);

    for (case, job_id, expected_status) in [
        ("a job the clock finished", &failed, "FAILED"),
        ("a job a stop finished", &stopped, "STOPPED"),
    ] {
        let before = describe_job(&router, job_id).await;
        assert_eq!(
            before["JobStatus"].as_str(),
            Some(expected_status),
            "case {case:?}: expected {expected_status}, got {before}"
        );

        let (status, answer) = call(
            &router,
            "StopEntitiesDetectionV2Job",
            &json!({"JobId": job_id.clone()}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("InvalidRequestException"),
            "case {case:?}: expected InvalidRequestException, got {answer}"
        );
        assert_eq!(
            error_message(&answer),
            Some(ALREADY_TERMINAL),
            "case {case:?}: expected {ALREADY_TERMINAL:?}, got {answer}"
        );
        assert!(
            answer["JobId"].is_null(),
            "case {case:?}: a refused stop answers no JobId, got {answer}"
        );

        let after = describe_job(&router, job_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused stop must change nothing, got {after}"
        );
    }

    // A stop that names no stored job is the not-found refusal, not the terminal-state
    // one: both are answered with the same status, so the two failures are told apart by
    // their error code and their message.
    let (status, answer) = call(
        &router,
        "StopEntitiesDetectionV2Job",
        &json!({"JobId": "nosuchjob"}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case an unknown job: expected 400, got {status} {answer}"
    );
    assert_eq!(
        answer["__type"].as_str(),
        Some("ResourceNotFoundException"),
        "case an unknown job: expected ResourceNotFoundException, got {answer}"
    );
    assert_ne!(
        error_message(&answer),
        Some(ALREADY_TERMINAL),
        "case an unknown job: expected its own message, got {answer}"
    );
}

/// What a text operation answers for a document whose JSON escapes a UTF-16 surrogate
/// outside a pair: the modelled `InvalidEncodingException` and its one fixed sentence.
const INVALID_ENCODING: &str = "Please provide a valid utf-8 encoded text.";

/// A body whose `Text` is `note`, written as the bytes of the request so an escape no
/// Rust `String` can hold still reaches the service.
fn text_body(note: &str) -> String {
    format!(r#"{{"Text":"{note}"}}"#)
}

/// RULE: a submitted document whose JSON escapes a UTF-16 surrogate that is not part of a
/// pair denotes no character, so there is no valid UTF-8 encoding of it: every operation
/// that takes clinical text refuses it with the modelled `InvalidEncodingException`
/// (HTTP 400) and its one fixed sentence, which echoes nothing of the document — and the
/// same document with the COMPLETE pair in that position is analysed, before and after.
///
/// The rows span the class: both halves of the pair alone, a half at the end of the
/// document, two halves in the wrong order, and every operation of this model that
/// declares the error. The error is not the codec's: `ValidationException` is not in this
/// service's error set, and a message carrying the decoder's own diagnostic would quote a
/// fragment of a patient's note back to the caller.
#[tokio::test]
async fn text_escaping_an_unpaired_surrogate_is_refused_as_an_encoding_failure() {
    let router = router();
    // (case, the `Text` as the request writes it)
    let unpaired: &[(&str, &str)] = &[
        ("an unpaired high half", r"Admission note \ud83d: John Doe was seen."),
        ("an unpaired low half", r"Admission note \udccb: John Doe was seen."),
        ("a high half at the end of the note", r"Admission note \ud83d"),
        ("the halves in the wrong order", r"Admission \udccb\ud83d note"),
        ("a high half beside a complete pair", r"Note \ud83d\udccb and \ud83d here"),
    ];
    // Every operation of this model that takes clinical text and declares the error
    // (`smithy_query(query="operation",operation="DetectEntities,DetectEntitiesV2,DetectPHI,InferICD10CM,InferRxNorm,InferSNOMEDCT")`).
    let operations = [
        "DetectEntities",
        "DetectEntitiesV2",
        "DetectPHI",
        "InferICD10CM",
        "InferRxNorm",
        "InferSNOMEDCT",
    ];
    // The same note with the COMPLETE pair, which is a document the service can read.
    let paired = text_body(r"Admission note \ud83d\udccb: John Doe was seen.");

    for operation in operations {
        let (before, answered) = call_raw(&router, operation, &paired).await;
        assert_ne!(
            answered["__type"].as_str(),
            Some("InvalidEncodingException"),
            "case {operation}: the complete pair is a document the service can read, got \
             {before} {answered}"
        );
        for (case, note) in unpaired {
            let case = format!("{operation}: {case}");
            let (status, answer) = call_raw(&router, operation, &text_body(note)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} {answer}"
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("InvalidEncodingException"),
                "case {case:?}: expected the modelled encoding error, got {answer}"
            );
            assert_eq!(
                error_message(&answer),
                Some(INVALID_ENCODING),
                "case {case:?}: expected {INVALID_ENCODING:?}, got {answer}"
            );
            let message = error_message(&answer).unwrap_or_default();
            assert!(
                !message.contains("John"),
                "case {case:?}: a refusal echoes nothing of the document, got {message:?}"
            );
        }
        // The refusals changed nothing: the same complete-pair document is answered
        // exactly as it was before them.
        let (after, again) = call_raw(&router, operation, &paired).await;
        assert_eq!(
            (after, &again),
            (before, &answered),
            "case {operation}: the document with the complete pair must be answered as it \
             was before the refusals"
        );
    }

    // An operation that takes no document declares no encoding error, and one is not
    // invented for it: a job submission carrying such an escape is refused as the bad
    // request it is, under its own code.
    let (status, answer) = call_raw(
        &router,
        "StartEntitiesDetectionV2Job",
        &format!(
            r#"{{"InputDataConfig":{{"S3Bucket":"in-bucket","S3Key":"docs/"}},"OutputDataConfig":{{"S3Bucket":"out-bucket"}},"DataAccessRoleArn":"{ROLE_ARN}","LanguageCode":"en","JobName":"note \ud83d"}}"#
        ),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a job submission: expected 400, got {status} {answer}"
    );
    assert_ne!(
        answer["__type"].as_str(),
        Some("InvalidEncodingException"),
        "case a job submission: an operation that takes no document declares no encoding \
         error, got {answer}"
    );
}
