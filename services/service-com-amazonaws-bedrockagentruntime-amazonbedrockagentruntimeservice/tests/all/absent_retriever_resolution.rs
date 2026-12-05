// SPDX-License-Identifier: CC0-1.0

//! WHEN `AgenticRetrieveStream` (`POST /agenticRetrieveStream`) resolves the knowledge base a
//! retriever names, end to end over HTTP.
//!
//! THE RULE UNDER TEST: a request names its retrievers by identifier, and those identifiers
//! are resolved against the knowledge bases the account holds BEFORE any rule that is about
//! the resolved knowledge bases is decided — the ceiling on the planning run over them, the
//! model the planner plans them with, and the read itself. So a retriever naming a knowledge
//! base this plane does not hold is answered with the modelled `ResourceNotFoundException`
//! (HTTP 404) naming that identifier, out of band rather than on a stream, whatever else the
//! request carries; an identifier the member's own constraints do not admit never reaches
//! resolution at all and stays the request-shape fault it is (400); and a request whose
//! retrievers all resolve is served.
//!
//! The rows span what the rule generalises over: the FORM and the length of the absent
//! identifier (one character, digits only, mixed case, the longest the member admits, and one
//! character past it), WHICH retriever of the request carries it and how many retrievers
//! there are, and WHICH later rule the resolution outranks (the iteration ceiling, a planner
//! model reference this emulator cannot use, a bound on how many items to report).

use serde_json::{json, Value};

use crate::agent_and_flow_invocations::EVENT_STREAM;
use crate::knowledge_base_retrieval::Emulator;
use crate::streaming_retrieval::{agentic_request, retriever, stream_post, StreamReply};

/// The query the retrievals are run for.
const QUERY: &str = "pier dredging schedule";

/// The most iterations the service plans, which a caller learns from the refusal of a
/// request past it.
const MAX_AGENT_ITERATION: i64 = 5;

/// A model the Bedrock Runtime data plane of this emulator does not publish, so the planner
/// cannot plan a `CUSTOM` retrieval with it.
const ABSENT_MODEL: &str =
    "arn:aws:bedrock:us-west-2::foundation-model/amazon.absent-planner-v9:0";

/// The sentence this plane states for a knowledge base the build-time plane does not hold.
/// The identifier the request carried is the one variable part.
fn knowledge_base_not_found(identifier: &str) -> String {
    format!("Knowledge Base with id {identifier} does not exist")
}

/// One agentic retrieval over `retrievers`, with `extra` merged over the request.
async fn agentic(emulator: &Emulator, retrievers: Value, extra: Value) -> StreamReply {
    stream_post(
        &emulator.router,
        "/agenticRetrieveStream",
        agentic_request(QUERY, retrievers, extra),
    )
    .await
}

/// Assert `reply` is the modelled `ResourceNotFoundException` naming `identifier`, carried as
/// a 404 of its own rather than on a stream the request would first have earned.
fn assert_not_found(case: &str, reply: &StreamReply, identifier: &str) {
    assert_eq!(
        reply.status,
        404,
        "case {case:?}: expected 404, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(
        reply.error_code(case),
        "ResourceNotFoundException",
        "case {case:?}: expected the modelled ResourceNotFoundException, got {:?}",
        reply.message(case)
    );
    assert_eq!(
        reply.message(case),
        knowledge_base_not_found(identifier),
        "case {case:?}: expected the sentence for that class naming the identifier the \
         request carried, got {:?}",
        reply.message(case)
    );
    assert_ne!(
        reply.content_type, EVENT_STREAM,
        "case {case:?}: a request refused before the retrieval began must not answer an \
         event stream"
    );
}

