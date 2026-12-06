// SPDX-License-Identifier: CC0-1.0

//! What `PutTraceSegments` REFUSES per document, how it words each refusal, and
//! what the trace it accepts into is bounded by — end to end over the wire (the
//! `Xray` harness in [`super::xray_wire`]).
//!
//! The rules under test:
//!
//! * every submitted document is judged ON ITS OWN: one that breaks a rule is
//!   answered with exactly one `UnprocessedTraceSegment`, keyed under the `id`
//!   the document carried exactly as submitted, while every other document of
//!   the same batch lands and the call still answers 200. A document the service
//!   could not read as an ENTITY at all carries no `Id`.
//! * a member the operation documents as required is `Missing<Member>` when the
//!   document omits it — `end_time` included, because the documentation says to
//!   "specify either an end_time or in_progress", so a document declaring
//!   neither closed the segment nowhere — and `Invalid<Member>` when it is
//!   present but not of the form that member documents: `id` is "a 64-bit
//!   identifier for the segment … in 16 hexadecimal digits" and `trace_id` is
//!   `1-<8 hex>-<24 hex>`.
//! * the `Message` beside the code restates it after the fixed text of the
//!   rejection's CLASS: readable JSON that is no segment or subsegment object is
//!   no ENTITY at all and is worded as one, while every document the service read
//!   as a segment — bytes that are no JSON document, a member at fault, a trace
//!   with no room — is worded as a rejected SEGMENT.
//! * nothing is stored for a refused document, and the repaired twin of one is
//!   accepted afterwards.
//! * a trace's segment budget counts the documents a CLIENT submitted, never the
//!   downstream nodes this service infers from them, so a batch of legal
//!   documents each recording many calls out is accepted whole.
//! * an edge of a trace graph follows a stored `parent_id` to whichever entity
//!   it names — a segment, a submitted subsegment document, or a subsegment
//!   carried INSIDE one of those — and stands between the service that reported
//!   that entity and the service whose segment named it.
//!
//! Each rule is checked over a table whose rows differ along what it generalises
//! over: which member is at fault and in which way, where the refused document
//! sits in the batch, how many documents and calls out one trace takes in, and
//! where the entity a later segment is parented on was recorded.
//!
//! The refusal `GetTraceGraph` answers a `NextToken` with — it serves no paging,
//! so any token is refused with one fixed sentence — is checked in
//! [`super::trace_graph`], beside the rest of that read's contract.

use serde_json::{json, Value};

use service_com_amazonaws_xray_awsxray::state::{
    INVALID_ENTITY_MESSAGE_PREFIX, INVALID_SEGMENT_MESSAGE_PREFIX, MAX_SEGMENTS_PER_TRACE,
    SEGMENT_ERROR_PARSE,
};

use super::xray_wire::{array, root_document, trace_id, Answer, Xray};

/// The instants every document below carries: an interval in the past, read from
/// no clock, so what a case asserts follows from the documents alone.
const STARTED: f64 = 1_700_000_100.0;
const ENDED: f64 = 1_700_000_101.0;

/// One complete segment document — the template every defective row below is
/// built from by removing or spoiling exactly one member.
///
/// The harness's own builder ([`root_document`]) writes the document, so this
/// suite holds no second template of one; a row that must carry NEITHER
/// `end_time` nor `in_progress` removes the member from this complete document,
/// which is the one defect it is about.
fn complete(trace: &str, id: &str, name: &str) -> Value {
    root_document(id, trace, name, STARTED, Some(ENDED))
}

/// One inline subsegment of a segment document, optionally a call OUT.
fn inline(id: &str, name: &str, namespace: Option<&str>) -> Value {
    let mut entity = json!({
        "id": id,
        "name": name,
        "start_time": STARTED + 0.1,
        "end_time": ENDED - 0.1,
    });
    if let Some(namespace) = namespace {
        entity["namespace"] = json!(namespace);
    }
    entity
}

