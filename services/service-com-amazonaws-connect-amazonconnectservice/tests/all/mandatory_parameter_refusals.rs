// SPDX-License-Identifier: CC0-1.0

//! WHICH parameter the contact media-processing operations NAME when they refuse a request that
//! did not carry one they cannot act without, and which refusal a body their plane could not read
//! at all gets instead.
//!
//! RULE: `Missing mandatory parameter <name>` carries ONE variable part — the name of the
//! parameter the REQUEST left absent, read off that request and never a constant: the first of the
//! parameters the operation cannot act without, in the order its plane judges them, that the
//! request carried no value for. A member holding nothing but whitespace carried no value either.
//! A value the plane cannot read into the shape its member declares is a different refusal: the
//! BODY it could not read, under the gateway's own shape and its fixed sentence, while a value the
//! URI carries keeps the validation envelope naming the member path.
//!
//! The rows span what the rule generalises over: EVERY subset of the parameters a request can
//! supply (so each member is in turn the named one and a supplied one), both operations that state
//! the sentence, each form absence takes on the wire (the member omitted, the empty string,
//! whitespace), several values outside the set the failure-mode enum admits, and both halves of
//! the body/URI split (a body member, a URI label past its bound, a query parameter outside its
//! enum).

use serde_json::{json, Map, Value};

use super::harness::{Answer, Connect};

/// An identifier of the form this service mints, so a request that carries every parameter is
/// past the presence check and answered by the contact lookup instead of by a refusal.
const SOME_ID: &str = "11111111-2222-3333-4444-555555555555";

/// A processor of the documented form: "the Amazon Resource Name (ARN) of the Lambda processor".
const SOME_PROCESSOR: &str = "arn:aws:lambda:us-east-1:000000000000:function:message-processor";

/// A member of `com.amazonaws.connect#ContactMediaProcessingFailureMode`
/// (`smithy_query(query="shape",shape="ContactMediaProcessingFailureMode")` ->
/// DELIVER_UNPROCESSED_MESSAGE | DO_NOT_DELIVER_UNPROCESSED_MESSAGE).
const SOME_FAILURE_MODE: &str = "DO_NOT_DELIVER_UNPROCESSED_MESSAGE";

/// `StartContactMediaProcessing`: `POST /contact/start-contact-media-processing`.
const START_PATH: &str = "/contact/start-contact-media-processing";

/// `StopContactMediaProcessing`: `POST /contact/stop-contact-media-processing`.
const STOP_PATH: &str = "/contact/stop-contact-media-processing";

/// The error shape the gateway in front of these operations names for a body it could not read.
const BODY_REJECTION_SHAPE: &str = "BadRequestException";

/// The sentence that gateway refuses such a body with.
const BODY_REJECTION_SENTENCE: &str = "Invalid request body";

/// The modelled `@length` maximum of `com.amazonaws.connect#InstanceId`
/// (`smithy_query(query="shape",shape="InstanceId")` -> length min 1 max 100): the bound a URI
/// label sits past, so a refusal of a member the URI carries can be told from a body rejection.
const INSTANCE_ID_MAX_LENGTH: usize = 100;

/// `(the body member, the value a request supplies it with, the name a refusal spells it by)`, in
/// the order `StartContactMediaProcessing` judges the parameters it cannot act without.
///
/// The ORDER and the NAMES are the recorded ones, and neither follows the model's input: a request
/// that carries none of the four is refused for `ProcessorArn`, and one that carries the processor
/// alone for `ProcessorFailureMode` — which is how the service names the `FailureMode` member in
/// this sentence. The two identifiers follow, the contact before the instance that holds it, as
/// the sibling `StopContactMediaProcessing` is recorded naming them.
const START_PARAMETERS: &[(&str, &str, &str)] = &[
    ("ProcessorArn", SOME_PROCESSOR, "ProcessorArn"),
    ("FailureMode", SOME_FAILURE_MODE, "ProcessorFailureMode"),
    ("ContactId", SOME_ID, "ContactId"),
    ("InstanceId", SOME_ID, "InstanceId"),
];

/// The same for `StopContactMediaProcessing`, whose input carries the two identifiers alone.
const STOP_PARAMETERS: &[(&str, &str, &str)] = &[
    ("ContactId", SOME_ID, "ContactId"),
    ("InstanceId", SOME_ID, "InstanceId"),
];