/// RULE: the identifier of an absent knowledge base is reported verbatim in the 404, for
/// every identifier the member's constraints admit; an identifier they do not admit is the
/// request-shape fault it is and never reaches resolution.
#[tokio::test]
async fn an_absent_knowledge_base_is_the_missing_resource_whatever_form_its_id_takes() {
    // The forms the member admits come from its own constraints
    // (`smithy_query(query="shape",shape="KnowledgeBaseId")`: `@length` max 10, `@pattern`
    // `^[0-9a-zA-Z]+$`), tried at one character, digits only, mixed case and the longest
    // length it admits — then one character past that length, and one character the pattern
    // excludes, neither of which is an identifier to resolve.
    //
    // (case, the identifier, whether the member admits it)
    let rows: Vec<(&str, &str, bool)> = vec![
        ("a one-character identifier", "k", true),
        ("an all-digit identifier", "9074", true),
        ("a mixed-case identifier", "kbAbSeNt", true),
        ("the longest identifier the member admits", "Zz0123456x", true),
        ("one character past that length", "Zz0123456xy", false),
        ("a character the pattern excludes", "kb-absent", false),
    ];

    let emulator = Emulator::new("agentic-absent-id-forms");
    for (case, identifier, admitted) in rows {
        let reply = agentic(
            &emulator,
            json!([retriever(identifier, None)]),
            json!({ "generateResponse": false }),
        )
        .await;
        if admitted {
            assert_not_found(case, &reply, identifier);
            continue;
        }
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected 400, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.error_code(case),
            "ValidationException",
            "case {case:?}: expected the modelled ValidationException, got {:?}",
            reply.message(case)
        );
        assert_ne!(
            reply.message(case),
            knowledge_base_not_found(identifier),
            "case {case:?}: an identifier the member does not admit is never resolved, so \
             the refusal is about the request and not about a missing knowledge base"
        );
    }
}

/// RULE: every retriever of the request is resolved, so an absent knowledge base is reported
/// wherever among them it is named — while a request whose retrievers all resolve is served.
#[tokio::test]
async fn the_absent_knowledge_base_is_reported_wherever_the_request_names_it() {
    /// An identifier of the form the member admits that this emulator holds no knowledge
    /// base for.
    const ABSENT: &str = "KBABSENT31";
    /// A second absent identifier, so the reported one is shown to follow the request.
    const OTHER_ABSENT: &str = "KBABSENT32";

    let emulator = Emulator::new("agentic-absent-position");
    let first = emulator.managed_knowledge_base("harbour-one").await;
    let second = emulator.managed_knowledge_base("harbour-two").await;

    // (case, the identifiers the retrievers name in order, the absent one the 404 reports)
    let rows: Vec<(&str, Vec<&str>, Option<&str>)> = vec![
        ("one retriever, naming an absent knowledge base", vec![ABSENT], Some(ABSENT)),
        (
            "the absent knowledge base named first, a held one after it",
            vec![ABSENT, first.as_str()],
            Some(ABSENT),
        ),
        (
            "a held knowledge base first, the absent one after it",
            vec![first.as_str(), ABSENT],
            Some(ABSENT),
        ),
        (
            "two held knowledge bases, the absent one last",
            vec![first.as_str(), second.as_str(), ABSENT],
            Some(ABSENT),
        ),
        (
            "the absent knowledge base between two held ones",
            vec![first.as_str(), ABSENT, second.as_str()],
            Some(ABSENT),
        ),
        (
            "a held knowledge base first, then two distinct absent ones",
            vec![first.as_str(), ABSENT, OTHER_ABSENT],
            Some(ABSENT),
        ),
        (
            "a second absent identifier, named after a held knowledge base",
            vec![first.as_str(), OTHER_ABSENT],
            Some(OTHER_ABSENT),
        ),
        (
            "every retriever naming a knowledge base this plane holds",
            vec![first.as_str(), second.as_str()],
            None,
        ),
    ];

    for (case, identifiers, absent) in rows {
        let retrievers: Vec<Value> = identifiers
            .iter()
            .map(|identifier| retriever(identifier, None))
            .collect();
        let reply = agentic(
            &emulator,
            json!(retrievers),
            json!({ "generateResponse": false }),
        )
        .await;
        let Some(absent) = absent else {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected the retrieval to be streamed, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            reply.frames(case);
            continue;
        };
        assert_not_found(case, &reply, absent);
    }
}

