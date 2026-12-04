// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH refusal an `OptimizePrompt` request earns for a `targetModelId`
//! this emulator can optimize no prompt for (`POST /optimize-prompt`).
//!
//! THE RULE UNDER TEST: both refusals are the modelled `ValidationException` (HTTP 400) and both
//! open with the sentence the model documents for it — "Input validation failed. Check your
//! request parameters and retry the request." (`smithy_query(query="shape",
//! shape="ValidationException")`) — and which clause follows it is decided by the REFERENCE
//! rather than by the catalogue: a value that reads as the identifier of a model, which AWS spells
//! as the vendor and the model's own name separated by a `.` (the form the modelled `targetModelId`
//! pattern carries for a value that is no ARN, `smithy_query(query="operation",
//! operation="OptimizePrompt")`), names a model that could not be found and is refused with
//! `Model not found: ` and the identifier the request named, while a value that reads as no model
//! identifier at all is refused as the invalid model id it is, in the fixed words
//! `Invalid model ID: The provided model identifier is invalid.`, which echo none of it back.
//!
//! The rows differ along what the rule generalises over: the FORM of the reference (a vendor's
//! model id, the same with a version suffix, a cross-region inference-profile id, a bare word with
//! no vendor in it, an ARN), why no model can be optimized for it (the catalogue holds no entry
//! for it, it holds the model past its end of life, it names a routing profile rather than a base
//! model, it names a resource this emulator holds none of), and the vendor line named. The
//! controls are the other side: a model this emulator does publish is SERVED, so none of these
//! rows is a refusal of everything.

use serde_json::{json, Value};

use crate::agent_memory::{Emulator, Reply, ACCOUNT_KEY, REGION};

/// The sentence the model documents for this operation's `ValidationException`, which every
/// refusal below opens with.
const VALIDATION_FAILED: &str =
    "Input validation failed. Check your request parameters and retry the request.";

/// The clause a reference that reads as no model identifier earns. ENTIRELY fixed text: the
/// identifier the request carried has no slot in it.
const INVALID_MODEL_ID: &str = "Invalid model ID: The provided model identifier is invalid.";

/// The clause a reference that reads as a model's, and names no model this emulator can optimize a
/// prompt for, earns: the model that was not found, named as the request named it.
fn not_found(target_model_id: &str) -> String {
    format!("{VALIDATION_FAILED} Model not found: {target_model_id}")
}

/// The whole sentence an unreadable reference earns.
fn invalid() -> String {
    format!("{VALIDATION_FAILED} {INVALID_MODEL_ID}")
}

/// One `OptimizePrompt` call for `target_model_id`.
async fn optimize(emulator: &Emulator, target_model_id: &str) -> Reply {
    emulator
        .bedrock(
            ACCOUNT_KEY,
            "POST",
            "/optimize-prompt",
            Some(json!({
                "input": { "textPrompt": { "text": "make this prompt better" } },
                "targetModelId": target_model_id,
            })),
        )
        .await
}

#[tokio::test]
async fn a_model_reference_is_refused_as_what_the_reference_itself_is() {
    /// One reference, and the sentence it must be refused with.
    struct Row {
        case: &'static str,
        target_model_id: String,
        message: String,
    }

    let rows = vec![
        Row {
            case: "a vendor's model id the catalogue holds no entry for",
            target_model_id: "acme.not-a-model-v1".to_string(),
            message: not_found("acme.not-a-model-v1"),
        },
        Row {
            case: "the same id with a version suffix",
            target_model_id: "acme.not-a-model-v1:0".to_string(),
            message: not_found("acme.not-a-model-v1:0"),
        },
        Row {
            case: "a model of another vendor line, equally unpublished",
            target_model_id: "meta.llama9-huge-v1:0".to_string(),
            message: not_found("meta.llama9-huge-v1:0"),
        },
        Row {
            case: "a model the catalogue holds past its end of life",
            // Source: the Bedrock Runtime catalogue's end-of-life rows ("Model lifecycle").
            target_model_id: "ai21.j2-mid-v1".to_string(),
            message: not_found("ai21.j2-mid-v1"),
        },
        Row {
            case: "a cross-region inference-profile id, which names no base model",
            target_model_id: "eu.amazon.nova-lite-v1:0".to_string(),
            message: not_found("eu.amazon.nova-lite-v1:0"),
        },
        Row {
            case: "a bare word with no vendor in it, which reads as no model identifier",
            target_model_id: "totally-unknown".to_string(),
            message: invalid(),
        },
        Row {
            case: "another such word, of another shape",
            target_model_id: "Model_42".to_string(),
            message: invalid(),
        },
        Row {
            case: "an ARN of a resource this emulator holds none of",
            target_model_id: format!(
                "arn:aws:bedrock:{REGION}:000000000000:custom-model/acme.tuned/abcdefghijkl"
            ),
            message: invalid(),
        },
    ];

    let emulator = Emulator::new();
    for row in rows {
        let case = row.case;
        let reply = optimize(&emulator, &row.target_model_id).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected 400, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.error_code(case),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            reply.json(case)
        );
        assert_eq!(
            reply.message(case),
            row.message,
            "case {case:?}: expected {:?}, got {:?}",
            row.message,
            reply.message(case)
        );
    }
}

/// The CONTROL: a model this emulator does publish is served, so the refusals above are about the
/// references they name and not about the operation.
#[tokio::test]
async fn a_published_model_is_still_served() {
    let emulator = Emulator::new();
    // Source: the Bedrock Runtime catalogue's served text rows.
    for target_model_id in ["amazon.nova-lite-v1:0", "anthropic.claude-3-haiku-20240307-v1:0"] {
        let reply = optimize(&emulator, target_model_id).await;
        assert_eq!(
            reply.status, 200,
            "case {target_model_id:?}: a published model is optimized for, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert!(
            !reply.body.is_empty(),
            "case {target_model_id:?}: the served optimization carries a stream body"
        );
    }
}

/// A reference the request does not state at all is the MODEL's own constraint rather than either
/// clause above: the member is required, so the refusal names it.
#[tokio::test]
async fn a_request_naming_no_model_is_refused_for_the_member() {
    let emulator = Emulator::new();
    let reply = emulator
        .bedrock(
            ACCOUNT_KEY,
            "POST",
            "/optimize-prompt",
            Some(json!({ "input": { "textPrompt": { "text": "make this prompt better" } } })),
        )
        .await;
    assert_eq!(
        reply.status, 400,
        "a request stating no targetModelId is refused, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let message = reply.message("no targetModelId");
    assert!(
        message.contains("targetModelId"),
        "the refusal must name the member the request left out, got {message:?}"
    );
    assert!(
        !message.contains("Model not found") && !message.contains(INVALID_MODEL_ID),
        "a member the request never stated is refused for the member, not as a model reference, \
         got {message:?}"
    );
}

/// Every refusal above leaves the answer a plain JSON document rather than an event stream, which
/// is what an SDK can decode the modelled error from.
#[tokio::test]
async fn a_refused_optimization_is_not_answered_with_a_stream() {
    let emulator = Emulator::new();
    for target_model_id in ["acme.not-a-model-v1", "totally-unknown"] {
        let reply = optimize(&emulator, target_model_id).await;
        assert_ne!(
            reply.content_type, "application/vnd.amazon.eventstream",
            "case {target_model_id:?}: a refused request must not answer an event stream, got {:?}",
            reply.content_type
        );
        assert_ne!(
            reply.json(target_model_id),
            Value::Null,
            "case {target_model_id:?}: the refusal is a JSON document"
        );
    }
}