/// The `UnprocessedTraceSegment` entries of one answer.
fn unprocessed(answer: &Answer) -> &[Value] {
    array(&answer.body, "UnprocessedTraceSegments")
}

/// One entry, as a row compares it: `Id`, `ErrorCode`, `Message`.
fn entry(value: &Value) -> (Option<&str>, Option<&str>, Option<&str>) {
    (
        value.get("Id").and_then(Value::as_str),
        value.get("ErrorCode").and_then(Value::as_str),
        value.get("Message").and_then(Value::as_str),
    )
}

/// The `Message` X-Ray states beside `code`: the fixed text of the rejection's
/// class, then the code restated.
fn message_for(prefix: &str, code: &str) -> String {
    format!("{prefix}{code}")
}

/// Whether the store holds the trace `trace`, read back through
/// `BatchGetTraces`.
async fn holds(xray: &Xray, trace: &str) -> bool {
    let ids = vec![trace.to_string()];
    let read = xray.batch_get(&ids, None).await;
    assert_eq!(
        read.status, 200,
        "reading {trace:?} back must succeed, got {read:?}"
    );
    !array(&read.body, "Traces").is_empty()
}

// =============================================================================
// 1. One entry per defective document, keyed by the id it submitted
// =============================================================================

/// One defective document: how it is defective, the document, the `ErrorCode`
/// due for it, and the `Id` the entry is keyed under (`None` when the document
/// named no entity to key it by).
struct Defect {
    case: &'static str,
    document: String,
    code: &'static str,
    id: Option<String>,
    /// The fixed text of the class the rejection belongs to.
    prefix: &'static str,
}

/// The first of the traces the rows below name; each row takes the next one.
const FIRST_DEFECTIVE_TRACE: u32 = 401;

/// One row's edit: how it spoils the complete document.
type Spoil = fn(&mut Value);