/// RULE: resolution precedes every rule that is about the resolved knowledge bases, so the
/// 404 is what a request naming an absent one earns however much planning it asks for,
/// whatever model it asks to be planned with and whatever it overrides about the read —
/// while the same request over a knowledge base this plane holds is decided by those rules.
#[tokio::test]
async fn resolution_outranks_the_rules_read_after_it() {
    /// An identifier of the form the member admits that this emulator holds no knowledge
    /// base for.
    const ABSENT: &str = "KBABSENT43";

    /// The `CUSTOM` planner configuration naming a model this emulator does not publish:
    /// over a knowledge base that resolves, the planner reports that reference on the
    /// stream the request already earned.
    fn planner_this_emulator_cannot_use() -> Value {
        json!({
            "foundationModelType": "CUSTOM",
            "foundationModelConfiguration": {
                "type": "BEDROCK_FOUNDATION_MODEL",
                "bedrockFoundationModelConfiguration": {
                    "modelConfiguration": { "modelArn": ABSENT_MODEL },
                },
            },
        })
    }

    // (case, the members merged over the request, the retrieval overrides)
    let rows: Vec<(&str, Value, Option<Value>)> = vec![
        ("nothing else the request could be refused for", json!({}), None),
        (
            "one iteration more planning than the service plans",
            json!({
                "agenticRetrieveConfiguration": { "maxAgentIteration": MAX_AGENT_ITERATION + 1 },
            }),
            None,
        ),
        (
            "far more planning than the service plans",
            json!({ "agenticRetrieveConfiguration": { "maxAgentIteration": 4_096 } }),
            None,
        ),
        (
            "a planner model this emulator does not publish",
            json!({ "agenticRetrieveConfiguration": planner_this_emulator_cannot_use() }),
            None,
        ),
        (
            "that planner model beside more planning than the service plans",
            json!({
                "agenticRetrieveConfiguration": {
                    "foundationModelType": "CUSTOM",
                    "foundationModelConfiguration":
                        planner_this_emulator_cannot_use()["foundationModelConfiguration"].clone(),
                    "maxAgentIteration": MAX_AGENT_ITERATION + 2,
                },
            }),
            None,
        ),
        (
            "a bound on how many items each retriever reports",
            json!({}),
            Some(json!({ "maxNumberOfResults": 3 })),
        ),
    ];

    let emulator = Emulator::new("agentic-absent-precedence");
    let held = emulator.managed_knowledge_base("harbour-precedence").await;

    for (case, extra, overrides) in rows {
        let mut body = extra.clone();
        body["generateResponse"] = json!(false);
        let reply = agentic(
            &emulator,
            json!([retriever(ABSENT, overrides.clone())]),
            body,
        )
        .await;
        assert_not_found(case, &reply, ABSENT);
    }

    // The contrast: the two rules the 404 outranked do decide the SAME requests once the
    // retriever resolves — the ceiling out of band, the planner's reference on the stream
    // the admitted retrieval opened.
    let case = "the ceiling, over a knowledge base this plane holds";
    let reply = agentic(
        &emulator,
        json!([retriever(&held, None)]),
        json!({
            "agenticRetrieveConfiguration": { "maxAgentIteration": MAX_AGENT_ITERATION + 1 },
            "generateResponse": false,
        }),
    )
    .await;
    assert_eq!(
        reply.status,
        400,
        "case {case:?}: expected 400, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(
        reply.error_code(case),
        "ValidationException",
        "case {case:?}: expected the modelled ValidationException, got {:?}",
        reply.message(case)
    );

    let case = "the planner's reference, over a knowledge base this plane holds";
    let reply = agentic(
        &emulator,
        json!([retriever(&held, None)]),
        json!({
            "agenticRetrieveConfiguration": planner_this_emulator_cannot_use(),
            "generateResponse": false,
        }),
    )
    .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected the retrieval the request earned to be streamed, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.frames(case);
}
