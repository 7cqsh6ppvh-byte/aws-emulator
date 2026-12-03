// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `BatchDeleteMemoryRecords`, the DELETE side of the AgentCore
//! Memory long-term record surface.
//!
//! The rules under test:
//!
//! * an entry addressing a record the container holds removes that record — a later
//!   `GetMemoryRecord` no longer reports it — and is reported under `successfulRecords`,
//!   while every record of the container no entry named stays;
//! * an entry addressing a record the container does NOT hold does not refuse the call:
//!   the batch answers 200, reports that entry under `failedRecords` with the
//!   `memoryRecordId` THAT ENTRY named and the 404 not-found condition, and removes every
//!   other entry's record — including when every entry is refused;
//! * an entry's `namespace` is read for IAM condition key authorization rather than as a
//!   lookup key, so whichever namespace it states in the WRAPPED form this surface takes
//!   decides nothing about which record is removed; an entry stating one in any other form
//!   is reported failed with that form requirement and its record is spared, and a value
//!   outside what the member's shape declares refuses the WHOLE call and therefore spares
//!   the records its other entries named;
//! * the whole call is refused 404 when its `memoryId` names no memory container, which is
//!   created through the CONTROL plane.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so the wire shape (route, status codes, `restJson1` bodies, modelled error codes)
//! is exercised, not just the handler function.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;

use super::harness::{create_memory, label};

/// A memory id matching `MemoryId`'s pattern
/// `^(arn:...:memory/)?[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$`.
const MEMORY: &str = "delete-memory-0123456789";

/// A second container, which this suite never registers: a call addressing it names no
/// memory container the account holds.
const UNHELD_MEMORY: &str = "absent-memory-9876543210";

/// Seconds in one day, the unit `recordExpiryDurationDays` states an expiry in.
const SECONDS_PER_DAY: i64 = 86_400;

/// The per-record `errorMessage` a batch reports for an entry naming a record the
/// container does not hold (`crate::state::MEMORY_RECORD_NOT_FOUND_ERROR_MESSAGE`), which
/// is AgentCore's own wording for that condition inside a batch rather than the sentence a
/// single-record read or delete is refused with.
const RECORD_NOT_FOUND: &str = "Memory record not found";

/// The sentence a call on a container's memory ITEMS is refused with when its `memoryId`
/// names no container (`crate::state::MEMORY_ITEM_CONTAINER_NOT_FOUND_MESSAGE`).
const CONTAINER_NOT_FOUND: &str = "MemoryItem does not exist";

/// The emulator and the engine its state lives in, with request authentication off so a
/// test signs nothing. The container this suite deletes from is created first, through the
/// shared inventory the CONTROL plane's `CreateMemory` writes.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    create_memory(&engine, MEMORY);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Send one request and return its status and parsed JSON body (`Value::Null` for an empty
/// body). The SigV4 credential scope is what routes the request to this service.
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

async fn batch_delete(router: &MultiServiceRouter, memory: &str, body: Value) -> (u16, Value) {
    send(
        router,
        "POST",
        &format!("/memories/{}/memoryRecords/batchDelete", label(memory)),
        Some(body),
    )
    .await
}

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

fn error_type(body: &Value) -> &str {
    body.get("__type").and_then(Value::as_str).unwrap_or("")
}

fn message(body: &Value) -> &str {
    body.get("message").and_then(Value::as_str).unwrap_or("")
}

