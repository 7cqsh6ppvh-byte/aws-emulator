// SPDX-License-Identifier: CC0-1.0

//! How Comprehend refuses submitted text that has NO encoding: a JSON body escaping a
//! UTF-16 surrogate outside a pair.
//!
//! THE RULE, asserted over a SET of operations and a SET of bodies rather than over one
//! recorded call: where a request body escapes a UTF-16 code unit (`\uXXXX`) that is half
//! of a surrogate pair and the other half is not there, the escape denotes no character and
//! has no UTF-8 encoding, so the WHOLE call is refused with HTTP 400, the modelled
//! `InvalidRequestException` and Amazon Comprehend's fixed sentence
//! ([`INVALID_ENCODING_MESSAGE`]) — never with the JSON string decoder's own diagnostic
//! under an error class this model does not declare, and never with a per-index
//! `ErrorList` row, because no document of the request was accepted. The refusal names no
//! part of the submitted document, which every text member of this model marks
//! `@sensitive`. A body carrying the COMPLETE pair in the same place is read normally.
//!
//! The rows differ along what the rule generalises over: the operation (every one that
//! takes a document, over all three members they carry it in — `Text`, `TextList` and
//! `TextSegments`), which half of the pair is unpaired, where in the document it sits,
//! what follows it, and — for an operation that takes a list — which entry of the list
//! carries it.

use serde_json::Value;

use crate::comprehend_client::{
    error_code, error_message, Comprehend, JSON_CONTENT_TYPE, JSON_URI,
};

/// The error code the service refuses such a body with: the modelled client-input error
/// every operation that takes a document declares.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";

/// The whole sentence that refusal carries — fixed text, with no variable part.
const INVALID_ENCODING_MESSAGE: &str = "Please provide a valid utf-8 encoded text.";

/// The error code the JSON string decoder's own failure would arrive under. It is not a
/// shape of this model, so no refusal of this service may name it for such a body.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// A distinctive word of the submitted document, so an assertion can tell whether any of
/// the document came back in the refusal.
const DOCUMENT_WORD: &str = "Quarterly";

/// Every operation that takes a document, with the member it carries it in. The set is the
/// service's own (`src/service/text_encoding.rs`), read off the model: the real-time
/// inference family.
const TEXT_OPERATIONS: &[&str] = &[
    "BatchDetectDominantLanguage",
    "BatchDetectEntities",
    "BatchDetectKeyPhrases",
    "BatchDetectSentiment",
    "BatchDetectSyntax",
    "BatchDetectTargetedSentiment",
    "ClassifyDocument",
    "ContainsPiiEntities",
    "DetectDominantLanguage",
    "DetectEntities",
    "DetectKeyPhrases",
    "DetectPiiEntities",
    "DetectSentiment",
    "DetectSyntax",
    "DetectTargetedSentiment",
    "DetectToxicContent",
];

