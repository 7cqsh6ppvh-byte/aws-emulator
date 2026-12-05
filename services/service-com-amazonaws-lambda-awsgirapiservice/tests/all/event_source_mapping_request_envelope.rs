// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two things a `CreateEventSourceMapping` is held to BEFORE the
//! mapping it asks for is looked at: the size of the request itself, and whether its
//! `KMSKeyArn` names a key at all.
//!
//! RULE 1 — a request whose BODY passes the quota published for the operation it addresses is
//! refused `413` with the error code AWS's own answer names
//! (`RequestEntityTooLargeException`, the status of the model's `RequestTooLargeException`,
//! `smithy_query(query="shape", shape="RequestTooLargeException")`), stating that quota and
//! that operation: `Request must be smaller than <quota> bytes for the <operation>
//! operation`. The quota is per operation, and `CreateEventSourceMapping`'s is 5120 bytes, so
//! a body at it is accepted and one byte past it is refused — before the request is read as
//! that operation's input at all, so nothing is created.
//!
//! RULE 2 — `KMSKeyArn` is "The ARN of the Key Management Service (KMS) customer managed key
//! that Lambda uses to encrypt your function's filter criteria"
//! (`smithy_query(query="doc", shape="CreateEventSourceMappingRequest", member="KMSKeyArn")`),
//! while the member's own pattern admits any ARN of any service up to its 10000-character
//! maximum (`smithy_query(query="shape", shape="KMSKeyArn")`). So a value that names no key —
//! an ARN of another service, an ARN of the key service whose resource is neither a key id nor
//! an alias, a key id that is no identifier KMS ever issues — is refused with the modelled
//! `InvalidParameterValueException` (HTTP 400, `$.Type` `User`) on the request alone: there is
//! no key to resolve, so no criteria could ever be sealed under it, and no mapping is created.
//!
//! The rows differ along what each rule generalises over: for the size, the body's length at
//! and around the quota (far under, one byte under, exactly it, one byte over, far over); for
//! the key, the FORM of the identifier (a single-Region key id, a multi-Region one, an alias,
//! an ARN of another service, a key ARN with no key id, a key id padded to text no key service
//! issues) and the empty value the member's own pattern admits. Every row drives real HTTP
//! requests through the router and reads back through `ListEventSourceMappings` and
//! `GetEventSourceMapping`.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::INVALID_FILTER_CRITERIA_KEY_ARN_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    create_function, create_mapping, create_request, get_mapping, list_mappings, refusal_message,
    router_on, KINESIS_SOURCE,
};

/// The modelled error a request naming no key is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The error code AWS's own answer to an oversize request names, which is the one the refusal
/// carries in `x-amzn-errortype`.
const REQUEST_TOO_LARGE: &str = "RequestEntityTooLargeException";

/// The class AWS marks a refusal of the caller's own request with.
const USER_FAULT: &str = "User";

/// The request-body quota AWS publishes for this operation, in bytes — the figure its own
/// refusal states.
const CREATE_MAPPING_QUOTA_BYTES: usize = 5_120;

/// The longest value a tag may carry (`TagValue`, `@length(0, 256)`), which is what bounds how
/// much one padding tag adds to a request body.
const MAX_TAG_VALUE_LEN: usize = 256;

/// Lambda alone: both rules are about what the control plane refuses, so nothing the ARNs name
/// has to exist.
fn emulator() -> MultiServiceRouter {
    router_on(&Arc::new(engine::InMemoryEngine::new()))
}

/// The serialized length of `body`, which is the number of bytes the request carries.
fn body_bytes(body: &Value) -> usize {
    serde_json::to_vec(body)
        .expect("the test request body must serialize")
        .len()
}

