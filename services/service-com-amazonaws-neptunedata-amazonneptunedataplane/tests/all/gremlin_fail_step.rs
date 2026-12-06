// SPDX-License-Identifier: CC0-1.0

//! A Gremlin traversal that HALTS ITSELF, end to end over HTTP.
//!
//! The rule under test: when a traverser reaches the step a traversal is written to end
//! itself with, the engine stops the run and answers the modelled query-failure error
//! (`FailureByQueryException`, HTTP 500) whose message is the message that step carries —
//! and nothing the halted traversal wrote is committed, so a later read sees exactly what
//! the traversals before it committed. A step nothing reaches triggers nothing: the
//! traversal is answered, and what it wrote is committed as any other traversal's writes
//! are.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted graph and serialization — the same path a
//! client takes.
//!
//! The tables below span what the rule generalises over: the form of the message the step
//! carries (one word, a sentence with punctuation, one naming a number, none at all),
//! where the step sits in the traversal (after a write, after a read, after a filter),
//! how many traversers reach it (one, several, none), which writing step the halted
//! traversal used (`addV`, a property written onto an element already stored, a property
//! written onto several elements), and which query language the read afterwards is written
//! in (Gremlin and openCypher, over the one graph both endpoints share).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service. `neptune-db` is neptunedata's sigv4
/// signing name, and it is what routes a request to this service.
const SIGNED_FOR_NEPTUNE_DB: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/neptune-db/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The error class a traversal that halted itself is reported through, as the status it
/// carries and the wire code a client branches on.
/// Source: smithy_query(query="shape", shape="FailureByQueryException") — the operation's
/// modelled "Raised when a request fails" error and its `httpError`.
const QUERY_FAILURE: (u16, &str) = (500, "FailureByQueryException");