/// Create one record through `BatchCreateMemoryRecords`, with the record expiry `expiry`
/// states (none when it is `Value::Null`), answering with the id the server minted for it.
async fn create_record(
    router: &MultiServiceRouter,
    memory: &str,
    request_identifier: &str,
    expiry: Value,
) -> String {
    let mut request = json!({
        "records": [{
            "requestIdentifier": request_identifier,
            "namespaces": ["support/facts/actor-1"],
            "content": {"text": "the user prefers window seats"},
            "timestamp": 1_700_000_000,
            "memoryStrategyId": "userPreference-abc123",
        }],
    });
    if !expiry.is_null() {
        request["recordExpirySpecification"] = expiry;
    }
    let (status, created) = send(
        router,
        "POST",
        &format!("/memories/{}/memoryRecords/batchCreate", label(memory)),
        Some(request),
    )
    .await;
    assert_eq!(
        status, 201,
        "the fixture record must be created, got {status} with {created:?}"
    );
    created["successfulRecords"][0]["memoryRecordId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// A well-formed `MemoryRecordId` no batch ever minted: `mem-` then `tag`, padded to 44
/// characters (`MemoryRecordId`, length 40..50, pattern `^mem-[a-zA-Z0-9-_]*$` — source:
/// smithy_query query="shape" shape="MemoryRecordId").
fn unminted_record_id(tag: &str) -> String {
    let mut id = format!("mem-{tag}");
    while id.len() < 44 {
        id.push('0');
    }
    id.truncate(44);
    id
}

/// Move one stored record's expiry instant `by` further towards now, so a case reaches a
/// record whose configured expiry is already past without waiting for the clock. This is
/// the test reaching into the store the handlers share, not an emulator behaviour.
fn pull_record_expiry_closer(
    engine: &engine::InMemoryEngine,
    memory: &str,
    record: &str,
    by: Duration,
) {
    let state = agentcore::state::service_state(engine).expect("the service state");
    let mut store = state.lock();
    let held = store
        .memories
        .get_mut(memory)
        .expect("the container the fixture record was created in")
        .records
        .get_mut(record)
        .expect("the fixture record");
    let seconds = i64::try_from(by.as_secs()).unwrap_or(i64::MAX);
    let expires_at = held.expires_at.expect("a record with a configured expiry");
    held.expires_at = Some(::aws_smithy_types::DateTime::from_secs(
        expires_at.secs() - seconds,
    ));
}

/// The outcome a successful delete reports for one entry: the id the entry named and the
/// SUCCEEDED status, with no `requestIdentifier` — a delete entry carries no such member at
/// all (source: smithy_query query="shape" shape="MemoryRecordDeleteInput") — and no error.
fn succeeded(id: &str) -> Value {
    json!({"memoryRecordId": id, "status": "SUCCEEDED"})
}

/// The outcome a batch reports for an entry naming a record the container does not hold.
fn failed(id: &str) -> Value {
    json!({
        "memoryRecordId": id,
        "status": "FAILED",
        "errorCode": 404,
        "errorMessage": RECORD_NOT_FOUND,
    })
}

/// The outcome a batch reports for an entry whose `namespace` is stated in a form this
/// surface does not take: the 400 refused-value condition and the form requirement over the
/// namespace THAT ENTRY stated
/// (`crate::state::memory_record_namespace_form_outcome`).
fn namespace_form_failure(id: &str, namespace: &str) -> Value {
    json!({
        "memoryRecordId": id,
        "status": "FAILED",
        "errorCode": 400,
        "errorMessage": format!(
            "namespace '{namespace}' is not normalized. Use one leading and one trailing '/'."
        ),
    })
}

/// Which record one entry of a row addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// A record the container holds, created by the case.
    Held,
    /// A well-formed `memoryRecordId` no batch ever minted.
    Unminted,
}

/// An entry naming a record the container holds removes it and is reported successful; an
/// entry naming a record it does not hold is reported failed — with the id THAT entry named
/// and the not-found condition — while every other entry of the same request is still
/// applied, and the call answers 200 even when every entry is refused.
///
/// Rows differ along how many entries a request carries and where the unheld ones sit in
/// it: one held entry, one unheld entry, every entry unheld, an unheld id before and after
/// a held record, and unheld ids around two held records. Every row also creates one record
/// no entry names, which the call must leave in place.
#[tokio::test]
async fn each_entry_is_reported_on_its_own_and_only_the_records_entries_named_are_removed() {
    let (router, _engine) = emulator();

    let cases: Vec<(&str, Vec<Target>)> = vec![
        ("one entry, held", vec![Target::Held]),
        ("one entry, unheld", vec![Target::Unminted]),
        (
            "two held entries",
            vec![Target::Held, Target::Held],
        ),
        (
            "every entry unheld",
            vec![Target::Unminted, Target::Unminted],
        ),
        (
            "an unheld id before a held record",
            vec![Target::Unminted, Target::Held],
        ),
        (
            "an unheld id after a held record",
            vec![Target::Held, Target::Unminted],
        ),
        (
            "unheld ids around two held records",
            vec![
                Target::Unminted,
                Target::Held,
                Target::Held,
                Target::Unminted,
            ],
        ),
    ];

    for (case, targets) in cases {
        // The bystander is named by no entry of this request, so it must survive the call
        // whatever the entries said.
        let bystander = create_record(&router, MEMORY, "req-bystander", Value::Null).await;

        let mut entries = Vec::new();
        let mut expected_successful = Vec::new();
        let mut expected_failed = Vec::new();
        let mut removed = Vec::new();
        for (at, target) in targets.iter().enumerate() {
            let id = match target {
                Target::Held => {
                    let id =
                        create_record(&router, MEMORY, &format!("req-{at}"), Value::Null).await;
                    expected_successful.push(succeeded(&id));
                    removed.push(id.clone());
                    id
                }
                Target::Unminted => {
                    let id = unminted_record_id(&format!("absent-{at}-"));
                    expected_failed.push(failed(&id));
                    id
                }
            };
            entries.push(json!({"memoryRecordId": id}));
        }

        let (status, answered) = batch_delete(&router, MEMORY, json!({"records": entries})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a batch whose entries were refused still answers 200, got {status} \
             with {answered:?}"
        );
        assert_eq!(
            answered["successfulRecords"],
            Value::Array(expected_successful.clone()),
            "case {case:?}: expected the held records reported successful in request order \
             ({expected_successful:?}), got {:?}",
            answered["successfulRecords"]
        );
        assert_eq!(
            answered["failedRecords"],
            Value::Array(expected_failed.clone()),
            "case {case:?}: expected the unheld entries reported failed in request order \
             ({expected_failed:?}), got {:?}",
            answered["failedRecords"]
        );

        for id in &removed {
            let (status, body) = get_record(&router, MEMORY, id).await;
            assert_eq!(
                status, 404,
                "case {case:?}: {id:?} was deleted, so no reader finds it, got {status} with \
                 {body:?}"
            );
        }
        let (status, body) = get_record(&router, MEMORY, &bystander).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a record no entry named stays, got {status} with {body:?} for \
             {bystander:?}"
        );

        // Leave the container as the next case finds it: only the bystander is left.
        let (status, answered) = batch_delete(
            &router,
            MEMORY,
            json!({"records": [{"memoryRecordId": bystander}]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: clearing the bystander must answer 200, got {status} with {answered:?}"
        );
    }
}

/// A record one entry already removed is a record the container no longer holds, so a
/// second entry naming it in the SAME request is reported failed rather than succeeding
/// twice: the two outcome lists report what this call did to each entry.
#[tokio::test]
async fn a_second_entry_naming_an_already_removed_record_is_reported_failed() {
    let (router, _engine) = emulator();

    let id = create_record(&router, MEMORY, "req-twice", Value::Null).await;
    let (status, answered) = batch_delete(
        &router,
        MEMORY,
        json!({"records": [{"memoryRecordId": id}, {"memoryRecordId": id}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from BatchDeleteMemoryRecords, got {status} with {answered:?}"
    );
    assert_eq!(
        answered["successfulRecords"],
        json!([succeeded(&id)]),
        "expected the record removed once, got {:?}",
        answered["successfulRecords"]
    );
    assert_eq!(
        answered["failedRecords"],
        json!([failed(&id)]),
        "expected the repeated entry reported failed, got {:?}",
        answered["failedRecords"]
    );
}

/// An entry's `namespace` is the value IAM condition key authorization reads (source:
/// smithy_query query="doc" shape="MemoryRecordDeleteInput" member="namespace"), not a
/// lookup key: whichever namespace an entry states in the WRAPPED form this surface takes,
/// the record its `memoryRecordId` names is the record removed.
///
/// Rows span what that form leaves open — the depth of the path, a wildcard segment, a
/// colon-separated form, a namespace no record of this container carries, and both ends of
/// the member's published length range (`Namespace`, length 1..1024, pattern
/// `^[a-zA-Z0-9/*][a-zA-Z0-9-_/*]*(?::[a-zA-Z0-9-_/*]+)*[a-zA-Z0-9-_/*]*$` — source:
/// smithy_query query="shape" shape="Namespace") — beside an entry that states no namespace
/// at all.
#[tokio::test]
async fn a_wrapped_namespace_decides_nothing_about_which_record_is_removed() {
    let (router, _engine) = emulator();

    // 1024 characters, the published maximum length, wrapped at both ends.
    let max_length: String = format!("/{}/", "a".repeat(1022));
    let cases: Vec<(&str, Value)> = vec![
        ("no namespace at all", Value::Null),
        (
            "the namespace the record was created under, wrapped",
            json!("/support/facts/actor-1/"),
        ),
        (
            "a namespace no record of this container carries",
            json!("/support/preferences/actor-99/"),
        ),
        ("a wildcard segment", json!("/support/facts/*/")),
        ("a colon-separated namespace", json!("/support:facts:actor-1/")),
        ("one segment of one character", json!("/a/")),
        (
            "1024 characters, the published maximum length",
            json!(max_length),
        ),
    ];

    for (case, namespace) in cases {
        let id = create_record(&router, MEMORY, "req-namespace", Value::Null).await;
        let mut entry = json!({"memoryRecordId": id});
        if !namespace.is_null() {
            entry["namespace"] = namespace.clone();
        }

        let (status, answered) = batch_delete(&router, MEMORY, json!({"records": [entry]})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from BatchDeleteMemoryRecords, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            answered["successfulRecords"],
            json!([succeeded(&id)]),
            "case {case:?}: expected {id:?} removed, got {:?}",
            answered["successfulRecords"]
        );
        assert_eq!(
            answered["failedRecords"],
            json!([]),
            "case {case:?}: expected no failed records, got {:?}",
            answered["failedRecords"]
        );

        let (status, body) = get_record(&router, MEMORY, &id).await;
        assert_eq!(
            status, 404,
            "case {case:?}: {id:?} was deleted, so no reader finds it, got {status} with {body:?}"
        );
    }
}

/// An entry whose `namespace` is stated in any form other than the wrapped one is reported
/// under `failedRecords` — the id THAT entry named, the 400 refused-value condition and the
/// form requirement over the namespace the entry stated — its record is spared, and every
/// other entry of the same request is still removed.
///
/// Rows span the ways a path can miss that form: no wrapping at all, one end only, a
/// doubled slash at either end, and a lone slash with no path between its ends. Each row
/// states the same path the record was created under, so nothing but the form differs.
#[tokio::test]
async fn an_entry_whose_namespace_is_not_wrapped_is_reported_failed_and_its_record_spared() {
    let (router, _engine) = emulator();

    let cases = [
        ("no wrapping at all", "support/facts/actor-1"),
        ("a leading slash only", "/support/facts/actor-1"),
        ("a trailing slash only", "support/facts/actor-1/"),
        ("two leading slashes", "//support/facts/actor-1/"),
        ("two trailing slashes", "/support/facts/actor-1//"),
        ("a lone slash, no path between its ends", "/"),
    ];

    for (case, namespace) in cases {
        let refused = create_record(&router, MEMORY, "req-unwrapped", Value::Null).await;
        let accepted = create_record(&router, MEMORY, "req-wrapped", Value::Null).await;

        let (status, answered) = batch_delete(
            &router,
            MEMORY,
            json!({
                "records": [
                    {"memoryRecordId": refused.clone(), "namespace": namespace},
                    {"memoryRecordId": accepted.clone(), "namespace": "/support/facts/actor-1/"},
                ],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a refused entry does not refuse the call, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            answered["failedRecords"],
            json!([namespace_form_failure(&refused, namespace)]),
            "case {case:?}: expected the entry reported failed with the form requirement over \
             {namespace:?}, got {:?}",
            answered["failedRecords"]
        );
        assert_eq!(
            answered["successfulRecords"],
            json!([succeeded(&accepted)]),
            "case {case:?}: expected the other entry of the same request still removed, got {:?}",
            answered["successfulRecords"]
        );

        let (status, body) = get_record(&router, MEMORY, &refused).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a refused entry removes nothing, so {refused:?} is still held, got \
             {status} with {body:?}"
        );
        let (status, body) = get_record(&router, MEMORY, &accepted).await;
        assert_eq!(
            status, 404,
            "case {case:?}: {accepted:?} was removed, so no reader finds it, got {status} with \
             {body:?}"
        );

        // Leave the container empty for the next row.
        let (status, answered) = batch_delete(
            &router,
            MEMORY,
            json!({"records": [{"memoryRecordId": refused}]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: clearing the spared record must answer 200, got {status} with \
             {answered:?}"
        );
    }
}

/// A value outside what an entry's member declares refuses the WHOLE call, 400
/// `ValidationException` — so the records the request's other entries named are spared,
/// which is what a refusal of the request rather than of one entry means.
///
/// Rows span the classes the two entry members declare: a `namespace` outside its pattern,
/// one past each of its length bounds, and a `memoryRecordId` outside its own pattern and
/// past its minimum length (`MemoryRecordId`, length 40..50, pattern `^mem-[a-zA-Z0-9-_]*$`
/// — source: smithy_query query="shape" shape="MemoryRecordId"). Every namespace row is
/// stated in the wrapped form this surface takes, so what the row refuses is the value and
/// not its form.
#[tokio::test]
async fn an_entry_outside_the_modelled_constraints_refuses_the_call_and_spares_every_record() {
    let (router, _engine) = emulator();

    // 1025 characters, one past the published maximum length.
    let too_long_namespace: String = format!("/{}/", "a".repeat(1023));
    let cases: Vec<(&str, Value)> = vec![
        (
            "a namespace carrying a character its pattern excludes",
            json!({"namespace": "/support#facts/actor-1/"}),
        ),
        (
            "a namespace starting with a character its pattern excludes",
            json!({"namespace": "-support/facts/"}),
        ),
        (
            "an empty namespace, below its published minimum length",
            json!({"namespace": ""}),
        ),
        (
            "a 1025-character namespace, past its published maximum length",
            json!({"namespace": too_long_namespace}),
        ),
        (
            "a record id outside its pattern",
            json!({"memoryRecordId": "record-0123456789012345678901234567890123456"}),
        ),
        (
            "a record id below its published minimum length",
            json!({"memoryRecordId": "mem-0123456789"}),
        ),
    ];

    for (case, offending) in cases {
        let held = create_record(&router, MEMORY, "req-spared", Value::Null).await;
        let mut entry = json!({"memoryRecordId": unminted_record_id("offender-")});
        for (member, value) in offending.as_object().expect("an entry fragment") {
            entry[member] = value.clone();
        }

        let (status, body) = batch_delete(
            &router,
            MEMORY,
            json!({"records": [{"memoryRecordId": held.clone()}, entry]}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a value outside what the model declares, got \
             {status} with {body:?}"
        );
        assert!(
            error_type(&body).contains("ValidationException"),
            "case {case:?}: expected ValidationException, got {:?}",
            error_type(&body)
        );

        let (status, read) = get_record(&router, MEMORY, &held).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a refused call deletes nothing, so {held:?} is still held, got \
             {status} with {read:?}"
        );

        let (status, answered) = batch_delete(
            &router,
            MEMORY,
            json!({"records": [{"memoryRecordId": held}]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: clearing the spared record must answer 200, got {status} with \
             {answered:?}"
        );
    }
}

/// A record whose configured expiry the clock has already passed is gone whether or not
/// anybody calls, so an entry naming one is reported failed exactly as an entry naming a
/// record that never existed.
#[tokio::test]
async fn an_entry_naming_a_record_whose_expiry_has_passed_is_reported_failed() {
    let (router, engine) = emulator();

    let id = create_record(
        &router,
        MEMORY,
        "req-expired",
        json!({"recordExpiryDurationDays": 31}),
    )
    .await;
    // Past its expiry: 31 days were configured, and the instant is pulled 40 days closer.
    pull_record_expiry_closer(
        &engine,
        MEMORY,
        &id,
        Duration::from_secs(u64::try_from(40 * SECONDS_PER_DAY).unwrap_or_default()),
    );

    let (status, answered) = batch_delete(
        &router,
        MEMORY,
        json!({"records": [{"memoryRecordId": id}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from BatchDeleteMemoryRecords, got {status} with {answered:?}"
    );
    assert_eq!(
        answered["successfulRecords"],
        json!([]),
        "an expired record cannot be deleted, got {:?}",
        answered["successfulRecords"]
    );
    assert_eq!(
        answered["failedRecords"],
        json!([failed(&id)]),
        "expected the expired record reported failed with the not-found condition, got {:?}",
        answered["failedRecords"]
    );
}

/// A batch delete whose `memoryId` names no memory container is refused as a whole — the
/// container is created through the CONTROL plane, so there is nothing to delete from — in
/// the sentence every call on a container's memory ITEMS words that level with, and
/// whatever its entries named.
#[tokio::test]
async fn a_batch_delete_in_a_container_the_account_does_not_hold_is_refused() {
    let (router, _engine) = emulator();

    let (status, body) = batch_delete(
        &router,
        UNHELD_MEMORY,
        json!({"records": [{"memoryRecordId": unminted_record_id("no-container-")}]}),
    )
    .await;
    assert_eq!(
        status, 404,
        "expected HTTP 404 for a container the account does not hold, got {status} with {body:?}"
    );
    assert!(
        error_type(&body).contains("ResourceNotFoundException"),
        "expected ResourceNotFoundException, got {:?}",
        error_type(&body)
    );
    assert_eq!(
        message(&body),
        CONTAINER_NOT_FOUND,
        "expected the container-level sentence, got {:?}",
        message(&body)
    );
}