/// The rows: one per member rule, each defective in exactly ONE way, plus the
/// documents that are no entity at all. The members and their documented forms
/// are the ones the operation's own documentation lists as required
/// (`smithy_query(query="doc",shape="com.amazonaws.xray#PutTraceSegments")`).
fn defects() -> Vec<Defect> {
    // Each row starts from the same complete document under a trace and a
    // segment id of its own, and breaks exactly one rule.
    let spoil: Vec<(&'static str, &'static str, Spoil)> = vec![
        ("start_time removed", "MissingStartTime", |document| {
            remove(document, "start_time");
        }),
        (
            "end_time removed, nothing says in progress",
            "MissingEndTime",
            |document| {
                remove(document, "end_time");
            },
        ),
        (
            "end_time null, nothing says in progress",
            "MissingEndTime",
            |document| {
                document["end_time"] = Value::Null;
            },
        ),
        ("name removed", "MissingName", |document| {
            remove(document, "name");
        }),
        ("trace_id removed", "MissingTraceId", |document| {
            remove(document, "trace_id");
        }),
        // The `id` form: shorter than 16 digits, longer, one carrying a
        // character that is no hexadecimal digit, and none at all — each keyed
        // under the malformed value exactly as submitted.
        ("an id truncated to five hex digits", "InvalidId", |document| {
            document["id"] = json!("9ab01");
        }),
        ("an id of seventeen hex digits", "InvalidId", |document| {
            document["id"] = json!("9ab0123456789abcd");
        }),
        (
            "an id carrying a character that is no hex digit",
            "InvalidId",
            |document| {
                document["id"] = json!("9ab0123456789abz");
            },
        ),
        ("an id that is the empty string", "InvalidId", |document| {
            document["id"] = json!("");
        }),
        (
            "a trace_id that is not of the documented form",
            "InvalidTraceId",
            |document| {
                document["trace_id"] = json!("not-a-trace-id");
            },
        ),
    ];

    let mut rows: Vec<Defect> = Vec::new();
    for (index, (case, code, edit)) in spoil.into_iter().enumerate() {
        let trace = trace_id(FIRST_DEFECTIVE_TRACE + u32::try_from(index).expect("the index fits"));
        let mut document = complete(&trace, &format!("9ab000000000{index:04x}"), "svc");
        edit(&mut document);
        let keyed = document
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string);
        rows.push(Defect {
            case,
            document: document.to_string(),
            code,
            id: keyed,
            prefix: INVALID_SEGMENT_MESSAGE_PREFIX,
        });
    }

    // Documents that are no ENTITY at all: these carry no `Id`, and their
    // `Message` is worded by whether the service could read the document as
    // JSON — readable JSON that is no entity object is worded as an invalid
    // entity, bytes that are no JSON document as an invalid segment.
    for (case, document, prefix) in [
        ("a JSON array", "[]".to_string(), INVALID_ENTITY_MESSAGE_PREFIX),
        (
            "a JSON array of entities",
            json!([{"id": "9ab000000000ffff"}]).to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        ("a JSON scalar", "42".to_string(), INVALID_ENTITY_MESSAGE_PREFIX),
        (
            "a JSON string",
            "\"segment\"".to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        (
            "text that is not JSON",
            "{\"trace_id\": ".to_string(),
            INVALID_SEGMENT_MESSAGE_PREFIX,
        ),
    ] {
        rows.push(Defect {
            case,
            document,
            code: SEGMENT_ERROR_PARSE,
            id: None,
            prefix,
        });
    }
    rows
}

/// Remove `member` from a document a row is spoiling.
fn remove(document: &mut Value, member: &str) {
    document
        .as_object_mut()
        .expect("a segment document is a JSON object")
        .remove(member);
}

#[tokio::test]
async fn every_defective_document_is_answered_for_with_its_own_code_and_id() {
    let xray = Xray::new();
    let rows = defects();

    // The whole batch at once: each document is judged on its own, so the batch
    // of nothing but defective documents must answer one entry for each.
    let documents: Vec<String> = rows.iter().map(|row| row.document.clone()).collect();
    let put = xray.put_segments(&documents).await;
    assert_eq!(
        put.status, 200,
        "a batch of defective documents must still answer 200, got {put:?}"
    );
    let answered = unprocessed(&put);
    assert_eq!(
        answered.len(),
        rows.len(),
        "each of the {} defective documents needs its own entry, got {answered:?}",
        rows.len()
    );
    for (row, got) in rows.iter().zip(answered) {
        let (id, code, message) = entry(got);
        let expected = message_for(row.prefix, row.code);
        assert_eq!(
            (id, code),
            (row.id.as_deref(), Some(row.code)),
            "case {:?}: expected Id {:?} with ErrorCode {:?}, got {got:?}",
            row.case,
            row.id,
            row.code
        );
        assert_eq!(
            message,
            Some(expected.as_str()),
            "case {:?}: expected the Message {expected:?}, got {got:?}",
            row.case
        );
    }

    // Nothing was stored for any of them: the traces they named hold nothing.
    let last = FIRST_DEFECTIVE_TRACE + 9;
    for trace in (FIRST_DEFECTIVE_TRACE..=last).map(trace_id) {
        assert!(
            !holds(&xray, &trace).await,
            "a refused document must store nothing, yet {trace:?} is held"
        );
    }
}

#[tokio::test]
async fn the_repaired_twin_of_a_refused_document_is_accepted() {
    let xray = Xray::new();

    // The rows differ in which rule the twin repairs: the segment that closed,
    // the one that declared itself open instead, and the ids put back in their
    // documented form. Each is the same document as a row above with the one
    // defect undone.
    let trace = trace_id(421);
    let rows: Vec<(&str, Value)> = vec![
        (
            "a closed segment",
            complete(&trace, "9ab0000000000001", "svc"),
        ),
        ("an open segment that says so", {
            let mut document = complete(&trace, "9ab0000000000002", "svc");
            document
                .as_object_mut()
                .expect("an object")
                .remove("end_time");
            document["in_progress"] = json!(true);
            document
        }),
        ("an id in upper-case hex digits", {
            complete(&trace, "9AB0000000000003", "svc")
        }),
    ];

    for (case, document) in rows {
        let put = xray.put_segments(&[document.to_string()]).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: the document must be accepted, got {put:?}"
        );
        assert!(
            unprocessed(&put).is_empty(),
            "case {case:?}: a well-formed document must be accepted whole, got {:?}",
            unprocessed(&put)
        );
    }
    assert!(
        holds(&xray, &trace).await,
        "the accepted documents must be readable under {trace:?}"
    );
}