/// The text of an answered failure, whichever of the two keys this service's stacks carry it in.
fn sentence_of(answer: &Answer) -> String {
    answer
        .body
        .get("Message")
        .or_else(|| answer.body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A body carrying each of `parameters` whose bit is set in `supplied`, with the value that
/// parameter's row names.
fn body_of(parameters: &[(&str, &str, &str)], supplied: u32) -> Value {
    let mut body = Map::new();
    for (index, (member, value, _)) in parameters.iter().enumerate() {
        if supplied >> index & 1 == 1 {
            body.insert((*member).to_string(), json!(value));
        }
    }
    Value::Object(body)
}

/// The name the refusal of a request that supplied exactly `supplied` must spell, or `None` for a
/// request that supplied every parameter.
fn first_absent<'names>(
    parameters: &[(&str, &str, &'names str)],
    supplied: u32,
) -> Option<&'names str> {
    parameters
        .iter()
        .enumerate()
        .find(|(index, _)| supplied >> index & 1 == 0)
        .map(|(_, (_, _, name))| *name)
}

/// RULE: the refusal names the parameter the REQUEST left absent — walked over every subset of the
/// parameters each operation can be given, so every member is in turn the one named and one the
/// request supplied, and a request that supplies all of them is past this check entirely.
#[tokio::test]
async fn a_refusal_names_the_first_parameter_the_request_left_absent() {
    let connect = Connect::new();
    for (operation, path, parameters) in [
        ("StartContactMediaProcessing", START_PATH, START_PARAMETERS),
        ("StopContactMediaProcessing", STOP_PATH, STOP_PARAMETERS),
    ] {
        for supplied in 0..(1u32 << parameters.len()) {
            let body = body_of(parameters, supplied);
            let case = format!("{operation} carrying {body}");
            let answer = connect.send_answer("POST", path, Some(body.clone())).await;
            let actual = sentence_of(&answer);
            match first_absent(parameters, supplied) {
                Some(name) => {
                    let expected = format!("Missing mandatory parameter {name}");
                    assert_eq!(
                        answer.status, 400,
                        "case {case:?}: expected HTTP 400, got {} {}",
                        answer.status, answer.body
                    );
                    assert_eq!(
                        answer.error_code, "InvalidRequestException",
                        "case {case:?}: expected InvalidRequestException, got {:?} {}",
                        answer.error_code, answer.body
                    );
                    assert_eq!(
                        actual, expected,
                        "case {case:?}: expected {expected:?}, got {actual:?}"
                    );
                }
                None => {
                    // Every parameter was carried, so nothing is missing: this request is
                    // answered by the contact lookup, which finds no contact of this store.
                    assert_eq!(
                        answer.status, 404,
                        "case {case:?}: expected the lookup's HTTP 404, got {} {}",
                        answer.status, answer.body
                    );
                    assert!(
                        !actual.starts_with("Missing mandatory parameter"),
                        "case {case:?}: a complete request names no missing parameter, got \
                         {actual:?}"
                    );
                }
            }
        }
    }
}

/// RULE (the same one, over the forms absence takes on the wire): a member the body omits, or
/// carries holding nothing but whitespace, carried no value — so the refusal names THAT member
/// while every other parameter was supplied.
#[tokio::test]
async fn a_parameter_holding_nothing_is_a_parameter_the_request_did_not_carry() {
    let connect = Connect::new();
    // The empty forms, over the members whose value this operation's plane reads as it was sent.
    // A JSON null is not one of them: `null` is no string at all, so the plane refuses the
    // document before any member is read. `FailureMode` takes only the first form: the plane
    // holds it to the set its enum admits before the handler sees it, so its other forms are the
    // body-rejection rule below.
    let empty_forms: [(&str, Option<Value>); 3] = [
        ("the member omitted", None),
        ("the empty string", Some(json!(""))),
        ("whitespace", Some(json!(" \t "))),
    ];
    for (operation, path, parameters) in [
        ("StartContactMediaProcessing", START_PATH, START_PARAMETERS),
        ("StopContactMediaProcessing", STOP_PATH, STOP_PARAMETERS),
    ] {
        for (member, _, name) in parameters {
            for (form, empty) in &empty_forms {
                if *member == "FailureMode" && empty.is_some() {
                    continue;
                }
                let mut body = body_of(parameters, u32::MAX);
                let object = body.as_object_mut().expect("a body of members");
                match empty {
                    Some(value) => {
                        object.insert((*member).to_string(), value.clone());
                    }
                    None => {
                        object.remove(*member);
                    }
                }
                let case = format!("{operation} with {member} as {form}");
                let expected = format!("Missing mandatory parameter {name}");
                let answer = connect.send_answer("POST", path, Some(body)).await;
                let actual = sentence_of(&answer);
                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: expected HTTP 400, got {} {}",
                    answer.status, answer.body
                );
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected {expected:?}, got {actual:?}"
                );
            }
        }
    }
}