/// A `CreateEventSourceMapping` body for `function` on an Amazon Kinesis data stream whose
/// serialized form is EXACTLY `target` bytes.
///
/// The padding is carried in tags, whose values are bounded at [`MAX_TAG_VALUE_LEN`], so a
/// body of a few kilobytes takes a handful of them; every character added to a value adds one
/// byte to the body, which is what lets the last one land on the target exactly.
fn body_of_size(function: &str, target: usize) -> Value {
    let assembled = |tags: &Map<String, Value>| {
        create_request(
            function,
            Some(KINESIS_SOURCE),
            &json!({
                "StartingPosition": "LATEST",
                "Tags": Value::Object(tags.clone()),
            }),
        )
    };
    let mut tags = Map::new();
    let mut index = 0usize;
    loop {
        let key = format!("pad-{index:03}");
        tags.insert(key.clone(), json!(""));
        let empty = body_bytes(&assembled(&tags));
        assert!(
            empty <= target,
            "a body of {target} bytes is too small to assemble: {empty} bytes without padding"
        );
        let fill = (target - empty).min(MAX_TAG_VALUE_LEN);
        tags.insert(key, json!("v".repeat(fill)));
        let assembled_bytes = body_bytes(&assembled(&tags));
        if assembled_bytes == target {
            return assembled(&tags);
        }
        index += 1;
    }
}

/// The sentence a request past the quota for `operation` is refused with: the quota and the
/// operation are the only parts that vary, so both are written out of the figures rather than
/// quoted from the emulator.
fn too_large_message(operation: &str, quota: usize) -> String {
    format!("Request must be smaller than {quota} bytes for the {operation} operation")
}

/// RULE 1: a create whose body is at the quota is served and one past it is refused 413,
/// naming that quota and this operation, with nothing created.
#[tokio::test]
async fn a_create_past_its_published_request_quota_is_refused() {
    let router = emulator();
    // (case, the body's length in bytes, whether it is refused)
    let rows: &[(&str, usize, bool)] = &[
        ("far under the quota", 512, false),
        (
            "one byte under the quota",
            CREATE_MAPPING_QUOTA_BYTES - 1,
            false,
        ),
        ("exactly the quota", CREATE_MAPPING_QUOTA_BYTES, false),
        (
            "one byte over the quota",
            CREATE_MAPPING_QUOTA_BYTES + 1,
            true,
        ),
        (
            "far over the quota",
            CREATE_MAPPING_QUOTA_BYTES + 4_096,
            true,
        ),
    ];

    for (index, (case, bytes, refused)) in rows.iter().enumerate() {
        let function = format!("esm-envelope-{index}");
        create_function(&router, &function).await;
        let body = body_of_size(&function, *bytes);
        assert_eq!(
            body_bytes(&body),
            *bytes,
            "case {case:?}: the assembled body must be {bytes} bytes, got {}",
            body_bytes(&body)
        );

        let answer = create_mapping(&router, &body).await;
        let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
        let held = listed.mappings().len();

        if !*refused {
            assert_eq!(
                answer.status,
                202,
                "case {case:?}: a body within the quota must be served, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                held, 1,
                "case {case:?}: an accepted create must store one mapping, got {held} in {}",
                listed.text()
            );
            continue;
        }

        assert_eq!(
            answer.status,
            413,
            "case {case:?}: a body past the quota must be refused 413, got {} {}",
            answer.status,
            answer.text()
        );
        let code = answer.error_code();
        assert!(
            code.contains(REQUEST_TOO_LARGE),
            "case {case:?}: the refusal must be {REQUEST_TOO_LARGE}, got {code:?}"
        );
        let expected = too_large_message("CreateEventSourceMapping", CREATE_MAPPING_QUOTA_BYTES);
        let message = refusal_message(&answer).unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal {expected:?}, got {message:?}"
        );
        assert_eq!(
            held, 0,
            "case {case:?}: a refused create must store no mapping, got {held} in {}",
            listed.text()
        );
    }
}

/// One row of the key-form table: what a create states as its `KMSKeyArn`, and whether that
/// value names a key.
struct KeyRow {
    case: &'static str,
    /// The value the request states, or `None` for a request stating the member not at all.
    key_arn: Option<String>,
    refused: bool,
}