/// The message a halting step written with NO message of its own reports. Spelled out here
/// rather than imported from the crate, so a wrong default in `src/state/` fails this test.
/// Source: the message Apache TinkerPop's `FailStep` is constructed with when the step
/// names none.
const DEFAULT_FAIL_MESSAGE: &str = "fail() Step Triggered";

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`) without its shape namespace, or the empty string on a
    /// success.
    fn error_code(&self) -> &str {
        self.body["__type"]
            .as_str()
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
    }

    /// The text an SDK client surfaces as the error's message.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    fn detailed_message(&self) -> &str {
        self.body["detailedMessage"].as_str().unwrap_or_default()
    }

    /// The results a Gremlin answer carries: `result.data` is the typed GraphSON list of
    /// what the traversal answered.
    fn gremlin_data(&self) -> Vec<Value> {
        self.body["result"]["data"]["@value"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The rows an openCypher answer carries.
    fn rows(&self) -> Vec<Value> {
        self.body["results"].as_array().cloned().unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, uri: &str, body: Value) -> Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "neptune-db.us-east-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_NEPTUNE_DB)
        .header("content-type", "application/json")
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = response.into_body().to_vec();
    Answer {
        status,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    }
}

/// `ExecuteGremlinQuery` is `POST /gremlin`, with the traversal in the body member
/// `gremlin`.
/// Source: smithy_query(query="operation", operation="ExecuteGremlinQuery") — the http
/// binding and `gremlinQuery`'s `jsonName`.
async fn execute_gremlin(router: &MultiServiceRouter, query: &str) -> Answer {
    call(router, "/gremlin", json!({ "gremlin": query })).await
}

/// `ExecuteOpenCypherQuery` is `POST /opencypher`, with the query in `query` and its
/// parameters in `parameters`.
/// Source: smithy_query(query="operation", operation="ExecuteOpenCypherQuery") — the http
/// binding and `openCypherQuery`'s `jsonName`.
async fn execute_open_cypher(
    router: &MultiServiceRouter,
    query: &str,
    parameters: &str,
) -> Answer {
    call(
        router,
        "/opencypher",
        json!({ "query": query, "parameters": parameters }),
    )
    .await
}

/// A traversal that must be answered, with what it answered.
async fn committed(router: &MultiServiceRouter, case: &str, traversal: &str) -> Answer {
    let answered = execute_gremlin(router, traversal).await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: {traversal:?} must be answered, got {} with {}",
        answered.status, answered.body
    );
    answered
}

/// One halted traversal, and the message its failure must report.
struct HaltCase {
    case: &'static str,
    /// Traversals submitted and committed before the halted one, which give the halting
    /// step something to reach.
    before: &'static [&'static str],
    /// The traversal that halts itself.
    halted: &'static str,
    /// The message the failure must carry: the one the halting step names.
    message: &'static str,
}

/// The rows. Each differs in the form of the message, where the halting step sits and how
/// many traversers reach it.
const HALT_CASES: &[HaltCase] = &[
    HaltCase {
        case: "one word, reached by the vertex the same traversal added",
        before: &[],
        halted: "g.addV('Dropped').fail('halted')",
        message: "halted",
    },
    HaltCase {
        case: "a sentence with spaces and punctuation",
        before: &[],
        halted: "g.addV('Dropped').property('tok','t-1').fail('traversal halted on purpose: \
                 the precondition did not hold!')",
        message: "traversal halted on purpose: the precondition did not hold!",
    },
    HaltCase {
        case: "a message naming a number",
        before: &[],
        halted: "g.addV('Dropped').fail('stopped after 42 elements')",
        message: "stopped after 42 elements",
    },
    HaltCase {
        case: "no message at all, so the step's own default is reported",
        before: &[],
        halted: "g.addV('Dropped').fail()",
        message: DEFAULT_FAIL_MESSAGE,
    },
    HaltCase {
        case: "a read-only traversal reaching the step",
        before: &["g.addV('Kept')"],
        halted: "g.V().fail('nothing may be read here')",
        message: "nothing may be read here",
    },
    HaltCase {
        case: "several traversers reach the step, and one failure is reported",
        before: &["g.addV('Kept')", "g.addV('Kept')", "g.addV('Kept')"],
        halted: "g.V().hasLabel('Kept').fail('too many to go on with')",
        message: "too many to go on with",
    },
    HaltCase {
        case: "the step after a filter that kept one of several elements",
        before: &["g.addV('Kept').property('code','SEA')", "g.addV('Kept')"],
        halted: "g.V().has('code','SEA').fail('SEA is not allowed through')",
        message: "SEA is not allowed through",
    },
    HaltCase {
        case: "a step that follows a value read, not an element",
        before: &["g.addV('Kept').property('code','ANC')"],
        halted: "g.V().values('code').fail('the value may not leave')",
        message: "the value may not leave",
    },
];

#[tokio::test]
async fn a_halted_traversal_is_refused_with_the_message_its_step_carries() {
    for HaltCase {
        case,
        before,
        halted,
        message,
    } in HALT_CASES
    {
        let router = emulator();
        for traversal in *before {
            committed(&router, case, traversal).await;
        }

        let answered = execute_gremlin(&router, halted).await;
        assert_eq!(
            (answered.status, answered.error_code()),
            QUERY_FAILURE,
            "case {case:?}: {halted:?} must be refused through the modelled query failure, \
             got {} with {}",
            answered.status,
            answered.body
        );
        assert_eq!(
            answered.message(),
            *message,
            "case {case:?}: the failure must report the message the step carries, got {:?}",
            answered.message()
        );
        assert_eq!(
            answered.detailed_message(),
            *message,
            "case {case:?}: the failure's detailed message must be that same text, got {:?}",
            answered.detailed_message()
        );
        assert!(
            !answered.body["requestId"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "case {case:?}: the failure must name the request it answers, got {}",
            answered.body
        );
    }
}

/// One halted traversal that WROTE, and the read that proves nothing it wrote was
/// committed.
struct RollbackCase {
    case: &'static str,
    /// The traversals committed before the halted one.
    before: &'static [&'static str],
    /// The traversal that writes and then halts itself.
    halted: &'static str,
    /// A traversal run afterwards, and the GraphSON it must answer — exactly what the
    /// committed traversals left behind.
    read: &'static str,
    answers: fn() -> Vec<Value>,
}

/// The rows differ along the writing step the halted traversal used, how many elements it
/// wrote to, and whether it added an element or changed one already stored.
const ROLLBACK_CASES: &[RollbackCase] = &[
    RollbackCase {
        case: "the vertex the halted traversal added is not committed",
        before: &["g.addV('Kept').property('tok','t-1')"],
        halted: "g.addV('Dropped').property('tok','t-1').fail('halted on purpose')",
        read: "g.V().has('tok','t-1').label()",
        answers: || vec![Value::from("Kept")],
    },
    RollbackCase {
        case: "the property the halted traversal wrote over a stored one is not committed",
        before: &["g.addV('Kept').property('code','SEA')"],
        halted: "g.V().hasLabel('Kept').property('code','ANC').fail('halted on purpose')",
        read: "g.V().values('code')",
        answers: || vec![Value::from("SEA")],
    },
    RollbackCase {
        case: "a property the halted traversal wrote onto several elements is not committed",
        before: &["g.addV('Kept')", "g.addV('Kept')"],
        halted: "g.V().hasLabel('Kept').property('seen','yes').fail('halted on purpose')",
        read: "g.V().values('seen')",
        answers: Vec::new,
    },
    RollbackCase {
        case: "several vertices the halted traversal added are none of them committed",
        before: &["g.addV('Kept')"],
        halted: "g.addV('Dropped').addV('Dropped').fail('halted on purpose')",
        read: "g.V().label()",
        answers: || vec![Value::from("Kept")],
    },
    RollbackCase {
        case: "a halted traversal that wrote nothing leaves the graph as it was",
        before: &["g.addV('Kept')", "g.addV('Kept')"],
        halted: "g.V().hasLabel('Kept').fail('halted on purpose')",
        read: "g.V().count()",
        answers: || vec![json!({ "@type": "g:Int64", "@value": 2 })],
    },
];

#[tokio::test]
async fn a_halted_traversal_commits_nothing_it_wrote() {
    for RollbackCase {
        case,
        before,
        halted,
        read,
        answers,
    } in ROLLBACK_CASES
    {
        let router = emulator();
        for traversal in *before {
            committed(&router, case, traversal).await;
        }

        let answered = execute_gremlin(&router, halted).await;
        assert_eq!(
            (answered.status, answered.error_code()),
            QUERY_FAILURE,
            "case {case:?}: {halted:?} must be refused through the modelled query failure, \
             got {} with {}",
            answered.status,
            answered.body
        );

        let after = committed(&router, case, read).await;
        assert_eq!(
            after.gremlin_data(),
            answers(),
            "case {case:?}: {read:?} must see only what the committed traversals left, got {:?}",
            after.body["result"]
        );
    }
}

#[tokio::test]
async fn what_a_halted_traversal_wrote_is_absent_from_the_other_query_language_too() {
    // The two query endpoints read and write the ONE graph this engine holds, so a write
    // the Gremlin endpoint discarded is absent from an openCypher read as well.
    let router = emulator();
    committed(
        &router,
        "a committed write",
        "g.addV('Kept').property('tok','t-1')",
    )
    .await;

    let halted = "g.addV('Dropped').property('tok','t-1').fail('halted on purpose')";
    let answered = execute_gremlin(&router, halted).await;
    assert_eq!(
        (answered.status, answered.error_code()),
        QUERY_FAILURE,
        "{halted:?} must be refused through the modelled query failure, got {} with {}",
        answered.status,
        answered.body
    );

    let read = execute_open_cypher(
        &router,
        "MATCH (n) WHERE n.tok = $tok RETURN labels(n) AS names",
        r#"{"tok": "t-1"}"#,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "the openCypher read must be answered, got {} with {}",
        read.status, read.body
    );
    assert_eq!(
        read.rows(),
        vec![json!({ "names": ["Kept"] })],
        "only the label the committed traversal wrote may come back, got {:?}",
        read.rows()
    );
}

/// One traversal whose halting step NOTHING reaches, and the read that proves the
/// traversal was answered and its writes committed.
struct UnreachedCase {
    case: &'static str,
    before: &'static [&'static str],
    /// The traversal carrying a halting step no traverser reaches.
    traversal: &'static str,
    /// What that traversal itself answers.
    answers: fn() -> Vec<Value>,
    read: &'static str,
    /// What the read afterwards answers.
    reads: fn() -> Vec<Value>,
}

/// The rows differ along what empties the stream before the step (an empty graph, a filter
/// that matched nothing, a filter over an element the same traversal added).
const UNREACHED_CASES: &[UnreachedCase] = &[
    UnreachedCase {
        case: "an empty graph leaves the step nothing to reach",
        before: &[],
        traversal: "g.V().fail('never triggered')",
        answers: Vec::new,
        read: "g.V().count()",
        reads: || vec![json!({ "@type": "g:Int64", "@value": 0 })],
    },
    UnreachedCase {
        case: "a filter that matched nothing leaves the step nothing to reach",
        before: &["g.addV('Kept')"],
        traversal: "g.V().hasLabel('Absent').fail('never triggered')",
        answers: Vec::new,
        read: "g.V().label()",
        reads: || vec![Value::from("Kept")],
    },
    UnreachedCase {
        case: "a write the same traversal filtered out is committed all the same",
        before: &[],
        traversal: "g.addV('Kept').hasLabel('Absent').fail('never triggered')",
        answers: Vec::new,
        read: "g.V().label()",
        reads: || vec![Value::from("Kept")],
    },
];

#[tokio::test]
async fn a_halting_step_no_traverser_reaches_leaves_the_traversal_answered() {
    for UnreachedCase {
        case,
        before,
        traversal,
        answers,
        read,
        reads,
    } in UNREACHED_CASES
    {
        let router = emulator();
        for written in *before {
            committed(&router, case, written).await;
        }

        let answered = committed(&router, case, traversal).await;
        assert_eq!(
            answered.gremlin_data(),
            answers(),
            "case {case:?}: {traversal:?} must answer what it reached, got {:?}",
            answered.body["result"]
        );

        let after = committed(&router, case, read).await;
        assert_eq!(
            after.gremlin_data(),
            reads(),
            "case {case:?}: {read:?} must see what the answered traversal committed, got {:?}",
            after.body["result"]
        );
    }
}

#[tokio::test]
async fn a_halting_step_handed_something_that_is_not_a_message_is_malformed() {
    // The step carries the text its failure reports, so an argument that is not one is a
    // query this engine read and cannot apply — which is the malformed-query refusal, not
    // a query failure.
    let router = emulator();
    let answered = execute_gremlin(&router, "g.addV('Dropped').fail(42)").await;
    assert_eq!(
        (answered.status, answered.error_code()),
        (400, "MalformedQueryException"),
        "a halting step handed a number must be refused as malformed, got {} with {}",
        answered.status,
        answered.body
    );

    let counted = committed(&router, "nothing was committed", "g.V().count()").await;
    assert_eq!(
        counted.gremlin_data(),
        vec![json!({ "@type": "g:Int64", "@value": 0 })],
        "the refused traversal must have written nothing, got {:?}",
        counted.body["result"]
    );
}