/// RULE (a body the plane could not read): a value outside the set the failure-mode enum admits is
/// not a body `StartContactMediaProcessing` is reached with at all — the gateway in front of it
/// refuses the body under its own shape, with its fixed sentence, naming no shape in the document
/// and quoting nothing the caller sent — while a value the URI carries, whichever rule it breaks,
/// is refused in the validation envelope that names the member path instead.
#[tokio::test]
async fn a_value_the_failure_mode_enum_does_not_admit_is_the_body_the_gateway_could_not_read() {
    let connect = Connect::new();
    let refused = [
        ("a mode of no enum", "DELIVER_EVERYTHING"),
        ("an admitted mode in lower case", "deliver_unprocessed_message"),
        ("an admitted mode misspelled", "DO_NOT_DELIVER_UNPROCESSED"),
        ("the empty string", ""),
        ("whitespace", "   "),
    ];
    for (case, mode) in refused {
        let mut body = body_of(START_PARAMETERS, u32::MAX);
        body.as_object_mut()
            .expect("a body of members")
            .insert("FailureMode".to_string(), json!(mode));
        let answer = connect.send_answer("POST", START_PATH, Some(body)).await;
        let actual = sentence_of(&answer);
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, BODY_REJECTION_SHAPE,
            "case {case:?}: expected {BODY_REJECTION_SHAPE}, got {:?} {}",
            answer.error_code, answer.body
        );
        assert_eq!(
            actual, BODY_REJECTION_SENTENCE,
            "case {case:?}: expected {BODY_REJECTION_SENTENCE:?}, got {actual:?}"
        );
        assert!(
            answer.body.get("__type").is_none(),
            "case {case:?}: the gateway's document names no shape in the body, got {}",
            answer.body
        );
        assert!(
            !answer.body.to_string().contains(mode) || mode.trim().is_empty(),
            "case {case:?}: the refusal quotes nothing the caller sent, got {}",
            answer.body
        );
    }

    // The contrast, through the SAME split: a value the URI carries that breaks the bound its
    // member admits — the `InstanceId` LABEL of `EvaluateDataTableValues`, past the `@length`
    // maximum of `com.amazonaws.connect#InstanceId`
    // (`smithy_query(query="shape",shape="InstanceId")` -> min 1 max 100) — is no body the gateway
    // read, so the refusal it raises before any handler runs keeps the validation envelope that
    // names the member path, not the gateway's shape and sentence.
    let past_the_bound = "k".repeat(INSTANCE_ID_MAX_LENGTH + 1);
    let answer = connect
        .send_answer(
            "POST",
            &format!("/data-tables/{past_the_bound}/{SOME_ID}/values/evaluate"),
            Some(json!({
                "Values": [{
                    "AttributeNames": ["price"],
                    "PrimaryValues": [{ "AttributeName": "sku", "Value": "a" }],
                }],
            })),
        )
        .await;
    let actual = sentence_of(&answer);
    assert_eq!(
        answer.status, 400,
        "a label past its bound: expected HTTP 400, got {} {}",
        answer.status, answer.body
    );
    assert!(
        answer.error_code.starts_with("ValidationException"),
        "a label past its bound: expected the validation envelope, got {:?} {}",
        answer.error_code,
        answer.body
    );
    assert!(
        actual.contains("'instanceId'"),
        "a label past its bound: expected the member path named, got {actual:?}"
    );

    // The same contrast for a value the query string carries: the `status` of
    // `ListTestCaseExecutions`, refused by the operation itself in that envelope.
    let answer = connect
        .send_answer(
            "GET",
            &format!("/test-case-executions/{SOME_ID}?status=FINISHED"),
            None,
        )
        .await;
    let actual = sentence_of(&answer);
    assert_eq!(
        answer.status, 400,
        "a query parameter outside its enum: expected HTTP 400, got {} {}",
        answer.status, answer.body
    );
    assert!(
        answer.error_code.starts_with("ValidationException"),
        "a query parameter outside its enum: expected the validation envelope, got {:?} {}",
        answer.error_code,
        answer.body
    );
    assert!(
        actual.contains("'status'"),
        "a query parameter outside its enum: expected the member path named, got {actual:?}"
    );
}
