// SPDX-License-Identifier: CC0-1.0

//! `ClientRequestToken` IDEMPOTENCY of the asynchronous starts, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: a `ClientRequestToken` names ONE submit. Sent again with every
//! other input parameter unchanged it answers with the `JobId` the first call minted; sent
//! again with any other input parameter different it is the modelled
//! `IdempotentParameterMismatchException` (HTTP 400) — "A ClientRequestToken input
//! parameter was reused with an operation, but at least one of the other input parameters
//! is different from the previous call to the operation" — carrying the one fixed sentence
//! the service states that refusal with, and creating no job. A token never sent before
//! names a new job.
//!
//! The table spans what the rule generalises over: WHICH parameter differs (every optional
//! member of the submit, the document location, and the feature configuration the analysis
//! takes), and which asynchronous start was called — both share one comparison, so neither
//! can drift from the other.

use image::ImageFormat;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::document_extraction::{error_code, error_message};
use crate::raster_documents::{encode, render, Paper};
use crate::s3_sourced_documents::{call, emulator, given_bucket, given_object, BUCKET};

/// The sentence Amazon Textract states `IdempotentParameterMismatchException` with — taken
/// from the service itself rather than restated here, since it is one sentence for the
/// class and both starts answer with it.
const MISMATCH_MESSAGE: &str =
    service_com_amazonaws_textract_textract::state::IDEMPOTENT_PARAMETER_MISMATCH_MESSAGE;

/// The key the document every row submits is staged under.
const DOCUMENT_KEY: &str = "idempotency/ledger.png";

/// A second document, for the row whose `DocumentLocation` differs.
const OTHER_DOCUMENT_KEY: &str = "idempotency/receipt.png";

