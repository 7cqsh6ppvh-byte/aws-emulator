// SPDX-License-Identifier: CC0-1.0

//! The IAM decision this service takes for a request NO INPUT is ever built from.
//!
//! RULE: AWS decides authorization at the IAM layer, ahead of the service reading or judging
//! the request, so EVERY request that names an action this service serves is decided — a
//! request whose body is not the JSON object an input is read from included. Such a body
//! declares no member, so the request addresses no resource of its own and is decided against
//! the resource IAM writes for one, the any-resource wildcard: a caller whose identity-based
//! policies do not allow `sagemaker:<OperationName>` on that wildcard reads
//! `403 AccessDeniedException` with IAM's own sentence, exactly as the same caller does for the
//! body `{}`. A caller the decision permits reads what the framework answers a body it cannot
//! read — never the authorization refusal, and never one of this service's own envelope
//! sentences.
//!
//! The rows span the class the rule generalises over rather than one body: the JSON classes a
//! body can be instead of an object (an array, a number, a string, a flag, `null`), text that
//! is no JSON document at all (a bare word, an object cut short, a key with no value, a
//! trailing comma), and bytes that are not text at all — crossed with both operations, which
//! is what makes the rule a fact about the BODY rather than about one route. No row carries a
//! resource reference the service could read, which is why every one of them is decided on the
//! wildcard.
//!
//! The wire harness, the caller-making harness and the denial wording are this crate's own
//! (`envelope_refusal_authorization`), so this suite states only what is new to it.

use crate::envelope_refusal_authorization::{
    assumed_role, call_bytes_as, component_arn, denial, emulator_with_identity_services, statement,
    Answer, ACCESS_DENIED, ACCESS_DENIED_STATUS, ACTION_PREFIX,
};

/// The two routes a request reaches this service by, with the method the model binds each to.
/// The last path segment is also the operation name, and so the last segment of the IAM action
/// asked about.
const ROUTES: &[(&str, &str)] = &[("POST", "/BatchGetMetrics"), ("PUT", "/BatchPutMetrics")];

/// The operation a path addresses, which is the action IAM is asked about.
fn operation_of(path: &str) -> &str {
    path.trim_start_matches('/')
}

/// Every sentence this service's own envelope refusals state, so a caller can be shown to read
/// none of them for a body no member of was ever read.
const ENVELOPE_SENTENCES: &[&str] = &[
    "Invalid resource.",
    "Unhandled internal failure",
    "is not an expected Json type",
];

