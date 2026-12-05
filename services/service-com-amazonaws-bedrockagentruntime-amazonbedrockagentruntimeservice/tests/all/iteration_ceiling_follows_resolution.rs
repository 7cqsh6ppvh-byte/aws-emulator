// SPDX-License-Identifier: CC0-1.0

//! WHEN `AgenticRetrieveStream` reads the ceiling on the planning a retrieval may ask for,
//! end to end over HTTP.
//!
//! THE RULE UNDER TEST: the bound on `maxAgentIteration` is a bound on the passes the
//! planner makes over the knowledge bases the retrieval READS, so it is decided only once
//! those retrievers have been resolved. A request naming a knowledge base this plane does
//! not hold earns that knowledge base's modelled `ResourceNotFoundException` (HTTP 404)
//! whatever iteration count it asks for, and a request whose retrievers do resolve earns the
//! modelled `ValidationException` (HTTP 400) when it asks for more passes than the service
//! plans, while every count up to the ceiling is served.
//!
//! The rows span what the rule generalises over: the iteration count (none at all, one, the
//! ceiling itself, one past it, far past it, and the largest an `Integer` carries), whether
//! the knowledge base the retriever names exists, and which absent identifier it is — the
//! 404's one variable part is the identifier the request carried.

use serde_json::{json, Value};

use crate::knowledge_base_retrieval::Emulator;
use crate::streaming_retrieval::{agentic_request, retriever, stream_post};

/// The query the retrievals are run for.
const QUERY: &str = "pier dredging schedule";

/// The most iterations the service plans, which a caller learns from the refusal of a
/// request past it.
const MAX_AGENT_ITERATION: i64 = 5;

/// A knowledge-base identifier of the form the model admits (`^[0-9a-zA-Z]{10}$`) that this
/// emulator holds no knowledge base for.
const ABSENT_KNOWLEDGE_BASE: &str = "KBABSENT77";

/// A second absent identifier, so the 404's variable part is shown to follow the request.
const OTHER_ABSENT_KNOWLEDGE_BASE: &str = "KBABSENT88";

/// The media type an event stream is served under, which a request this operation ACCEPTS
/// answers with.
const EVENT_STREAM: &str = "application/vnd.amazon.eventstream";

/// The sentence this plane states for a knowledge base the build-time plane does not hold.
fn knowledge_base_not_found(identifier: &str) -> String {
    format!("Knowledge Base with id {identifier} does not exist")
}

/// The sentence a retrieval asking for more planning than the service runs is refused with:
/// the count the request asked for and the maximum the service allows, both reported.
fn iteration_ceiling_message(requested: i64) -> String {
    format!(
        "The max number of agent iterations ({requested}) exceeds the maximum allowed \
         ({MAX_AGENT_ITERATION})."
    )
}

/// One row: the knowledge base the retriever names, the iterations the request allows, and
/// the status and whole message the rule requires.
struct Row {
    case: &'static str,
    /// `None` names the knowledge base this emulator HOLDS; `Some(id)` an absent one.
    absent: Option<&'static str>,
    iterations: i64,
    status: u16,
    /// The whole message the refusal states, or `None` for a request that is served.
    message: Option<String>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an absent knowledge base beside one iteration past the ceiling",
            absent: Some(ABSENT_KNOWLEDGE_BASE),
            iterations: MAX_AGENT_ITERATION + 1,
            status: 404,
            message: Some(knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE)),
        },
        Row {
            case: "an absent knowledge base beside an iteration count far past the ceiling",
            absent: Some(ABSENT_KNOWLEDGE_BASE),
            iterations: 100,
            status: 404,
            message: Some(knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE)),
        },
        Row {
            case: "another absent knowledge base beside the largest count an Integer carries",
            absent: Some(OTHER_ABSENT_KNOWLEDGE_BASE),
            iterations: i64::from(i32::MAX),
            status: 404,
            message: Some(knowledge_base_not_found(OTHER_ABSENT_KNOWLEDGE_BASE)),
        },
        Row {
            case: "an absent knowledge base beside the ceiling itself",
            absent: Some(ABSENT_KNOWLEDGE_BASE),
            iterations: MAX_AGENT_ITERATION,
            status: 404,
            message: Some(knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE)),
        },
        Row {
            case: "an absent knowledge base beside no iteration at all",
            absent: Some(ABSENT_KNOWLEDGE_BASE),
            iterations: 0,
            status: 404,
            message: Some(knowledge_base_not_found(ABSENT_KNOWLEDGE_BASE)),
        },
        Row {
            case: "a knowledge base this plane holds, beside one iteration past the ceiling",
            absent: None,
            iterations: MAX_AGENT_ITERATION + 1,
            status: 400,
            message: Some(iteration_ceiling_message(MAX_AGENT_ITERATION + 1)),
        },
        Row {
            case: "a knowledge base this plane holds, beside a count far past the ceiling",
            absent: None,
            iterations: 1_000,
            status: 400,
            message: Some(iteration_ceiling_message(1_000)),
        },
        Row {
            case: "a knowledge base this plane holds, beside the ceiling itself",
            absent: None,
            iterations: MAX_AGENT_ITERATION,
            status: 200,
            message: None,
        },
        Row {
            case: "a knowledge base this plane holds, beside one iteration",
            absent: None,
            iterations: 1,
            status: 200,
            message: None,
        },
        Row {
            case: "a knowledge base this plane holds, beside no iteration at all",
            absent: None,
            iterations: 0,
            status: 200,
            message: None,
        },
    ]
}

/// RULE: the iteration ceiling is read AFTER the retrievers are resolved, so an absent
/// knowledge base answers its own 404 whatever iteration count the request asks for, while a
/// retrieval whose knowledge base resolves is refused with the ceiling's 400 past it and
/// served up to it.
#[tokio::test]
async fn the_iteration_ceiling_is_read_after_the_retrievers_are_resolved() {
    let emulator = Emulator::new("agentic-iteration-order");
    let held = emulator.managed_knowledge_base("harbour-order").await;

    for row in rows() {
        let case = row.case;
        let identifier = row.absent.unwrap_or(held.as_str());
        let body: Value = agentic_request(
            QUERY,
            json!([retriever(identifier, None)]),
            json!({
                "agenticRetrieveConfiguration": { "maxAgentIteration": row.iterations },
                // An answer takes an iteration of its own, so it is not asked for: the rows
                // differ along the iterations ALLOWED, not along what else the request wants.
                "generateResponse": false,
            }),
        );
        let reply = stream_post(&emulator.router, "/agenticRetrieveStream", body).await;
        assert_eq!(
            reply.status, row.status,
            "case {case:?}: expected {}, got {} {:?}",
            row.status,
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let Some(message) = row.message else {
            assert_eq!(
                reply.content_type, EVENT_STREAM,
                "case {case:?}: an accepted retrieval answers an event stream, got {:?}",
                reply.content_type
            );
            continue;
        };
        let expected_code = if row.status == 404 {
            "ResourceNotFoundException"
        } else {
            "ValidationException"
        };
        assert_eq!(
            reply.error_code(case),
            expected_code,
            "case {case:?}: expected the modelled {expected_code}, got {:?}",
            reply.message(case)
        );
        assert_eq!(
            reply.message(case),
            message,
            "case {case:?}: expected the sentence for that class, got {:?}",
            reply.message(case)
        );
        assert_ne!(
            reply.content_type, EVENT_STREAM,
            "case {case:?}: a refused request must not answer an event stream"
        );
    }
}