// =============================================================================
// 2. A refusal stays attributed to its own document amid accepted ones
// =============================================================================

#[tokio::test]
async fn refusals_stay_attributed_amid_the_documents_that_landed() {
    let xray = Xray::new();

    // Three complete documents, each under its own trace, interleaved with three
    // defective ones: the rows differ in WHERE in the batch a refusal sits —
    // first, in the middle, last — and in what is wrong with it.
    let accepted: Vec<String> = (431_u32..=433).map(trace_id).collect();
    let open_ended_trace = trace_id(441);
    let open_ended_id = "9ab000000000ab01";
    let mut open_ended = complete(&open_ended_trace, open_ended_id, "open");
    open_ended
        .as_object_mut()
        .expect("an object")
        .remove("end_time");
    let id_less_trace = trace_id(442);
    let mut id_less = complete(&id_less_trace, "9ab000000000ab02", "nameless");
    id_less.as_object_mut().expect("an object").remove("id");

    let documents = vec![
        open_ended.to_string(),
        complete(&accepted[0], "9ab0000000000011", "svc-a").to_string(),
        "[]".to_string(),
        complete(&accepted[1], "9ab0000000000012", "svc-b").to_string(),
        complete(&accepted[2], "9ab0000000000013", "svc-c").to_string(),
        id_less.to_string(),
    ];
    let put = xray.put_segments(&documents).await;
    assert_eq!(
        put.status, 200,
        "an interleaved batch must still answer 200, got {put:?}"
    );

    let answered: Vec<(Option<&str>, Option<&str>, Option<&str>)> =
        unprocessed(&put).iter().map(entry).collect();
    let expected: Vec<(Option<&str>, Option<&str>, Option<&str>)> = vec![
        (
            Some(open_ended_id),
            Some("MissingEndTime"),
            Some("Invalid segment. ErrorCode: MissingEndTime"),
        ),
        (
            None,
            Some("ParseError"),
            Some("Invalid entity. ErrorCode: ParseError"),
        ),
        (
            None,
            Some("MissingId"),
            Some("Invalid segment. ErrorCode: MissingId"),
        ),
    ];
    assert_eq!(
        answered, expected,
        "exactly the three refused documents need entries, got {answered:?}"
    );

    // No accepted document's id is among them, each accepted trace is readable,
    // and neither refused one is.
    for accepted_id in ["9ab0000000000011", "9ab0000000000012", "9ab0000000000013"] {
        assert!(
            !answered
                .iter()
                .any(|(id, _, _)| *id == Some(accepted_id)),
            "the accepted id {accepted_id:?} must not be reported as unprocessed, got {answered:?}"
        );
    }
    for trace in &accepted {
        assert!(
            holds(&xray, trace).await,
            "the accepted trace {trace:?} must be readable"
        );
    }
    for trace in [&open_ended_trace, &id_less_trace] {
        assert!(
            !holds(&xray, trace).await,
            "nothing may be stored for the refused document under {trace:?}"
        );
    }
}

// =============================================================================
// 3. A trace's budget counts what the caller submitted
// =============================================================================

/// How many calls out each document of the case below records. Chosen so that
/// the nodes this service infers for them — one per call — take the trace far
/// past the cap its SUBMITTED documents are held to, while the documents
/// themselves stay a handful.
const CALLS_PER_DOCUMENT: usize = 400;

/// How many documents share the one trace.
const DOCUMENTS: usize = 3;

