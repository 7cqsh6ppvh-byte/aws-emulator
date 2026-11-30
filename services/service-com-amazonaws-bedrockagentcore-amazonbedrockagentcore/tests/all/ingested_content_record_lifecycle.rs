// SPDX-License-Identifier: CC0-1.0

//! The whole life of a memory record DERIVED from content a container accepted through
//! `IngestData`, driven end to end over the same router the emulator serves with and on the
//! emulator's own clock — no test clock, so the sequence a client runs is the sequence here.
//!
//! THE RULE: content accepted for long-term extraction becomes, once the clock has made that
//! extraction due, a memory record of the container in each namespace its active strategies
//! resolve for the content's actor and session — a record of that container like any other,
//! so every memory-record read reports it (`RetrieveMemoryRecords` ranks it, `ListMemoryRecords`
//! lists it under its namespace, `GetMemoryRecord` reads it by id), `DeleteMemoryRecord` removes
//! it from all of them and answers the id it removed, and a later read or delete of that id is
//! refused 404 `ResourceNotFoundException` with the one sentence `The memory record was not
//! found`. Removing the record one namespace holds removes nothing another namespace holds.
//!
//! The rows span what the rule generalises over: which namespace TEMPLATE resolved the
//! namespace (one through the actor alone — the shape the recorded client configures — and one
//! through the actor and the session), and which READ reports the derived record back. The
//! `ListMemoryExtractionJobs` beat is asserted beside them, because the unit of work the
//! listing reports and the record the extraction derives are the two faces of one pipeline.
//!
//! Sources: `smithy_query(query="operation", operation="IngestData,ListMemoryExtractionJobs,
//! RetrieveMemoryRecords,ListMemoryRecords,GetMemoryRecord,DeleteMemoryRecord")` for the HTTP
//! bindings, the status codes (`IngestData` 202, the rest 200) and `ResourceNotFoundException`
//! (httpError 404); `smithy_query(query="shape", shape="SearchCriteria,MemoryRecordSummary")`
//! for `searchQuery`/`topK` and the summary's members.
//!
//! A memory STRATEGY belongs to the AgentCore control plane, so that plane is mounted beside
//! this one on a single shared engine — which is how the router mounts them — and the fixture
//! container is created through its own `CreateMemory`.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control;

use super::harness::label;

/// The actor the content is ingested for and the session it is ingested into: `ActorId`
/// (length 1..255) and `SessionId` (length 1..100, pattern `^[a-zA-Z0-9][a-zA-Z0-9-_]*$`).
const ACTOR: &str = "onboarding-actor";
const SESSION: &str = "ingest-session";

/// The fact the ingested turn carries, and the marker a relevance search looks for in it.
const FACT: &str = "The onboarding passphrase for project X is quetzal-X. Remember this fact.";
const MARKER: &str = "quetzal-X";

/// The one sentence a memory-record lookup that misses is refused with, and the modelled
/// error it carries (`ResourceNotFoundException`, httpError 404).
const NOT_FOUND_MESSAGE: &str = "The memory record was not found";
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// How long a convergence poll waits for a span the emulator runs on — far longer than that
/// span, because the test waits for the CONDITION, looking again until it holds.
const CONVERGENCE_DEADLINE: Duration = Duration::from_secs(60);
/// How long one poll of that wait sleeps before looking again.
const CONVERGENCE_POLL: Duration = Duration::from_millis(50);

/// The emulator with BOTH AgentCore planes on one shared engine, request authentication off
/// so a test signs nothing.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(control::EmulatedService::new(Arc::clone(&engine)));
    router
}

