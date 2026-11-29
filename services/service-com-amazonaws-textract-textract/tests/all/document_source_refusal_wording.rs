// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the two refusals Amazon Textract states for a request that names no
//! readable document, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: `InvalidParameterException` (HTTP 400) names the INPUT MEMBER the
//! refusal is about, so the two document-naming members are each refused with their own
//! fixed sentence rather than with the sentence an ordinary length/pattern/enum violation
//! is stated with:
//!
//! * a synchronous `Document` that names no single usable source — neither `Bytes` nor
//!   `S3Object`, both of them at once, or an `S3Object` carrying no usable bucket/name
//!   values — is refused with [`DOCUMENT_SOURCE_MESSAGE`], whichever synchronous read
//!   path it was sent to;
//! * an asynchronous `DocumentLocation` that carries no usable bucket/name values — no
//!   `S3Object` at all, or one whose `Bucket` or `Name` is absent, empty or outside its
//!   published bounds — is refused with [`DOCUMENT_LOCATION_MESSAGE`], whichever submit
//!   it was sent to.
//!
//! Each table spans what the rule generalises over: which operation refused, which half
//! of the source rule was broken, and which of the two values the location is missing.
//! Every row also asserts the refusal quotes NOTHING of the request back, and each table
//! carries the positive control for its rule — the same operations, one step inside the
//! same boundary, are served — so neither refusal is unconditional.

use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::state;

use crate::document_extraction::{call, error_code, error_message, harness, text_document};

/// The sentence Amazon Textract states `InvalidParameterException` with for a `Document`
/// that names no single usable source, to its trailing period.
///
/// `InvalidParameterException`'s own documentation gives this refusal as its example: the
/// exception "occurs when neither of the `S3Object` or `Bytes` values are supplied in the
/// `Document` request parameter".
const DOCUMENT_SOURCE_MESSAGE: &str = "Requested document should either contain bytes or s3 object.";

/// The sentence Amazon Textract states `InvalidParameterException` with for a
/// `DocumentLocation` that carries no usable bucket/name values.
const DOCUMENT_LOCATION_MESSAGE: &str =
    "Document Location parameter must contain valid bucket/name values";

/// The sentence an ordinary constraint violation is stated with, which neither refusal
/// above may collapse to.
const INVALID_PARAMETERS_MESSAGE: &str = "Request has invalid parameters";

/// A document whose text is known from its own characters, for the positive controls.
const INVOICE: &str = "Invoice Number: INV-2048\nTotal Due: 17.25";

/// Assert one refusal: the status, the modelled code and the exact sentence.
fn assert_refusal(case: &str, status: u16, body: &Value, message: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {body}"
    );
    let code = error_code(body);
    assert_eq!(
        code, "InvalidParameterException",
        "case {case:?}: expected InvalidParameterException, got {code:?} with {body}"
    );
    let actual = error_message(body);
    assert_eq!(
        actual, message,
        "case {case:?}: expected the message {message:?}, got {actual:?}"
    );
}

/// Inline `Bytes` carrying something, for the rows that need a second source present.
fn some_bytes() -> String {
    aws_smithy_types::base64::encode(INVOICE.as_bytes())
}

