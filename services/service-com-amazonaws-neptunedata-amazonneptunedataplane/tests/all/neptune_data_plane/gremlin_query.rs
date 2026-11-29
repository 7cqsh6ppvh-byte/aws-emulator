// SPDX-License-Identifier: CC0-1.0

//! `ExecuteGremlinQuery` as the WRITER of this engine's stored graph, end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted graph and serialization — the same path a
//! client takes. The suite shares the engine, the router and the request helpers of its
//! parent module, `tests/all/neptune_data_plane.rs`.
//!
//! The rule under test: the endpoint EVALUATES the traversal it was handed against the ONE
//! property graph this engine holds and COMMITS what that traversal wrote, so the elements
//! and properties a write traversal left behind are exactly what a later traversal reads
//! back, whichever writing step wrote them and whatever kind of value they carry; and every
//! traversal the engine answered is recorded once in the Gremlin registry, under the id the
//! answer reports, which is the `queryId` the status family then answers for. A traversal
//! naming a step this engine does not evaluate is answered as not implemented and recorded
//! nowhere.
//!
//! The tables below span what the rule generalises over: which writing step the traversal
//! uses (`addV`, `property`, `drop`), whether the vertex it adds is labelled, the kind of
//! each property value (text, whole number, fractional number, boolean), how many elements
//! the write reaches (none, one, several), and whether the writing traversal answers its
//! elements or is driven to exhaustion by a terminal action. A single write is one row of
//! each table; the last suite drives the same rule from several writers at once.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::state::{
    ComAmazonawsNeptunedataAmazonneptunedataplaneState, DEFAULT_VERTEX_LABEL,
};

use super::{
    emulator, execute_gremlin, graphson_count, graphson_int, gremlin_data, query_status, Emulator,
};

/// One row of the write table: the traversals that WRITE, in the order they are submitted,
/// then the one traversal that READS afterwards and the GraphSON data that read must answer.
struct WriteCase {
    case: &'static str,
    writes: &'static [&'static str],
    read: &'static str,
    answers: Vec<Value>,
}

/// The rows. Each one starts from an empty graph, so what the read answers can only come
/// from what the writes before it stored.
fn write_cases() -> Vec<WriteCase> {
    vec![
        WriteCase {
            case: "a labelled vertex",
            writes: &["g.addV('airport')"],
            read: "g.V().hasLabel('airport').count()",
            answers: vec![graphson_count(1)],
        },
        WriteCase {
            // `addV()` with no label writes the default one, so the label a later traversal
            // reads back is that default rather than nothing.
            case: "a vertex added with no label",
            writes: &["g.addV()"],
            read: "g.V().label()",
            answers: vec![Value::from(DEFAULT_VERTEX_LABEL)],
        },
        WriteCase {
            case: "a text property",
            writes: &["g.addV('airport').property('code','JFK')"],
            read: "g.V().has('code','JFK').values('code')",
            answers: vec![Value::from("JFK")],
        },
        WriteCase {
            case: "a whole-number property",
            writes: &["g.addV('airport').property('runways',4)"],
            read: "g.V().values('runways')",
            answers: vec![graphson_int(4)],
        },
        WriteCase {
            case: "a fractional property",
            writes: &["g.addV('airport').property('ratio',1.5)"],
            read: "g.V().values('ratio')",
            answers: vec![json!({ "@type": "g:Double", "@value": 1.5 })],
        },
        WriteCase {
            case: "a boolean property",
            writes: &["g.addV('airport').property('active',true)"],
            read: "g.V().values('active')",
            answers: vec![Value::Bool(true)],
        },
        WriteCase {
            case: "several vertices written by several traversals",
            writes: &[
                "g.addV('airport')",
                "g.addV('airport')",
                "g.addV('continent')",
            ],
            read: "g.V().count()",
            answers: vec![graphson_count(3)],
        },
        WriteCase {
            // The property is written by a LATER traversal onto the vertex an earlier one
            // added, so the read proves the two traversals reached the same stored element.
            case: "a property written onto an element already stored",
            writes: &[
                "g.addV('airport')",
                "g.V().hasLabel('airport').property('code','SEA')",
            ],
            read: "g.V().values('code')",
            answers: vec![Value::from("SEA")],
        },
        WriteCase {
            case: "a vertex dropped by a later traversal",
            writes: &["g.addV('airport')", "g.V().hasLabel('airport').drop()"],
            read: "g.V().count()",
            answers: vec![graphson_count(0)],
        },
        WriteCase {
            // A terminal action asks the finished traversal for nothing, so the traversal
            // answers no result — and its write is committed all the same.
            case: "a write driven to exhaustion by a terminal action",
            writes: &["g.addV('airport').iterate()"],
            read: "g.V().count()",
            answers: vec![graphson_count(1)],
        },
        WriteCase {
            // A write that reaches no element writes nothing: there is no element to write
            // on, which is not a failure and not a vertex either.
            case: "a write that reaches no element",
            writes: &["g.V().hasLabel('airport').property('code','SEA')"],
            read: "g.V().count()",
            answers: vec![graphson_count(0)],
        },
    ]
}