/// The raw request body for `operation` carrying `document` — written as TEXT rather than
/// built from a `Value`, because the escape under test is a JSON escape and a serializer
/// would re-encode it.
///
/// `document` is spliced into the member this operation takes its text in; every other
/// member is one the operation accepts, so a refusal can only be about the document.
fn raw_body(operation: &str, document: &str) -> String {
    match operation {
        // `TextList` alone: this operation's job is to detect the language.
        "BatchDetectDominantLanguage" => format!(r#"{{"TextList":["{document}"]}}"#),
        "BatchDetectEntities"
        | "BatchDetectKeyPhrases"
        | "BatchDetectSentiment"
        | "BatchDetectSyntax"
        | "BatchDetectTargetedSentiment" => {
            format!(r#"{{"TextList":["{document}"],"LanguageCode":"en"}}"#)
        }
        "DetectToxicContent" => {
            format!(r#"{{"TextSegments":[{{"Text":"{document}"}}],"LanguageCode":"en"}}"#)
        }
        // `EndpointArn` is `@required` here and carries a `@pattern`.
        "ClassifyDocument" => format!(
            r#"{{"Text":"{document}","EndpointArn":"arn:aws:comprehend:eu-west-1:000000000000:document-classifier-endpoint/probe"}}"#
        ),
        // `Text` alone: this operation's job is to detect the language.
        "DetectDominantLanguage" => format!(r#"{{"Text":"{document}"}}"#),
        _ => format!(r#"{{"Text":"{document}","LanguageCode":"en"}}"#),
    }
}

/// Send `body` to `operation` over the JSON route as RAW bytes, returning the status and
/// the parsed answer.
async fn posted(comprehend: &Comprehend, operation: &str, body: &str) -> (u16, Value) {
    let response = comprehend
        .framed(
            JSON_URI,
            ::bytes::Bytes::from(body.to_string()),
            &[
                ("content-type", JSON_CONTENT_TYPE),
                ("x-amz-target", &crate::comprehend_client::json_target(operation)),
            ],
        )
        .await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{operation}: response body is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, parsed)
}

/// The documents whose escapes leave a surrogate half unpaired, as `(case, document)`.
///
/// Each is written with the escape the recorded request carries — the JSON notation for a
/// UTF-16 code unit — and differs along which half is unpaired, where it sits, and what
/// follows it.
const UNENCODABLE_DOCUMENTS: &[(&str, &str)] = &[
    (
        "an unpaired high half inside the document",
        r"Quarterly report \ud800 attached.",
    ),
    (
        "an unpaired low half inside the document",
        r"Quarterly report \udc00 attached.",
    ),
    (
        "an unpaired high half at the end of the document",
        r"Quarterly report \ud83d",
    ),
    (
        "an unpaired high half followed by another high half",
        r"Quarterly \ud83d\ud83d report",
    ),
    (
        "an unpaired high half followed by a non-surrogate escape",
        r"Quarterly \ud83d\u00e9 report",
    ),
    (
        "a low half standing before a high one",
        r"Quarterly \udccb\ud83d report",
    ),
];

#[tokio::test]
async fn a_document_escaping_an_unpaired_surrogate_refuses_the_whole_call() {
    let comprehend = Comprehend::new();

    for operation in TEXT_OPERATIONS {
        for (case, document) in UNENCODABLE_DOCUMENTS {
            let label = format!("{operation}: {case}");
            let (status, response) =
                posted(&comprehend, operation, &raw_body(operation, document)).await;

            assert_eq!(
                status, 400,
                "case {label:?}: expected 400, got {status}: {response}"
            );
            let code = error_code(&response);
            assert_eq!(
                code, INVALID_REQUEST_EXCEPTION,
                "case {label:?}: expected the modelled {INVALID_REQUEST_EXCEPTION}, got \
                 {response}"
            );
            assert_ne!(
                code, VALIDATION_EXCEPTION,
                "case {label:?}: the decoder's own error class is not a shape of this \
                 model, got {response}"
            );
            let message = error_message(&response);
            assert_eq!(
                message, INVALID_ENCODING_MESSAGE,
                "case {label:?}: unexpected refusal sentence, got {message:?}"
            );
            // Nothing of the submitted document, and nothing of the decoder's own
            // vocabulary, travels in the refusal.
            for leaked in [DOCUMENT_WORD, "surrogate", "escape", "UTF-16", "word"] {
                assert!(
                    !message.contains(leaked),
                    "case {label:?}: the refusal carried {leaked:?}: {message:?}"
                );
            }
            // The sentence travels in the member this error's own shape declares, and
            // the answer carries no result list at all.
            assert_eq!(
                response.get("Message").and_then(Value::as_str),
                Some(INVALID_ENCODING_MESSAGE),
                "case {label:?}: expected the sentence in the modelled Message member, \
                 got {response}"
            );
            for absent in ["ResultList", "ErrorList", "KeyPhrases", "Entities"] {
                assert!(
                    response.get(absent).is_none(),
                    "case {label:?}: a refused call carries no {absent}, got {response}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_document_whose_halves_are_paired_is_read_normally() {
    let comprehend = Comprehend::new();

    // The other side of the rule: the SAME escapes, paired, denote one character, so the
    // request is served — and so is a document carrying no escape at all, and one whose
    // escapes are not surrogates.
    let documents: &[(&str, &str)] = &[
        ("no escape at all", "Quarterly report attached."),
        (
            "a complete pair",
            r"Quarterly report \ud83d\udccb attached.",
        ),
        ("two complete pairs in a row", r"Quarterly \ud83c\udfe5\ud83d\udcc5 report"),
        (
            "non-surrogate escapes beside a pair",
            r"Quarterly\treport \ud83d\udccb \u00e9",
        ),
    ];

    for operation in TEXT_OPERATIONS {
        for (case, document) in documents {
            let label = format!("{operation}: {case}");
            let (status, response) =
                posted(&comprehend, operation, &raw_body(operation, document)).await;
            let message = error_message(&response);
            assert_ne!(
                message, INVALID_ENCODING_MESSAGE,
                "case {label:?}: this document has an encoding, so it is not refused for \
                 one: {status} {response}"
            );
            // Whatever the operation answered — an analysis, or the scaffold channel for
            // one nobody has written yet — the decoder's own diagnostic never reaches the
            // wire.
            assert!(
                !message.contains("surrogate"),
                "case {label:?}: the decoder's diagnostic reached the wire: {response}"
            );
        }
    }
}

#[tokio::test]
async fn the_entry_carrying_the_unpaired_half_does_not_matter() {
    let comprehend = Comprehend::new();

    // A batch is refused WHOLE, so which entry carries the unencodable text changes
    // nothing: rows span the position of that entry and the size of the batch.
    let good = "Quarterly report attached.";
    let bad = r"Quarterly report \ud800 attached.";
    let rows: &[(&str, Vec<&str>)] = &[
        ("the only entry", vec![bad]),
        ("the first of two", vec![bad, good]),
        ("the last of two", vec![good, bad]),
        ("the middle of three", vec![good, bad, good]),
        ("two such entries apart", vec![bad, good, bad]),
    ];

    for operation in ["BatchDetectKeyPhrases", "BatchDetectEntities"] {
        for (case, entries) in rows {
            let label = format!("{operation}: {case}");
            let list = entries
                .iter()
                .map(|entry| format!("\"{entry}\""))
                .collect::<Vec<_>>()
                .join(",");
            let body = format!(r#"{{"TextList":[{list}],"LanguageCode":"en"}}"#);
            let (status, response) = posted(&comprehend, operation, &body).await;
            assert_eq!(
                status, 400,
                "case {label:?}: expected 400, got {status}: {response}"
            );
            assert_eq!(
                error_code(&response),
                INVALID_REQUEST_EXCEPTION,
                "case {label:?}: expected {INVALID_REQUEST_EXCEPTION}, got {response}"
            );
            assert_eq!(
                error_message(&response),
                INVALID_ENCODING_MESSAGE,
                "case {label:?}: unexpected refusal sentence, got {response}"
            );
        }
    }
}