#[tokio::test]
async fn a_document_naming_no_usable_source_is_refused_in_textracts_own_wording() {
    let router = harness();

    // `Document` has exactly two members, `Bytes` and `S3Object` (smithy_query
    // shape="Document"), and `S3Object` identifies an object by `Bucket` (@length 3..255,
    // @pattern `^[0-9A-Za-z\.\-_]*$`) and `Name` (@length 1..1024, @pattern `\S`). The
    // rows span both halves of the rule — no source at all and both sources at once — and
    // the ways an `S3Object` can fail to name an object: each value absent, each empty,
    // and a version supplied without either.
    let bucket_of_max_length = "b".repeat(255);
    let documents: Vec<(String, Value)> = vec![
        ("a Document with no member at all".to_string(), json!({})),
        (
            "a Document naming both Bytes and S3Object".to_string(),
            json!({
                "Bytes": some_bytes(),
                "S3Object": { "Bucket": "documents", "Name": "invoice.png" },
            }),
        ),
        (
            "an S3Object with neither Bucket nor Name".to_string(),
            json!({ "S3Object": {} }),
        ),
        (
            "an S3Object naming a bucket but no object".to_string(),
            json!({ "S3Object": { "Bucket": "ledger-bucket" } }),
        ),
        (
            "an S3Object naming an object but no bucket".to_string(),
            json!({ "S3Object": { "Name": "statements/june.png" } }),
        ),
        (
            "an S3Object naming only a version".to_string(),
            json!({ "S3Object": { "Version": "v4" } }),
        ),
        (
            "an S3Object whose Name is empty".to_string(),
            json!({ "S3Object": { "Bucket": "ledger-bucket", "Name": "" } }),
        ),
        (
            "an S3Object whose Bucket is empty".to_string(),
            json!({ "S3Object": { "Bucket": "", "Name": "invoice.png" } }),
        ),
        (
            "an S3Object whose Bucket and Name are both empty".to_string(),
            json!({ "S3Object": { "Bucket": "", "Name": "" } }),
        ),
        (
            // `Bytes` present but empty carries no document either: `ImageBlob`'s
            // published length admits one byte at least.
            "a Document whose Bytes are empty".to_string(),
            json!({ "Bytes": "" }),
        ),
        (
            // A bucket at the published maximum length, so the row is about the ABSENT
            // name and not about the bucket.
            "an S3Object with a bucket at the maximum length and no name".to_string(),
            json!({ "S3Object": { "Bucket": bucket_of_max_length.clone() } }),
        ),
    ];

    for (name, document) in &documents {
        // Every synchronous read path of this service, so the sentence is the service's
        // and not one handler's.
        for (operation, request) in [
            (
                "DetectDocumentText",
                json!({ "Document": document.clone() }),
            ),
            (
                "AnalyzeDocument",
                json!({ "Document": document.clone(), "FeatureTypes": ["FORMS"] }),
            ),
            ("AnalyzeExpense", json!({ "Document": document.clone() })),
        ] {
            let (status, body) = call(&router, operation, &request).await;
            let case = format!("{name} on {operation}");
            assert_refusal(&case, status, &body, DOCUMENT_SOURCE_MESSAGE);
            let rendered = body.to_string();
            for quoted in ["ledger-bucket", "statements/june.png", "invoice.png"] {
                assert!(
                    !rendered.contains(quoted),
                    "case {case:?}: the refusal must quote nothing of the request back, \
                     got {body}"
                );
            }
        }
    }

    // The `Document` member absent altogether names no source either, and is refused
    // with the same sentence by the same operations.
    for (operation, request) in [
        ("DetectDocumentText", json!({})),
        ("AnalyzeDocument", json!({ "FeatureTypes": ["FORMS"] })),
        ("AnalyzeExpense", json!({})),
    ] {
        let (status, body) = call(&router, operation, &request).await;
        let case = format!("no Document member at all on {operation}");
        assert_refusal(&case, status, &body, DOCUMENT_SOURCE_MESSAGE);
    }

    // The positive control for the same rule: exactly ONE source, a readable document in
    // `Bytes`, is served by the very same operations.
    for operation in ["DetectDocumentText", "AnalyzeDocument", "AnalyzeExpense"] {
        let mut request = json!({ "Document": text_document(INVOICE) });
        if operation == "AnalyzeDocument" {
            request["FeatureTypes"] = json!(["FORMS"]);
        }
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {operation:?}: a Document naming one readable source must be served, \
             got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn a_document_location_without_usable_bucket_and_name_is_refused_in_textracts_own_wording() {
    let router = harness();

    // `DocumentLocation`'s only member is `S3Object` (smithy_query
    // shape="DocumentLocation"), whose `Bucket` and `Name` are the two values a location
    // must contain. The rows span the ways it can carry neither: the object absent, both
    // values absent, each value absent on its own, each empty, and a bucket outside its
    // published 3..255 length.
    let locations: Vec<(String, Value)> = vec![
        ("a DocumentLocation with no S3Object".to_string(), json!({})),
        (
            "an S3Object with neither Bucket nor Name".to_string(),
            json!({ "S3Object": {} }),
        ),
        (
            "an S3Object naming a bucket but no object".to_string(),
            json!({ "S3Object": { "Bucket": "ledger-bucket" } }),
        ),
        (
            "an S3Object naming an object but no bucket".to_string(),
            json!({ "S3Object": { "Name": "statements/june.pdf" } }),
        ),
        (
            "an S3Object naming only a version".to_string(),
            json!({ "S3Object": { "Version": "v7" } }),
        ),
        (
            "an S3Object whose Bucket and Name are both empty".to_string(),
            json!({ "S3Object": { "Bucket": "", "Name": "" } }),
        ),
        (
            "an S3Object whose Name is empty".to_string(),
            json!({ "S3Object": { "Bucket": "ledger-bucket", "Name": "" } }),
        ),
        (
            "an S3Object whose Bucket is empty".to_string(),
            json!({ "S3Object": { "Bucket": "", "Name": "invoice.pdf" } }),
        ),
        (
            // One character under `Bucket`'s published minimum length of 3.
            "an S3Object whose Bucket is under the published minimum length".to_string(),
            json!({ "S3Object": { "Bucket": "ab", "Name": "invoice.pdf" } }),
        ),
    ];

    for (name, location) in &locations {
        // Both asynchronous submits, which share the one location check.
        for (operation, request) in [
            (
                "StartDocumentTextDetection",
                json!({ "DocumentLocation": location.clone() }),
            ),
            (
                "StartDocumentAnalysis",
                json!({ "DocumentLocation": location.clone(), "FeatureTypes": ["FORMS"] }),
            ),
        ] {
            let (status, body) = call(&router, operation, &request).await;
            let case = format!("{name} on {operation}");
            assert_refusal(&case, status, &body, DOCUMENT_LOCATION_MESSAGE);
            let rendered = body.to_string();
            for quoted in ["ledger-bucket", "statements/june.pdf", "invoice.pdf"] {
                assert!(
                    !rendered.contains(quoted),
                    "case {case:?}: the refusal must quote nothing of the request back, \
                     got {body}"
                );
            }
            assert!(
                !body.to_string().contains("JobId"),
                "case {case:?}: a refused submit must start no job, got {body}"
            );
        }
    }

    // The `DocumentLocation` member absent altogether carries no bucket/name values
    // either, and is refused with the same sentence.
    for (operation, request) in [
        ("StartDocumentTextDetection", json!({})),
        ("StartDocumentAnalysis", json!({ "FeatureTypes": ["FORMS"] })),
    ] {
        let (status, body) = call(&router, operation, &request).await;
        let case = format!("no DocumentLocation member at all on {operation}");
        assert_refusal(&case, status, &body, DOCUMENT_LOCATION_MESSAGE);
    }

    // The positive control for the same rule: a location carrying BOTH values, each just
    // inside its published bounds, is accepted by the very same submits and a job is
    // minted. Nothing is read out of the object here, which this rule does not reach.
    for (name, bucket, object) in [
        ("both values at their published minimum", "abc", "i"),
        (
            "both values well inside their bounds",
            "documents",
            "statements/june.pdf",
        ),
    ] {
        for (operation, mut request) in [
            ("StartDocumentTextDetection", json!({})),
            ("StartDocumentAnalysis", json!({ "FeatureTypes": ["FORMS"] })),
        ] {
            request["DocumentLocation"] =
                json!({ "S3Object": { "Bucket": bucket, "Name": object } });
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                status, 200,
                "case {name:?} on {operation}: a usable location must be accepted, got \
                 {status} with {body}"
            );
            assert!(
                body.get("JobId").and_then(Value::as_str).is_some(),
                "case {name:?} on {operation}: the submit must mint a JobId, got {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_violation_of_any_other_member_keeps_the_generic_constraint_sentence() {
    let router = harness();

    // The two sentences above belong to the members that name the document; everything
    // else this service's input carries keeps the sentence the class is stated with. The
    // rows span another member of the same request (a `FeatureTypes` value outside the
    // modelled enum beside a perfectly good document), a member of another operation, and
    // a request that breaks a document member AND another member at once — which names no
    // single member and so cannot be worded for one.
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "a FeatureTypes value outside the modelled enum",
            "AnalyzeDocument",
            json!({ "Document": text_document(INVOICE), "FeatureTypes": ["HANDWRITING"] }),
        ),
        (
            "a JobId past its published maximum length",
            "GetDocumentTextDetection",
            json!({ "JobId": "j".repeat(65) }),
        ),
        (
            "an AdapterName outside its published pattern",
            "CreateAdapter",
            json!({ "AdapterName": "not a name!!", "FeatureTypes": ["QUERIES"] }),
        ),
        (
            "a blank bucket beside a FeatureTypes value outside the enum",
            "StartDocumentAnalysis",
            json!({
                "DocumentLocation": { "S3Object": { "Bucket": "", "Name": "" } },
                "FeatureTypes": ["HANDWRITING"],
            }),
        ),
    ];

    for (name, operation, request) in cases {
        let (status, body) = call(&router, operation, &request).await;
        let case = format!("{name} on {operation}");
        assert_refusal(&case, status, &body, INVALID_PARAMETERS_MESSAGE);
    }
}

#[test]
fn the_two_document_refusals_are_fixed_text_and_distinct_from_the_generic_sentence() {
    // The sentences the handlers answer with are the sentences this suite asserts over
    // the wire: one place states each refusal, so no read path and no submit can word it
    // differently.
    for (name, stated, expected) in [
        (
            "a Document naming no usable source",
            state::DOCUMENT_SOURCE_MESSAGE,
            DOCUMENT_SOURCE_MESSAGE,
        ),
        (
            "a DocumentLocation carrying no usable bucket/name",
            state::DOCUMENT_LOCATION_MESSAGE,
            DOCUMENT_LOCATION_MESSAGE,
        ),
        (
            "an ordinary constraint violation",
            state::INVALID_PARAMETERS_MESSAGE,
            INVALID_PARAMETERS_MESSAGE,
        ),
    ] {
        assert_eq!(
            stated, expected,
            "case {name:?}: expected the sentence {expected:?}, got {stated:?}"
        );
    }

    // Each refusal says WHICH rule was broken, so neither may be the generic sentence.
    for (name, stated) in [
        ("a Document naming no usable source", state::DOCUMENT_SOURCE_MESSAGE),
        (
            "a DocumentLocation carrying no usable bucket/name",
            state::DOCUMENT_LOCATION_MESSAGE,
        ),
    ] {
        assert_ne!(
            stated, state::INVALID_PARAMETERS_MESSAGE,
            "case {name:?}: the refusal must not collapse to the generic sentence, got \
             {stated:?}"
        );
    }
}