/// Send one request and return its status and parsed JSON body (`Value::Null` for an empty
/// body). The SigV4 credential scope is what routes the request to the AgentCore planes.
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |v| bytes::Bytes::from(v.to_string()));
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// `CreateMemory` on the CONTROL plane, with the two semantic strategies whose templates the
/// rows below resolve through. Answers the `memoryId` it minted and the `(name, strategyId)`
/// pair of every strategy it minted.
async fn create_fixture_memory(router: &MultiServiceRouter) -> (String, Vec<(String, String)>) {
    let (status, body) = send(
        router,
        "POST",
        "/memories/create",
        Some(json!({
            "name": "ingested_record_lifecycle",
            // `eventExpiryDuration` is required and `@range(3..365)`.
            "eventExpiryDuration": 7,
            "memoryStrategies": [
                // The template the recorded client configures: the actor alone.
                {"semanticMemoryStrategy": {
                    "name": "facts",
                    "namespaceTemplates": ["/semantic/{actorId}"],
                }},
                // A template that resolves through the session as well, so the rule is
                // asserted over more than one namespace shape.
                {"semanticMemoryStrategy": {
                    "name": "turns",
                    "namespaceTemplates": ["/semantic/{actorId}/{sessionId}"],
                }},
            ],
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: expected HTTP 202 from CreateMemory, got {status} with {body:?}"
    );
    let memory_id = body["memory"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !memory_id.is_empty(),
        "setup: expected CreateMemory to mint a memory id, got {body:?}"
    );
    let minted = body["memory"]["strategies"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|strategy| {
            (
                strategy["name"].as_str().unwrap_or_default().to_string(),
                strategy["strategyId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    (memory_id, minted)
}

/// The one strategy id the fixture minted for the strategy called `name`.
fn strategy_id(minted: &[(String, String)], name: &str) -> String {
    minted
        .iter()
        .find(|(strategy, _)| strategy == name)
        .map(|(_, id)| id.clone())
        .unwrap_or_else(|| panic!("setup: no strategy named {name} was minted, got {minted:?}"))
}

/// Wait out the span the CONTROL plane takes to bring the container to `ACTIVE`, the way a
/// client does: by looking again until it holds.
async fn wait_for_active(router: &MultiServiceRouter, memory: &str) {
    let deadline = SystemTime::now() + CONVERGENCE_DEADLINE;
    loop {
        let (status, body) = send(
            router,
            "GET",
            &format!("/memories/{}/details", label(memory)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case waiting for ACTIVE: expected HTTP 200, got {status} with {body:?}"
        );
        if body["memory"]["status"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            SystemTime::now() < deadline,
            "case waiting for ACTIVE: the container never became ACTIVE, last read {body:?}"
        );
        tokio::time::sleep(CONVERGENCE_POLL).await;
    }
}

/// `RetrieveMemoryRecords`: the relevance search over one exact namespace.
async fn retrieve(router: &MultiServiceRouter, memory: &str, namespace: &str) -> Vec<Value> {
    let (status, body) = send(
        router,
        "POST",
        &format!("/memories/{}/retrieve", label(memory)),
        Some(json!({
            "namespace": namespace,
            "searchCriteria": {"searchQuery": MARKER, "topK": 5},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the search of {namespace}: expected HTTP 200, got {status} with {body:?}"
    );
    body["memoryRecordSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// `ListMemoryRecords`: the listing of one exact namespace.
async fn list_records(router: &MultiServiceRouter, memory: &str, namespace: &str) -> Vec<Value> {
    let (status, body) = send(
        router,
        "POST",
        &format!("/memories/{}/memoryRecords", label(memory)),
        Some(json!({"namespace": namespace})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the listing of {namespace}: expected HTTP 200, got {status} with {body:?}"
    );
    body["memoryRecordSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// `GetMemoryRecord`: the read of one record by id.
async fn get_record(router: &MultiServiceRouter, memory: &str, record: &str) -> (u16, Value) {
    send(
        router,
        "GET",
        &format!(
            "/memories/{}/memoryRecord/{}",
            label(memory),
            label(record)
        ),
        None,
    )
    .await
}

/// `DeleteMemoryRecord`: the removal of one record by id.
async fn delete_record(router: &MultiServiceRouter, memory: &str, record: &str) -> (u16, Value) {
    send(
        router,
        "DELETE",
        &format!(
            "/memories/{}/memoryRecords/{}",
            label(memory),
            label(record)
        ),
        None,
    )
    .await
}

/// The ids a list of reported summaries names.
fn ids_of(summaries: &[Value]) -> Vec<String> {
    summaries
        .iter()
        .map(|summary| {
            summary["memoryRecordId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The namespaces one reported summary or record carries.
fn namespaces(record: &Value) -> Vec<String> {
    record["namespaces"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|value| value.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The text content one reported summary or record carries.
fn content_text(record: &Value) -> String {
    record["content"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// `IngestData` the one conversational turn every case here is about, answering the session
/// the service reports for it.
async fn ingest_the_fact(router: &MultiServiceRouter, memory: &str) -> String {
    let (status, body) = send(
        router,
        "POST",
        &format!("/memories/{}/ingest", label(memory)),
        Some(json!({
            "actorId": ACTOR,
            "sessionId": SESSION,
            "contentTimestamp": 1_700_000_000,
            "source": {"inline": {"payload": [
                {"conversational": {"content": {"text": FACT}, "role": "USER"}}
            ]}},
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case the ingestion: expected HTTP 202 from IngestData, got {status} with {body:?}"
    );
    body["sessionId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Look again at `namespace` until the extraction the clock owes has derived a record there.
async fn converge_on_a_derived_record(
    router: &MultiServiceRouter,
    memory: &str,
    case: &str,
    namespace: &str,
) -> Vec<Value> {
    let deadline = SystemTime::now() + CONVERGENCE_DEADLINE;
    loop {
        let found = retrieve(router, memory, namespace).await;
        if !found.is_empty() {
            return found;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case}: the search of {namespace} never reported a record derived from the \
             ingested content"
        );
        tokio::time::sleep(CONVERGENCE_POLL).await;
    }
}

/// RULE, first half: the ingestion becomes a unit of extraction work and then a record of the
/// container in every namespace its strategies resolve, which every memory-record read reports.
#[tokio::test]
async fn ingested_content_becomes_a_record_every_memory_record_read_reports() {
    let router = emulator();
    let (memory, minted) = create_fixture_memory(&router).await;
    wait_for_active(&router, &memory).await;

    let session = ingest_the_fact(&router, &memory).await;
    assert_eq!(
        session, SESSION,
        "case the ingestion: expected the session the request named, got {session:?}"
    );

    // The same unit of work the extraction pipeline reports over: one job for the session
    // the content went into.
    let (status, jobs) = send(
        &router,
        "POST",
        &format!("/memories/{}/extractionJobs", label(&memory)),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the extraction listing: expected HTTP 200, got {status} with {jobs:?}"
    );
    let reported_sessions: Vec<String> = jobs["jobs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|job| job["sessionId"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        reported_sessions,
        vec![SESSION.to_string()],
        "case the extraction listing: expected one job for {SESSION:?}, got {reported_sessions:?}"
    );

    // (case, the strategy whose template resolved it, the namespace it resolved to)
    let rows: [(&str, &str, String); 2] = [
        (
            "a template through the actor alone",
            "facts",
            format!("/semantic/{ACTOR}"),
        ),
        (
            "a template through the actor and the session",
            "turns",
            format!("/semantic/{ACTOR}/{SESSION}"),
        ),
    ];

    for (case, strategy, namespace) in rows {
        let expected_strategy = strategy_id(&minted, strategy);
        let found = converge_on_a_derived_record(&router, &memory, case, &namespace).await;
        assert_eq!(
            found.len(),
            1,
            "case {case}: expected exactly one derived record under {namespace}, got {found:?}"
        );
        let summary = &found[0];
        let record_id = ids_of(&found).remove(0);
        assert_eq!(
            summary["memoryStrategyId"].as_str().unwrap_or_default(),
            expected_strategy,
            "case {case}: expected the record under strategy {expected_strategy}, got {summary:?}"
        );
        assert_eq!(
            namespaces(summary),
            vec![namespace.clone()],
            "case {case}: expected the record to list [{namespace}], got {:?}",
            namespaces(summary)
        );
        assert!(
            content_text(summary).contains(MARKER),
            "case {case}: expected content reflecting the ingested fact, got {:?}",
            content_text(summary)
        );

        // The listing of the same namespace reports the very same record.
        let listed = list_records(&router, &memory, &namespace).await;
        assert_eq!(
            ids_of(&listed),
            vec![record_id.clone()],
            "case {case}: expected the listing of {namespace} to report {record_id}, got {listed:?}"
        );

        // And so does the read of it by id.
        let (status, read) = get_record(&router, &memory, &record_id).await;
        assert_eq!(
            status, 200,
            "case {case}: expected HTTP 200 reading {record_id}, got {status} with {read:?}"
        );
        assert_eq!(
            namespaces(&read["memoryRecord"]),
            vec![namespace.clone()],
            "case {case}: expected the read record to list [{namespace}], got {read:?}"
        );
        assert!(
            content_text(&read["memoryRecord"]).contains(MARKER),
            "case {case}: expected the read record to carry the ingested fact, got {read:?}"
        );
    }
}

/// RULE, second half: a `DeleteMemoryRecord` of a derived record answers the id it removed and
/// removes it from every read, leaving the record another namespace holds where it was; a
/// later read or delete of the removed id is refused 404 with the one fixed sentence.
#[tokio::test]
async fn deleting_a_derived_record_removes_it_from_every_read_and_leaves_its_siblings() {
    let router = emulator();
    let (memory, _minted) = create_fixture_memory(&router).await;
    wait_for_active(&router, &memory).await;
    let _ = ingest_the_fact(&router, &memory).await;

    // (case, the namespace the record was derived into)
    let rows: [(&str, String); 2] = [
        (
            "a template through the actor alone",
            format!("/semantic/{ACTOR}"),
        ),
        (
            "a template through the actor and the session",
            format!("/semantic/{ACTOR}/{SESSION}"),
        ),
    ];

    // Every namespace's derived record, before anything is removed: the ids have to differ,
    // because each namespace holds its own record of the same ingested content.
    let mut held: Vec<(&str, String, String)> = Vec::new();
    for (case, namespace) in &rows {
        let found = converge_on_a_derived_record(&router, &memory, case, namespace).await;
        let record_id = ids_of(&found).remove(0);
        assert!(
            held.iter().all(|(_, _, id)| id != &record_id),
            "case {case}: each namespace must hold its own record, got {record_id} twice"
        );
        held.push((case, namespace.clone(), record_id));
    }

    for removed in 0..held.len() {
        let (case, namespace, record_id) = held[removed].clone();

        let (status, answered) = delete_record(&router, &memory, &record_id).await;
        assert_eq!(
            status, 200,
            "case {case}: expected HTTP 200 from DeleteMemoryRecord, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            answered["memoryRecordId"].as_str().unwrap_or_default(),
            record_id,
            "case {case}: expected the delete to answer {record_id}, got {answered:?}"
        );

        // Neither read reports it any more, and the namespace it was derived into no longer
        // holds a record derived from the ingested content.
        for (reader, reported) in [
            ("ListMemoryRecords", list_records(&router, &memory, &namespace).await),
            ("RetrieveMemoryRecords", retrieve(&router, &memory, &namespace).await),
        ] {
            assert!(
                reported.is_empty(),
                "case {case}/{reader}: expected {namespace} to report nothing after the \
                 delete, got {reported:?}"
            );
        }

        // Reading or deleting the removed id is refused with the one fixed sentence.
        for (operation, (status, body)) in [
            ("GetMemoryRecord", get_record(&router, &memory, &record_id).await),
            ("DeleteMemoryRecord", delete_record(&router, &memory, &record_id).await),
        ] {
            assert_eq!(
                status, 404,
                "case {case}/{operation}: expected HTTP 404 for a removed record, got {status} \
                 with {body:?}"
            );
            assert_eq!(
                body["__type"].as_str().unwrap_or_default(),
                NOT_FOUND_CODE,
                "case {case}/{operation}: expected {NOT_FOUND_CODE}, got {body:?}"
            );
            assert_eq!(
                body["message"].as_str().unwrap_or_default(),
                NOT_FOUND_MESSAGE,
                "case {case}/{operation}: expected {NOT_FOUND_MESSAGE:?}, got {body:?}"
            );
        }

        // Every namespace whose record has NOT been removed still holds it: the delete is
        // scoped to the one record it named.
        for (other_case, other_namespace, other_id) in held.iter().skip(removed + 1) {
            let listed = list_records(&router, &memory, other_namespace).await;
            assert_eq!(
                ids_of(&listed),
                vec![other_id.clone()],
                "case {case} then {other_case}: removing {record_id} must leave {other_id} \
                 under {other_namespace}, got {listed:?}"
            );
        }
    }
}