/// The rows: see the module docs. The forms a key identifier takes are the key service's own
/// (`service_common::kms_key`, the tree's one reading of them): a key ARN naming a
/// single-Region key id, one naming a multi-Region key id, and an alias ARN.
fn key_rows() -> Vec<KeyRow> {
    vec![
        KeyRow {
            case: "a key ARN naming a single-Region key",
            key_arn: Some(
                "arn:aws:kms:us-east-1:000000000000:key/0b1c2d3e-4f56-7890-abcd-ef1234567890"
                    .to_string(),
            ),
            refused: false,
        },
        KeyRow {
            case: "a key ARN naming a multi-Region key",
            key_arn: Some(
                "arn:aws:kms:us-east-1:000000000000:key/mrk-0b1c2d3e4f567890abcdef1234567890"
                    .to_string(),
            ),
            refused: false,
        },
        KeyRow {
            case: "a key ARN of another partition",
            key_arn: Some(
                "arn:aws-us-gov:kms:us-gov-west-1:000000000000:key/\
                 0b1c2d3e-4f56-7890-abcd-ef1234567890"
                    .to_string(),
            ),
            refused: false,
        },
        KeyRow {
            case: "an alias ARN, the other form a key identifier takes",
            key_arn: Some("arn:aws:kms:us-east-1:000000000000:alias/order-criteria".to_string()),
            refused: false,
        },
        KeyRow {
            case: "the empty value the member's own pattern admits, which names no key",
            key_arn: Some(String::new()),
            refused: false,
        },
        KeyRow {
            case: "no key stated at all",
            key_arn: None,
            refused: false,
        },
        KeyRow {
            case: "an ARN of another service entirely",
            key_arn: Some("arn:aws:sqs:us-east-1:000000000000:order-criteria".to_string()),
            refused: true,
        },
        KeyRow {
            case: "an ARN of the key service whose resource names no key",
            key_arn: Some("arn:aws:kms:us-east-1:000000000000:order-criteria".to_string()),
            refused: true,
        },
        KeyRow {
            case: "a key ARN whose key id is no identifier the key service issues",
            key_arn: Some("arn:aws:kms:us-east-1:000000000000:key/order-criteria".to_string()),
            refused: true,
        },
        KeyRow {
            case: "a key ARN padded out to text no key service ever issued",
            key_arn: Some(format!(
                "arn:aws:kms:us-east-1:000000000000:key/{}",
                "a".repeat(2_048)
            )),
            refused: true,
        },
        KeyRow {
            case: "a key ARN carrying a key id and padding after it",
            key_arn: Some(format!(
                "arn:aws:kms:us-east-1:000000000000:key/0b1c2d3e-4f56-7890-abcd-ef1234567890{}",
                "a".repeat(1_024)
            )),
            refused: true,
        },
    ]
}

/// RULE 2: a create whose `KMSKeyArn` names a key is served and reports the key it was created
/// with; one whose value names no key is refused 400 with the one sentence Lambda states for
/// it, and no mapping is created.
#[tokio::test]
async fn a_create_naming_no_kms_key_is_refused() {
    let router = emulator();
    for (index, row) in key_rows().iter().enumerate() {
        let case = row.case;
        let function = format!("esm-key-form-{index}");
        create_function(&router, &function).await;

        let mut extras = json!({ "StartingPosition": "LATEST" });
        if let Some(key_arn) = &row.key_arn {
            extras["KMSKeyArn"] = json!(key_arn);
        }
        let body = create_request(&function, Some(KINESIS_SOURCE), &extras);
        // The size rule is the OTHER rule of this suite: a row here stays inside the envelope
        // quota so that what it shows is the form of the key alone.
        assert!(
            body_bytes(&body) <= CREATE_MAPPING_QUOTA_BYTES,
            "case {case:?}: the row must stay inside the request quota, got {} bytes",
            body_bytes(&body)
        );
        let answer = create_mapping(&router, &body).await;
        let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
        let held = listed.mappings().len();

        if !row.refused {
            assert_eq!(
                answer.status,
                202,
                "case {case:?}: the value names a key, so the create must be served, got {} {}",
                answer.status,
                answer.text()
            );
            let uuid = answer
                .string("UUID")
                .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", answer.text()));
            // Read back through the implemented reader: the key the create accepted is the one
            // the mapping holds, exactly as the request stated it — which for the empty value
            // the member's pattern admits is that empty value.
            let reading = get_mapping(&router, &uuid).await;
            let expected = row.key_arn.as_deref();
            assert_eq!(
                reading.string("KMSKeyArn").as_deref(),
                expected,
                "case {case:?}: the stored mapping must report {expected:?} as its key, got {}",
                reading.text()
            );
            continue;
        }

        assert_eq!(
            answer.status,
            400,
            "case {case:?}: the value names no key, so the create must be refused, got {} {}",
            answer.status,
            answer.text()
        );
        let code = answer.error_code();
        assert!(
            code.contains(INVALID_PARAMETER),
            "case {case:?}: the refusal must be {INVALID_PARAMETER}, got {code:?}"
        );
        let message = refusal_message(&answer).unwrap_or_default();
        assert_eq!(
            message, INVALID_FILTER_CRITERIA_KEY_ARN_MESSAGE,
            "case {case:?}: expected the refusal {INVALID_FILTER_CRITERIA_KEY_ARN_MESSAGE:?}, \
             got {message:?}"
        );
        assert_eq!(
            answer.string("Type").as_deref(),
            Some(USER_FAULT),
            "case {case:?}: the refusal must be marked as the caller's own fault, got {}",
            answer.text()
        );
        assert_eq!(
            held, 0,
            "case {case:?}: a refused create must store no mapping, got {held} in {}",
            listed.text()
        );
    }
}

