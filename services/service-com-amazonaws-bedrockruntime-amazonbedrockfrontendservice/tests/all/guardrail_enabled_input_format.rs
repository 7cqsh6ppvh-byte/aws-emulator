// SPDX-License-Identifier: CC0-1.0

//! The format a GUARDRAIL-ENABLED invocation's own input has to be in, end to end over
//! the router, on both invoke surfaces.
//!
//! The rule under test: **an invocation that turns a guardrail on is answered on its own
//! input first.** A guardrail reads the request's input before the model is reached, so a
//! guardrail-enabled request whose input is not in the form such an invocation requires —
//! bytes that are not the invoked provider's request object, an object missing a member
//! that format requires or binding one to another JSON type, an input carrying no text to
//! guard, or a body asking for selective guarding without the marking that selects it, and
//! equally a guardrail named without the revision that selects what it applies — is
//! refused `400 ValidationException` with the one fixed sentence this service states that
//! class in, before the guardrail reference is looked for and before any event stream
//! opens. Only a request whose input IS in that form is answered on the guardrail itself,
//! and an input of that shape with no guardrail enabled keeps the invoked family's own
//! wording for what is wrong with it.
//!
//! The rows span what the rule generalises over: how the input leaves the required format,
//! which model family's request format it is read against, and which of the two invoke
//! surfaces it arrived on — the unary `InvokeModel` and the streaming
//! `InvokeModelWithResponseStream`, which take the same request and so refuse it alike.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state;
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::guardrail_registry::{
    GuardrailPolicies, PublishedGuardrail, DRAFT_VERSION,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::bedrock_runtime_inference::{emulator_with_engine, send, Call};

/// The guardrail this suite's account holds: an id of the width the control plane mints
/// ([`state::GUARDRAIL_ID_LENGTH`]), published with policies that block nothing, so a
/// served row is served and not intervened.
const HELD_GUARDRAIL: &str = "abcd1234efgh";

/// A readable reference naming no guardrail this account holds — the same width, so it
/// addresses a guardrail and is a failed LOOKUP rather than an unreadable value.
const ABSENT_GUARDRAIL: &str = "ffff0000ffff";

/// A value the service cannot read as addressing a guardrail at all: a guardrail's NAME,
/// which the member's own `@pattern`
/// (`smithy_query(query="shape",shape="GuardrailIdentifier")`) admits.
const GUARDRAIL_NAME: &str = "mysupportticketguardrail2026";

/// The models the rows invoke, one per request format read below: Nova's chat transcript,
/// Llama's raw prompt and Titan Text's input text
/// (`crate::bedrock_runtime_inference` invokes the same catalogue).
const NOVA: &str = "amazon.nova-lite-v1:0";
const LLAMA: &str = "meta.llama3-8b-instruct-v1:0";
const TITAN: &str = "amazon.titan-text-lite-v1";

/// The two surfaces that take this request, as the tail of the URI each is bound to
/// (`smithy_query(query="digest")`).
const SURFACES: [(&str, &str); 2] = [
    ("InvokeModel", "invoke"),
    ("InvokeModelWithResponseStream", "invoke-with-response-stream"),
];

/// The emulator with the guardrail the Bedrock control plane would have published —
/// through the very function that plane publishes one with.
fn emulator_holding_a_guardrail() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let (engine, router) = emulator_with_engine();
    assert!(
        state::guardrail_registry::publish(
            &*engine,
            PublishedGuardrail {
                id: HELD_GUARDRAIL.to_string(),
                arn: engine::emulator_arn("bedrock", "us-east-1", &format!("guardrail/{HELD_GUARDRAIL}")),
                revisions: BTreeMap::from([
                    (DRAFT_VERSION.to_string(), GuardrailPolicies::default()),
                    ("1".to_string(), GuardrailPolicies::default()),
                ]),
            },
        ),
        "the guardrail registry of this service must take the published guardrail"
    );
    (engine, router)
}

/// One invocation of `model_id` on `surface`, carrying `body` verbatim and the guardrail
/// headers the request names a guardrail with.
async fn invoke(
    router: &MultiServiceRouter,
    surface: &str,
    model_id: &str,
    body: &str,
    identifier: Option<&str>,
    version: Option<&str>,
) -> Call {
    let mut headers = vec![("content-type", "application/json")];
    if let Some(identifier) = identifier {
        headers.push(("x-amzn-bedrock-guardrailidentifier", identifier));
    }
    if let Some(version) = version {
        headers.push(("x-amzn-bedrock-guardrailversion", version));
    }
    send(
        router,
        "POST",
        &format!("/model/{model_id}/{surface}"),
        &headers,
        body.as_bytes().to_vec(),
    )
    .await
}