/// The bodies under test: a case name and the bytes the request carries.
///
/// Each is a body no input is built from — either a JSON value that is not an object, or text
/// (or bytes) no JSON object reads from — and none of them declares a member, let alone a
/// resource reference.
fn bodies() -> Vec<(&'static str, bytes::Bytes)> {
    let text = |case: &'static str, body: &'static str| {
        (case, bytes::Bytes::from_static(body.as_bytes()))
    };
    vec![
        text("an empty array", "[]"),
        text("an array of objects", r#"[{"MetricQueries":[]}]"#),
        text("a number", "7"),
        text("a string", r#""text""#),
        text("a flag", "true"),
        text("the null literal", "null"),
        text("an array with whitespace around it", "  [ ]  "),
        text("a bare word that is no JSON document", "text"),
        text("an object cut short", r#"{"MetricQueries":"#),
        text("a key with no value", r#"{"MetricQueries"}"#),
        text("an object with a trailing comma", r#"{"MetricQueries":[],}"#),
        // Bytes that are not UTF-8 text, so no reader of this service and no codec reads a
        // JSON document from them either.
        (
            "bytes that are not text",
            bytes::Bytes::from_static(&[0xff, 0xfe, 0x00, 0x7b]),
        ),
    ]
}

/// Assert `answer` is the refusal IAM owes `principal`: the status, the error code on both the
/// body and the header, and IAM's own sentence — which names NO resource, because a request
/// that declares no member addresses none. And nothing of what this service would judge about
/// the request is told to a caller it refused.
fn assert_denied(case: &str, answer: &Answer, principal: &str, operation: &str, deny: bool) {
    assert_eq!(
        answer.status, ACCESS_DENIED_STATUS,
        "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} ({:?})",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected __type {ACCESS_DENIED}, got {:?}",
        answer.error_type
    );
    assert_eq!(
        answer.header_error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected x-amzn-errortype {ACCESS_DENIED}, got {:?}",
        answer.header_error_type
    );
    assert_eq!(
        answer.message(),
        denial(principal, operation, None, deny),
        "case {case:?}: expected IAM's sentence for a request addressing no resource, got {:?}",
        answer.message()
    );
    for sentence in ENVELOPE_SENTENCES {
        assert!(
            !answer.message().contains(sentence),
            "case {case:?}: a refused caller is told nothing about its request, got {:?}",
            answer.body
        );
    }
}

/// Assert `answer` is what a PERMITTED caller reads for a body no input is built from: the
/// framework's own refusal of a body it cannot read — an HTTP 400 that is not the
/// authorization refusal and states none of this service's own envelope sentences.
fn assert_permitted(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400 for a body no input is read from, got {} ({:?})",
        answer.status, answer.body
    );
    assert_ne!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: a permitted caller reads no authorization refusal, got {:?}",
        answer.body
    );
    for sentence in ENVELOPE_SENTENCES {
        assert!(
            !answer.message().contains(sentence),
            "case {case:?}: this service refuses nothing about a body it read no member of, \
             got {:?}",
            answer.body
        );
    }
}

/// RULE (see the module header): a request whose body is not the JSON object an input is read
/// from is decided at the IAM layer all the same, against the any-resource wildcard — refused
/// for a caller no identity-based policy allows the action to, refused for one whose grant is
/// scoped to a particular component, and refused for one an explicit deny covers.
#[tokio::test]
async fn a_body_no_input_is_built_from_is_still_decided_at_the_iam_layer() {
    let router = emulator_with_identity_services();
    let scoped = component_arn("tc-no-input-body");

    // (case, the role's inline policies, whether an explicit deny refuses it)
    let refused: Vec<(&str, Vec<String>, bool)> = vec![
        ("a role carrying no policy at all", Vec::new(), false),
        (
            "a role granted another service's actions",
            vec![statement("Allow", &["s3:*"], "*")],
            false,
        ),
        (
            "a role granted this service's actions on one component only",
            vec![statement(
                "Allow",
                &[
                    &format!("{ACTION_PREFIX}:BatchGetMetrics"),
                    &format!("{ACTION_PREFIX}:BatchPutMetrics"),
                ],
                &scoped,
            )],
            false,
        ),
        (
            "a role granted every SageMaker action with this service's denied",
            vec![
                statement("Allow", &["sagemaker:*"], "*"),
                statement(
                    "Deny",
                    &[
                        &format!("{ACTION_PREFIX}:BatchGetMetrics"),
                        &format!("{ACTION_PREFIX}:BatchPutMetrics"),
                    ],
                    "*",
                ),
            ],
            true,
        ),
    ];

    for (index, (grant, policies, deny)) in refused.into_iter().enumerate() {
        let caller = assumed_role(&router, &format!("smm-no-input-body-{index}"), &policies).await;
        for (method, path) in ROUTES {
            for (body_case, body) in bodies() {
                let answer = call_bytes_as(&router, &caller.access_key_id, method, path, body).await;
                assert_denied(
                    &format!("{method} {path} / {body_case} / {grant}"),
                    &answer,
                    &caller.arn,
                    operation_of(path),
                    deny,
                );
            }
        }
    }
}

/// RULE: the decision in front of such a request changes no answer a permitted caller reads:
/// the body is still the framework's to refuse, and this service words nothing of its own
/// about a body it read no member of.
#[tokio::test]
async fn a_permitted_caller_still_reads_the_frameworks_refusal_of_the_body() {
    let router = emulator_with_identity_services();
    let permitted = assumed_role(
        &router,
        "smm-no-input-body-permitted",
        &[statement("Allow", &["sagemaker:*"], "*")],
    )
    .await;

    for (method, path) in ROUTES {
        for (body_case, body) in bodies() {
            let answer = call_bytes_as(&router, &permitted.access_key_id, method, path, body).await;
            assert_permitted(&format!("{method} {path} / {body_case}"), &answer);
        }
    }
}