#[tokio::test]
async fn a_write_traversal_is_committed_whatever_form_it_takes() {
    for WriteCase {
        case,
        writes,
        read,
        answers,
    } in write_cases()
    {
        let Emulator { router, .. } = emulator();
        for write in writes {
            let written = execute_gremlin(&router, write).await;
            assert_eq!(
                written.status, 200,
                "case {case:?}: the write {write:?} must be evaluated, got {} with body {:?}",
                written.status, written.body
            );
        }

        let answered = execute_gremlin(&router, read).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the read {read:?} must be answered, got {} with body {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            gremlin_data(&answered),
            answers,
            "case {case:?}: {read:?} must answer what the writes stored, got {:?}",
            answered.body["result"]
        );
    }
}

/// The traversals the registry suite submits, differing along what each one does: one that
/// writes, one that matches nothing, one that counts and one that reads what the write
/// stored.
const SUBMITTED: [&str; 4] = [
    "g.addV('airport')",
    "g.V().hasLabel('continent').count()",
    "g.V().count()",
    "g.V().hasLabel('airport').label()",
];

/// A traversal this engine reads but does not evaluate, which is answered as not
/// implemented naming the step rather than with a result nothing computed.
const NOT_EVALUATED: &str = "g.V().subgraph('s')";

#[tokio::test]
async fn each_answered_traversal_is_recorded_under_the_id_the_answer_reports() {
    let Emulator { router, engine } = emulator();
    let state = engine.state::<ComAmazonawsNeptunedataAmazonneptunedataplaneState>();

    let mut reported: Vec<String> = Vec::new();
    for traversal in SUBMITTED {
        let answered = execute_gremlin(&router, traversal).await;
        assert_eq!(
            answered.status, 200,
            "case {traversal:?}: the traversal must be evaluated, got {} with body {:?}",
            answered.status, answered.body
        );
        let id = answered.body["requestId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !id.is_empty(),
            "case {traversal:?}: the answer must report the id the query was recorded under, \
             got {:?}",
            answered.body
        );
        let status = query_status(&router, &id).await;
        assert_eq!(
            (
                status.status,
                status.body["queryId"].as_str(),
                status.body["queryString"].as_str()
            ),
            (200, Some(id.as_str()), Some(traversal)),
            "case {traversal:?}: the status family must answer for that id with the query \
             that ran under it, got {} with body {:?}",
            status.status,
            status.body
        );
        reported.push(id);
    }

    let mut distinct = reported.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        reported.len(),
        "each answered traversal must be recorded under an id of its own, got {reported:?}"
    );
    assert_eq!(
        state.lock().gremlin_queries.len(),
        SUBMITTED.len(),
        "the registry must hold one record per traversal the engine evaluated, and it holds \
         {} for {} traversals",
        state.lock().gremlin_queries.len(),
        SUBMITTED.len()
    );

    // A traversal nothing evaluated is a traversal the engine never ran, so it is recorded
    // nowhere and the registry is the same size afterwards.
    let refused = execute_gremlin(&router, NOT_EVALUATED).await;
    assert_eq!(
        refused.status, 501,
        "case {NOT_EVALUATED:?}: a step this engine does not evaluate must be answered as \
         not implemented, got {} with body {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        state.lock().gremlin_queries.len(),
        SUBMITTED.len(),
        "a traversal the engine did not evaluate must not be recorded, and the registry now \
         holds {}",
        state.lock().gremlin_queries.len()
    );
}

/// How many writers the concurrency suite runs at once.
const WRITERS: i64 = 8;

#[tokio::test]
async fn concurrent_write_traversals_are_every_one_committed() {
    let Emulator { router, .. } = emulator();
    let router = Arc::new(router);

    // Each writer adds one vertex carrying its own index. The store's lock is taken for a
    // whole traversal, so the writes are applied one at a time and the graph holds every
    // one of them afterwards.
    let writers = (0..WRITERS).map(|index| {
        let router = Arc::clone(&router);
        tokio::spawn(async move {
            let answered =
                execute_gremlin(&router, &format!("g.addV('writer').property('index',{index})"))
                    .await;
            (index, answered.status)
        })
    });
    for writer in writers.collect::<Vec<_>>() {
        let (index, status) = writer.await.expect("a writer task runs to completion");
        assert_eq!(
            status, 200,
            "case writer {index}: every concurrent write traversal must be evaluated, got \
             {status}"
        );
    }

    let counted = execute_gremlin(&router, "g.V().hasLabel('writer').count()").await;
    assert_eq!(
        gremlin_data(&counted),
        vec![graphson_count(WRITERS)],
        "every concurrent write must be counted by a later traversal, got {:?}",
        counted.body["result"]
    );

    // The order the writers ran in is not fixed, so the VALUES they wrote are compared as a
    // set: each index is stored exactly once.
    let read = execute_gremlin(&router, "g.V().hasLabel('writer').values('index')").await;
    let mut written = gremlin_data(&read);
    written.sort_by_key(|value| value["@value"].as_i64().unwrap_or_default());
    let expected: Vec<Value> = (0..WRITERS).map(graphson_int).collect();
    assert_eq!(
        written, expected,
        "every concurrent write must be readable afterwards, got {:?}",
        read.body["result"]
    );
}