/// The `message` member of a refusal.
fn message_of(call: &Call) -> String {
    call.json()["message"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// A body of the invoked family's own request format, carrying text to guard.
fn well_formed(model_id: &str) -> String {
    match model_id {
        LLAMA => json!({ "prompt": "Name one planet." }).to_string(),
        TITAN => json!({ "inputText": "Name one planet." }).to_string(),
        _ => json!({ "messages": [{ "role": "user", "content": [{ "text": "Name one planet." }] }] })
            .to_string(),
    }
}

/// RULE: a guardrail-enabled invocation whose INPUT is not in the format such an
/// invocation requires is refused `400 ValidationException` with the service's one fixed
/// sentence for that class, on both invoke surfaces — never with a schema complaint about
/// a member, never with a complaint about the guardrail, and never with an opened stream.
#[tokio::test]
async fn a_guardrail_enabled_input_outside_the_required_format_is_refused_on_the_format() {
    let (engine, router) = emulator_holding_a_guardrail();

    // (case, the model whose request format the body is read against, the body)
    let rows: Vec<(&str, &str, String)> = vec![
        ("bytes that are not JSON at all", NOVA, "Name one planet.".to_string()),
        ("JSON that is not an object", NOVA, r#"["Name one planet."]"#.to_string()),
        (
            "another family's request format",
            NOVA,
            json!({ "inputText": "Name one planet." }).to_string(),
        ),
        (
            "a member bound to another JSON type",
            NOVA,
            json!({ "messages": "Name one planet." }).to_string(),
        ),
        ("a conversation with no turn in it", NOVA, json!({ "messages": [] }).to_string()),
        (
            "an input of images alone, with no text to guard",
            NOVA,
            json!({ "messages": [{ "role": "user", "content": [
                { "image": { "format": "png", "source": { "bytes": "aGk=" } } },
            ] }] })
            .to_string(),
        ),
        (
            "the raw-prompt family, the prompt left blank",
            LLAMA,
            json!({ "prompt": "   " }).to_string(),
        ),
        (
            "the raw-prompt family, no prompt at all",
            LLAMA,
            json!({ "temperature": 0.5 }).to_string(),
        ),
        (
            "the input-text family, selective guarding asked for and nothing marked",
            TITAN,
            json!({
                "inputText": "Name one planet.",
                "amazon-bedrock-guardrailConfig": { "tagSuffix": "xyz" },
            })
            .to_string(),
        ),
        (
            "the input-text family, another suffix marked than the one configured",
            TITAN,
            json!({
                "inputText": "<amazon-bedrock-guardrails-guardContent_abc>Name one \
                              planet.</amazon-bedrock-guardrails-guardContent_abc>",
                "amazon-bedrock-guardrailConfig": { "tagSuffix": "xyz" },
            })
            .to_string(),
        ),
    ];

    for (case, model_id, body) in rows {
        for (operation, surface) in SURFACES {
            // The guardrail named is one this account HOLDS, named with a revision it
            // holds, so nothing about the reference could be what the refusal is about.
            let call = invoke(
                &router,
                surface,
                model_id,
                &body,
                Some(HELD_GUARDRAIL),
                Some("1"),
            )
            .await;
            assert_eq!(
                call.status,
                400,
                "case {case:?} on {operation}: expected the refusal before anything was \
                 served, got {} / {}",
                call.status,
                String::from_utf8_lossy(&call.body)
            );
            assert_eq!(
                call.error_code(),
                "ValidationException",
                "case {case:?} on {operation}: expected ValidationException, got {:?}",
                call.error_code()
            );
            assert_eq!(
                message_of(&call),
                state::GUARDRAIL_REFERENCE_FORMAT_MESSAGE,
                "case {case:?} on {operation}: expected {:?}, got {:?}",
                state::GUARDRAIL_REFERENCE_FORMAT_MESSAGE,
                message_of(&call)
            );
        }
    }

    // The POSITIVE control the rule must not swallow: the same guardrail over an input
    // that IS in the required format is served, on both surfaces and for every family's
    // own request format — including a body that marks the content to guard.
    for model_id in [NOVA, LLAMA, TITAN] {
        let marked = json!({
            "inputText": "<amazon-bedrock-guardrails-guardContent_xyz>Name one \
                          planet.</amazon-bedrock-guardrails-guardContent_xyz>",
            "amazon-bedrock-guardrailConfig": { "tagSuffix": "xyz" },
        })
        .to_string();
        let bodies: Vec<(&str, String)> = if model_id == TITAN {
            vec![
                ("the family's own format", well_formed(model_id)),
                ("the content to guard marked", marked),
            ]
        } else {
            vec![("the family's own format", well_formed(model_id))]
        };
        for (case, body) in bodies {
            for (operation, surface) in SURFACES {
                let call = invoke(
                    &router,
                    surface,
                    model_id,
                    &body,
                    Some(HELD_GUARDRAIL),
                    Some("1"),
                )
                .await;
                assert_eq!(
                    call.status,
                    200,
                    "case {case:?} on {operation} for {model_id}: an input in the required \
                     format is served, got {} / {}",
                    call.status,
                    String::from_utf8_lossy(&call.body)
                );
            }
        }
    }
    drop(engine);
}

/// RULE: once the input is in the required format, the guardrail REFERENCE decides the
/// answer, read in order — a value addressing no guardrail at all is refused on the
/// identifier, a reference naming no revision is the same fixed input-format sentence
/// (the guardrail input is incomplete), and a complete reference naming a guardrail this
/// account does not hold is refused on the identifier. Both surfaces answer alike.
#[tokio::test]
async fn the_guardrail_reference_decides_the_answer_once_the_input_is_in_format() {
    let (engine, router) = emulator_holding_a_guardrail();
    let held_arn =
        engine::emulator_arn("bedrock", "us-east-1", &format!("guardrail/{HELD_GUARDRAIL}"));

    // (case, the identifier, the version named, the answer: None is "served")
    let rows: Vec<(&str, String, Option<&str>, Option<&str>)> = vec![
        (
            "the held guardrail, a revision it holds",
            HELD_GUARDRAIL.to_string(),
            Some("1"),
            None,
        ),
        (
            "the held guardrail by its ARN, its draft",
            held_arn.clone(),
            Some(DRAFT_VERSION),
            None,
        ),
        (
            "the held guardrail, no revision named",
            HELD_GUARDRAIL.to_string(),
            None,
            Some(state::GUARDRAIL_REFERENCE_FORMAT_MESSAGE),
        ),
        (
            "a readable reference naming no guardrail of this account",
            ABSENT_GUARDRAIL.to_string(),
            Some("1"),
            Some(state::INVALID_GUARDRAIL_IDENTIFIER_MESSAGE),
        ),
        (
            "an ARN naming no guardrail of this account",
            engine::emulator_arn("bedrock", "us-east-1", &format!("guardrail/{ABSENT_GUARDRAIL}")),
            Some("1"),
            Some(state::INVALID_GUARDRAIL_IDENTIFIER_MESSAGE),
        ),
        (
            "a guardrail's name rather than its id, with a revision",
            GUARDRAIL_NAME.to_string(),
            Some("1"),
            Some(state::INVALID_GUARDRAIL_IDENTIFIER_MESSAGE),
        ),
        (
            "a guardrail's name rather than its id, with none",
            GUARDRAIL_NAME.to_string(),
            None,
            Some(state::INVALID_GUARDRAIL_IDENTIFIER_MESSAGE),
        ),
        (
            "no guardrail enabled at all",
            String::new(),
            None,
            None,
        ),
    ];

    for (case, identifier, version, expected) in rows {
        for (operation, surface) in SURFACES {
            let named = (!identifier.is_empty()).then_some(identifier.as_str());
            let call = invoke(
                &router,
                surface,
                NOVA,
                &well_formed(NOVA),
                named,
                version,
            )
            .await;
            match expected {
                None => assert_eq!(
                    call.status,
                    200,
                    "case {case:?} on {operation}: expected the invocation to be served, got \
                     {} / {}",
                    call.status,
                    String::from_utf8_lossy(&call.body)
                ),
                Some(message) => {
                    assert_eq!(
                        call.status,
                        400,
                        "case {case:?} on {operation}: expected 400, got {} / {}",
                        call.status,
                        String::from_utf8_lossy(&call.body)
                    );
                    assert_eq!(
                        message_of(&call),
                        message,
                        "case {case:?} on {operation}: expected {message:?}, got {:?}",
                        message_of(&call)
                    );
                }
            }
        }
    }
    drop(engine);
}

/// RULE, the other direction: the input-format sentence belongs to a guardrail-ENABLED
/// request. The same malformed bodies with no guardrail enabled keep the invoked family's
/// own wording for what is wrong with them, so a client is told about its body and not
/// about a guardrail it never asked for.
#[tokio::test]
async fn a_malformed_body_with_no_guardrail_enabled_keeps_the_familys_own_wording() {
    let (engine, router) = emulator_holding_a_guardrail();

    for (case, model_id, body) in [
        ("another family's request format", NOVA, json!({ "inputText": "hi" }).to_string()),
        (
            "a member bound to another JSON type",
            NOVA,
            json!({ "messages": "hi" }).to_string(),
        ),
        ("bytes that are not JSON at all", LLAMA, "hi".to_string()),
    ] {
        for (operation, surface) in SURFACES {
            let call = invoke(&router, surface, model_id, &body, None, None).await;
            assert_eq!(
                call.status,
                400,
                "case {case:?} on {operation}: expected 400, got {} / {}",
                call.status,
                String::from_utf8_lossy(&call.body)
            );
            let message = message_of(&call);
            assert_ne!(
                message,
                state::GUARDRAIL_REFERENCE_FORMAT_MESSAGE,
                "case {case:?} on {operation}: an unguarded request is not refused on a \
                 guardrail it never enabled, got {message:?}"
            );
            assert!(
                message.starts_with("Malformed input request"),
                "case {case:?} on {operation}: expected the family's own wording for the \
                 body, got {message:?}"
            );
        }
    }
    drop(engine);
}