#[tokio::test]
async fn a_batch_recording_more_calls_than_the_segment_cap_is_accepted_whole() {
    let xray = Xray::new();
    let trace = trace_id(451);

    let mut documents: Vec<String> = Vec::new();
    for service in 0..DOCUMENTS {
        let mut document = complete(&trace, &format!("9ab00000000100{service:02x}"), &format!("svc-{service}"));
        document["subsegments"] = Value::Array(
            (0..CALLS_PER_DOCUMENT)
                .map(|call| {
                    inline(
                        &format!("9ab{service:01x}{call:012x}"),
                        &format!("svc-{service}-host-{call:03}"),
                        Some("remote"),
                    )
                })
                .collect(),
        );
        documents.push(document.to_string());
    }
    // The nodes this service infers from the batch outnumber the cap on what one
    // trace may hold of the caller's own documents.
    const { assert!(DOCUMENTS * CALLS_PER_DOCUMENT > MAX_SEGMENTS_PER_TRACE) };

    let put = xray.put_segments(&documents).await;
    assert_eq!(put.status, 200, "the batch must answer 200, got {put:?}");
    assert_eq!(
        unprocessed(&put),
        &[] as &[Value],
        "all {DOCUMENTS} documents must be accepted, got {:?}",
        unprocessed(&put)
    );

    // And one more document of the same trace is still accepted: the budget is
    // what the caller submitted, not what the service derived from it.
    let one_more = complete(&trace, "9ab0000000019999", "svc-late");
    let again = xray.put_segments(&[one_more.to_string()]).await;
    assert_eq!(again.status, 200, "the later document must answer 200, got {again:?}");
    assert_eq!(
        unprocessed(&again),
        &[] as &[Value],
        "a further submitted document must still be accepted, got {:?}",
        unprocessed(&again)
    );

    // Every service of the batch is a node of the trace graph, once each: the
    // services that reported, their clients, and one downstream node per call
    // out they recorded.
    let graph = xray
        .call("/TraceGraph", &json!({"TraceIds": [&trace]}))
        .await;
    assert_eq!(graph.status, 200, "the graph must be readable, got {graph:?}");
    let services = array(&graph.body, "Services");
    let mut references: Vec<i64> = services
        .iter()
        .map(|service| service["ReferenceId"].as_i64().unwrap_or(-1))
        .collect();
    let distinct = references.len();
    references.sort_unstable();
    references.dedup();
    assert_eq!(
        references.len(),
        distinct,
        "each node needs its own ReferenceId, got {distinct} nodes and {} distinct ids",
        references.len()
    );
    // One node per reported service and per client of a root service, plus the
    // 4th document's own service and client, plus one per distinct call out.
    let expected = 2 * (DOCUMENTS + 1) + DOCUMENTS * CALLS_PER_DOCUMENT;
    assert_eq!(
        services.len(),
        expected,
        "expected {expected} nodes in one read, got {}",
        services.len()
    );
}

// =============================================================================
// 4. An edge follows a parent_id to the entity it names, wherever it is
//    recorded
// =============================================================================

/// One case: where the entity the callee is parented on was recorded, the
/// documents the caller submits, and the id the callee names as its parent.
struct Parenting {
    case: &'static str,
    trace: String,
    caller_documents: Vec<String>,
    parent: &'static str,
}