/// RULE 1 and RULE 2 together, in the order they are answered: a request that is BOTH oversize
/// and naming no key is refused for its size, because the size is read before the body is read
/// as an input at all — and the mapping is still creatable afterwards, since the refused
/// request occupied nothing.
#[tokio::test]
async fn the_size_of_a_request_is_judged_before_what_it_states() {
    let router = emulator();
    let function = "esm-envelope-then-key";
    create_function(&router, function).await;

    // A key ARN long enough to push the body past the quota on its own: the member admits up
    // to 10000 characters, far more than the whole request may carry.
    let oversize = create_request(
        function,
        Some(KINESIS_SOURCE),
        &json!({
            "StartingPosition": "LATEST",
            "KMSKeyArn": format!("arn:aws:kms:us-east-1:000000000000:key/{}", "a".repeat(6_000)),
        }),
    );
    assert!(
        body_bytes(&oversize) > CREATE_MAPPING_QUOTA_BYTES,
        "the padded request must be past the quota, got {} bytes",
        body_bytes(&oversize)
    );
    let answered = create_mapping(&router, &oversize).await;
    assert_eq!(
        answered.status,
        413,
        "a request past the quota must be refused for its size, got {} {}",
        answered.status,
        answered.text()
    );

    // The same key, inside the envelope: now the request IS read as an input, and the value is
    // refused for naming no key.
    let within = create_request(
        function,
        Some(KINESIS_SOURCE),
        &json!({
            "StartingPosition": "LATEST",
            "KMSKeyArn": format!("arn:aws:kms:us-east-1:000000000000:key/{}", "a".repeat(2_000)),
        }),
    );
    let refused = create_mapping(&router, &within).await;
    assert_eq!(
        refused.status,
        400,
        "a request inside the quota naming no key must be refused for the key, got {} {}",
        refused.status,
        refused.text()
    );
    let message = refusal_message(&refused).unwrap_or_default();
    assert_eq!(
        message, INVALID_FILTER_CRITERIA_KEY_ARN_MESSAGE,
        "expected the key refusal {INVALID_FILTER_CRITERIA_KEY_ARN_MESSAGE:?}, got {message:?}"
    );

    // Neither refusal occupied the (source, function) pair: the mapping a client meant is
    // created, and is the only one the function has.
    let created = create_mapping(
        &router,
        &create_request(
            function,
            Some(KINESIS_SOURCE),
            &json!({ "StartingPosition": "LATEST" }),
        ),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "the pair the refused requests never occupied must be creatable, got {} {}",
        created.status,
        created.text()
    );
    let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
    let held = listed.mappings().len();
    assert_eq!(
        held, 1,
        "the function must hold exactly the mapping the accepted create made, got {held} in {}",
        listed.text()
    );
}