/// One asynchronous start, with the members its input requires beyond the document.
struct Start {
    name: &'static str,
    required: Value,
    /// A value of a member only THIS operation takes, which a row may vary.
    own_parameter: Option<(&'static str, Value)>,
}

fn starts() -> Vec<Start> {
    vec![
        Start {
            name: "StartDocumentTextDetection",
            required: json!({}),
            own_parameter: None,
        },
        Start {
            name: "StartDocumentAnalysis",
            required: json!({ "FeatureTypes": ["FORMS"] }),
            // The feature configuration is an input parameter of this start, so it is
            // compared like every other one.
            own_parameter: Some(("FeatureTypes", json!(["TABLES"]))),
        },
    ]
}

/// Stage the two documents both rows read, and hand back the emulator they live in.
async fn harness() -> MultiServiceRouter {
    let router = emulator();
    given_bucket(&router).await;
    for (key, lines) in [
        (DOCUMENT_KEY, &["SIMPARITY LEDGER"][..]),
        (OTHER_DOCUMENT_KEY, &["RECEIPT 3307"][..]),
    ] {
        let page = render(
            lines,
            Paper {
                scale: 4,
                ..Paper::plain()
            },
        );
        given_object(&router, key, &encode(&page, ImageFormat::Png)).await;
    }
    router
}

/// A `DocumentLocation` naming a staged object.
fn location(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

/// The submit every row starts from: the document, plus the members the start requires.
fn base_request(start: &Start, token: &str) -> Value {
    let mut request = json!({
        "DocumentLocation": location(DOCUMENT_KEY),
        "ClientRequestToken": token,
    });
    for (member, value) in start.required.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    request
}

/// One row of the mismatch table: the member the second submit changes, and the value it
/// changes it to.
struct Variation {
    case: &'static str,
    member: &'static str,
    value: Value,
}

/// Every member of a submit a second call can differ in, beside the token itself.
fn variations() -> Vec<Variation> {
    vec![
        Variation {
            case: "a different JobTag",
            member: "JobTag",
            value: json!("quarter-close"),
        },
        Variation {
            case: "a different NotificationChannel",
            member: "NotificationChannel",
            value: json!({
                "SNSTopicArn": "arn:aws:sns:us-east-1:000000000000:textract-done",
                "RoleArn": "arn:aws:iam::000000000000:role/textract-publish",
            }),
        },
        Variation {
            case: "a different OutputConfig",
            member: "OutputConfig",
            value: json!({ "S3Bucket": BUCKET, "S3Prefix": "results/" }),
        },
        Variation {
            case: "a different KMSKeyId",
            member: "KMSKeyId",
            value: json!("arn:aws:kms:us-east-1:000000000000:key/27a1f1fd"),
        },
        Variation {
            case: "a different DocumentLocation",
            member: "DocumentLocation",
            value: location(OTHER_DOCUMENT_KEY),
        },
    ]
}

/// The `JobId` an accepted start answered with.
async fn job_id(router: &MultiServiceRouter, case: &str, start: &str, request: &Value) -> String {
    let (status, body) = call(router, start, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {start} must be accepted, got {status} with {body}"
    );
    body["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {start} answered no JobId: {body}"))
        .to_string()
}

#[tokio::test]
async fn a_reused_token_with_any_other_parameter_different_is_a_parameter_mismatch() {
    let router = harness().await;

    for start in starts() {
        // Every row gets a token of its own, so one row's first submit is never another
        // row's replay.
        for (index, variation) in variations().iter().enumerate() {
            let token = format!("{}-{index}", start.name.to_lowercase());
            let first = base_request(&start, &token);
            let case = format!("{} / {}", start.name, variation.case);
            let original = job_id(&router, &case, start.name, &first).await;

            let mut second = first.clone();
            second[variation.member] = variation.value.clone();
            let (status, body) = call(&router, start.name, &second).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a reused token whose submit differs must be refused, got \
                 {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "IdempotentParameterMismatchException",
                "case {case:?}: expected IdempotentParameterMismatchException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                MISMATCH_MESSAGE,
                "case {case:?}: expected the message {MISMATCH_MESSAGE:?}, got {:?}",
                error_message(&body)
            );
            assert!(
                body.get("JobId").is_none(),
                "case {case:?}: a refused submit answers no JobId, got {body}"
            );
            // The refusal created no job: the token still names the job the first submit
            // minted, which is what the unchanged submit answers with.
            let replayed = job_id(&router, &case, start.name, &first).await;
            assert_eq!(
                replayed, original,
                "case {case:?}: the token must still name the job the first submit minted"
            );
        }

        // A member only this operation takes, varied the same way.
        if let Some((member, value)) = &start.own_parameter {
            let token = format!("{}-own", start.name.to_lowercase());
            let case = format!("{} / a different {member}", start.name);
            let first = base_request(&start, &token);
            let original = job_id(&router, &case, start.name, &first).await;
            let mut second = first.clone();
            second[*member] = value.clone();
            let (status, body) = call(&router, start.name, &second).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a reused token whose submit differs must be refused, got \
                 {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "IdempotentParameterMismatchException",
                "case {case:?}: expected IdempotentParameterMismatchException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                MISMATCH_MESSAGE,
                "case {case:?}: expected the message {MISMATCH_MESSAGE:?}, got {:?}",
                error_message(&body)
            );
            let replayed = job_id(&router, &case, start.name, &first).await;
            assert_eq!(
                replayed, original,
                "case {case:?}: the token must still name the job the first submit minted"
            );
        }
    }
}

/// RULE, the positive side: a submit repeated with EVERY parameter identical answers with
/// the first call's `JobId`, whatever optional members it carries, while a token never sent
/// before names a job of its own.
#[tokio::test]
async fn a_token_repeated_with_the_same_parameters_answers_with_the_same_job() {
    let router = harness().await;

    for start in starts() {
        // The rows differ along how much the submit carries: nothing optional, one
        // optional member, and every optional member at once.
        let carried: Vec<(&str, Value)> = vec![
            ("no optional member", json!({})),
            ("a JobTag", json!({ "JobTag": "nightly" })),
            (
                "every optional member",
                json!({
                    "JobTag": "nightly",
                    "NotificationChannel": {
                        "SNSTopicArn": "arn:aws:sns:us-east-1:000000000000:textract-done",
                        "RoleArn": "arn:aws:iam::000000000000:role/textract-publish",
                    },
                    "OutputConfig": { "S3Bucket": BUCKET, "S3Prefix": "out/" },
                    "KMSKeyId": "arn:aws:kms:us-east-1:000000000000:key/27a1f1fd",
                }),
            ),
        ];

        for (index, (name, extra)) in carried.iter().enumerate() {
            let case = format!("{} / {name}", start.name);
            let token = format!("{}-same-{index}", start.name.to_lowercase());
            let mut request = base_request(&start, &token);
            for (member, value) in extra.as_object().cloned().unwrap_or_default() {
                request[member] = value;
            }
            let first = job_id(&router, &case, start.name, &request).await;
            let again = job_id(&router, &case, start.name, &request).await;
            assert_eq!(
                first, again,
                "case {case:?}: one token names one job, so the replay must answer with it"
            );

            let fresh = base_request(&start, &format!("{token}-fresh"));
            let other = job_id(&router, &case, start.name, &fresh).await;
            assert_ne!(
                other, first,
                "case {case:?}: a token never sent before must name a job of its own"
            );
        }
    }
}