fn parenting_cases() -> Vec<Parenting> {
    let trace = trace_id(461);
    let mut root = complete(&trace, "9ab0000000000101", "caller");
    root["subsegments"] = json!([inline("9ab0000000000102", "outbound-call", None)]);
    let inline_case = Parenting {
        case: "a subsegment carried inline in the caller's segment",
        trace,
        caller_documents: vec![root.to_string()],
        parent: "9ab0000000000102",
    };

    let trace = trace_id(462);
    let mut root = complete(&trace, "9ab0000000000201", "caller");
    let mut outer = inline("9ab0000000000202", "handler", None);
    outer["subsegments"] = json!([inline("9ab0000000000203", "outbound-call", None)]);
    root["subsegments"] = json!([outer]);
    let nested_case = Parenting {
        case: "a subsegment nested two levels inside the caller's segment",
        trace,
        caller_documents: vec![root.to_string()],
        parent: "9ab0000000000203",
    };

    let trace = trace_id(463);
    let root = complete(&trace, "9ab0000000000301", "caller");
    let mut submitted = complete(&trace, "9ab0000000000302", "handler");
    submitted["type"] = json!("subsegment");
    submitted["parent_id"] = json!("9ab0000000000301");
    submitted["subsegments"] = json!([inline("9ab0000000000303", "outbound-call", None)]);
    let document_case = Parenting {
        case: "a subsegment carried inside a subsegment document of the caller",
        trace,
        caller_documents: vec![root.to_string(), submitted.to_string()],
        parent: "9ab0000000000303",
    };

    vec![inline_case, nested_case, document_case]
}

/// The node of `name` in an answered graph.
fn node<'a>(answer: &'a Answer, name: &str) -> Option<&'a Value> {
    array(&answer.body, "Services").iter().find(|service| {
        service["Name"].as_str() == Some(name) && service["Type"].as_str() != Some("client")
    })
}

#[tokio::test]
async fn a_segment_parented_on_a_subsegment_becomes_an_edge_of_its_callers_node() {
    for case in parenting_cases() {
        let label = case.case;
        let xray = Xray::new();
        let put = xray.put_segments(&case.caller_documents).await;
        assert_eq!(
            (put.status, unprocessed(&put).len()),
            (200, 0),
            "case {label:?}: the caller's documents must be accepted, got {put:?}"
        );

        // Before the callee reported, the caller is the one node and it points
        // at nothing: the subsegment it recorded declared no namespace, so it
        // names no downstream service of its own.
        let first = xray
            .call("/TraceGraph", &json!({"TraceIds": [&case.trace]}))
            .await;
        assert_eq!(
            first.status, 200,
            "case {label:?}: the first graph read must succeed, got {first:?}"
        );
        let caller = node(&first, "caller")
            .unwrap_or_else(|| panic!("case {label:?}: the caller must be a node, got {first:?}"));
        assert_eq!(
            array(caller, "Edges"),
            &[] as &[Value],
            "case {label:?}: the caller points at nothing yet, got {caller:?}"
        );

        // The callee now reports a segment of its own, parented on the entity the
        // caller recorded.
        let mut callee = complete(&case.trace, "9ab0000000000999", "callee");
        callee["parent_id"] = json!(case.parent);
        let put = xray.put_segments(&[callee.to_string()]).await;
        assert_eq!(
            (put.status, unprocessed(&put).len()),
            (200, 0),
            "case {label:?}: the callee's document must be accepted, got {put:?}"
        );

        let second = xray
            .call("/TraceGraph", &json!({"TraceIds": [&case.trace]}))
            .await;
        assert_eq!(
            second.status, 200,
            "case {label:?}: the second graph read must succeed, got {second:?}"
        );
        let caller = node(&second, "caller")
            .unwrap_or_else(|| panic!("case {label:?}: the caller must be a node, got {second:?}"));
        let callee = node(&second, "callee")
            .unwrap_or_else(|| panic!("case {label:?}: the callee must be a node, got {second:?}"));
        assert_eq!(
            caller["Root"].as_bool(),
            Some(true),
            "case {label:?}: the caller is the root service, got {caller:?}"
        );
        assert_ne!(
            callee["Root"].as_bool(),
            Some(true),
            "case {label:?}: the callee was reached by the caller, so it is no root, got {callee:?}"
        );
        let edges: Vec<i64> = array(caller, "Edges")
            .iter()
            .map(|edge| edge["ReferenceId"].as_i64().unwrap_or(-1))
            .collect();
        assert_eq!(
            edges,
            vec![callee["ReferenceId"].as_i64().unwrap_or(-1)],
            "case {label:?}: the caller's edges must point at exactly the callee node {:?}, got \
             {edges:?}",
            callee["ReferenceId"]
        );
    }
}
