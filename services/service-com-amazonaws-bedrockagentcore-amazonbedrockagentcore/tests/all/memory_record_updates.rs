// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `BatchUpdateMemoryRecords`, the UPDATE side of the AgentCore
//! Memory long-term record surface.
//!
//! The rules under test:
//!
//! * an entry addressing a record the container holds writes over exactly the attributes
//!   it STATES — `content`, `namespaces`, `memoryStrategyId`, `metadata` and the required
//!   `timestamp` — and leaves every attribute it omits, the record's id and the instant it
//!   was created as they were, so a later `GetMemoryRecord` reports the updated record;
//! * an entry addressing a record the container does NOT hold does not refuse the call:
//!   the batch answers 200, reports that entry under `failedRecords` with the
//!   `memoryRecordId` THAT ENTRY named and the 404 not-found condition, and applies every
//!   other entry of the same request — including when every entry is refused;
//! * `recordExpirySpecification` decides each updated record's expiry: a duration
//!   configures or overwrites one, the `REMOVE` action clears one, and an absent
//!   specification resets and reapplies the last applied duration to a record that has an
//!   expiry while leaving a record that has none non-expiring;
//! * the whole call is refused 404 when its `memoryId` names no memory container, which is
//!   created through the CONTROL plane.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so the wire shape (route, status codes, `restJson1` bodies, modelled error codes)
//! is exercised, not just the handler function.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;

use super::harness::{create_memory, label};

/// A memory id matching `MemoryId`'s pattern
/// `^(arn:...:memory/)?[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$`.
const MEMORY: &str = "update-memory-0123456789";

/// A second container, which this suite never registers: a call addressing it names no
/// memory container the account holds.
const UNHELD_MEMORY: &str = "absent-memory-9876543210";

/// Seconds in one day, the unit `recordExpiryDurationDays` states an expiry in.
const SECONDS_PER_DAY: i64 = 86_400;

/// How far an expiry instant this suite computes may sit from the one the service wrote,
/// so a case says nothing about how fast the host ran: the expiry is a value measured in
/// days, and this window is generous beside one.
const EXPIRY_TOLERANCE_SECONDS: i64 = 600;

/// The per-record `errorMessage` a batch reports for an entry naming a record the
/// container does not hold (`crate::state::MEMORY_RECORD_NOT_FOUND_ERROR_MESSAGE`), which
/// is AgentCore's own wording for that condition inside a batch rather than the sentence a
/// single-record read or delete is refused with.
const RECORD_NOT_FOUND: &str = "Memory record not found";

/// The sentence a call on a container's memory ITEMS is refused with when its `memoryId`
/// names no container (`crate::state::MEMORY_ITEM_CONTAINER_NOT_FOUND_MESSAGE`).
const CONTAINER_NOT_FOUND: &str = "MemoryItem does not exist";

/// The emulator and the engine its state lives in, with request authentication off so a
/// test signs nothing. The container this suite writes into is created first, through the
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

async fn batch_update(router: &MultiServiceRouter, memory: &str, body: Value) -> (u16, Value) {
    send(
        router,
        "POST",
        &format!("/memories/{}/memoryRecords/batchUpdate", label(memory)),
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

/// A record the server reports back, read through `GetMemoryRecord`.
async fn stored_record(router: &MultiServiceRouter, memory: &str, id: &str) -> Value {
    let (status, body) = get_record(router, memory, id).await;
    assert_eq!(
        status, 200,
        "reading back {id:?}: expected HTTP 200 from GetMemoryRecord, got {status} with {body:?}"
    );
    body["memoryRecord"].clone()
}

/// The entry this suite creates a record from: every attribute an update entry can state
/// carries a value, so a row that omits one can be told from a row that states it.
fn created_entry(request_identifier: &str) -> Value {
    json!({
        "requestIdentifier": request_identifier,
        "namespaces": ["support/facts/actor-1"],
        "content": {"text": "the user prefers window seats"},
        "timestamp": 1_700_000_000,
        "memoryStrategyId": "userPreference-abc123",
        "metadata": {"topic": {"stringValue": "travel"}},
    })
}

/// Create one record through `BatchCreateMemoryRecords`, with the record expiry
/// `expiry` states (none when it is `Value::Null`), answering with the id the server
/// minted for it.
async fn create_record(
    router: &MultiServiceRouter,
    memory: &str,
    request_identifier: &str,
    expiry: Value,
) -> String {
    let mut request = json!({"records": [created_entry(request_identifier)]});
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
/// record whose configured expiry is close (or already past) without waiting for the
/// clock. This is the test reaching into the store the handlers share, not an emulator
/// behaviour.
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

/// Now, in epoch seconds, which is what the wire reports an instant as.
fn now_seconds() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_secs(),
    )
    .unwrap_or(i64::MAX)
}

/// An update entry writes over exactly the attributes it states and leaves every other
/// attribute of the record as it was — and the record keeps its id and its creation
/// instant, because an update addresses a record that already exists rather than minting
/// one.
///
/// Rows differ along WHICH members the entry states: each optional member on its own, the
/// required `timestamp` alone, every member at once, and `sourceNamespaces`, which the
/// model documents as the value IAM condition key authorization reads (source:
/// smithy_query query="doc" shape="MemoryRecordUpdateInput" member="sourceNamespaces") and
/// which is therefore stored nowhere.
#[tokio::test]
async fn an_update_writes_the_members_it_states_and_leaves_the_rest() {
    let (router, _engine) = emulator();

    let cases: Vec<(&str, Value)> = vec![
        (
            "content alone",
            json!({"timestamp": 1_700_000_000, "content": {"text": "now prefers aisle seats"}}),
        ),
        (
            "namespaces alone",
            json!({"timestamp": 1_700_000_000, "namespaces": ["support/preferences/actor-2"]}),
        ),
        (
            "metadata alone, two union members",
            json!({
                "timestamp": 1_700_000_000,
                "metadata": {
                    "tags": {"stringListValue": ["travel", "seats"]},
                    "confidence": {"numberValue": 0.25},
                },
            }),
        ),
        (
            "the strategy association alone",
            json!({"timestamp": 1_700_000_000, "memoryStrategyId": "semantic_strategy-9"}),
        ),
        (
            "the required timestamp alone, a later instant",
            json!({"timestamp": 1_700_009_999}),
        ),
        (
            "every member at once",
            json!({
                "timestamp": 1_700_111_111,
                "content": {"text": "rewritten from end to end"},
                "namespaces": ["support/facts/actor-9"],
                "memoryStrategyId": "custom_strategy-2",
                "metadata": {"observedAt": {"dateTimeValue": 1_699_999_999}},
            }),
        ),
        (
            "sourceNamespaces, which is read for authorization and stored nowhere",
            json!({
                "timestamp": 1_700_000_000,
                "sourceNamespaces": ["support/facts/actor-1"],
                "content": {"text": "the source namespaces are not the new ones"},
            }),
        ),
    ];

    for (case, stated) in cases {
        let id = create_record(&router, MEMORY, "req-update", Value::Null).await;
        let before = stored_record(&router, MEMORY, &id).await;

        let mut entry = stated.clone();
        entry["memoryRecordId"] = json!(id);
        let (status, answered) = batch_update(&router, MEMORY, json!({"records": [entry]})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from BatchUpdateMemoryRecords, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            answered["failedRecords"],
            json!([]),
            "case {case:?}: expected no failed records, got {:?}",
            answered["failedRecords"]
        );
        assert_eq!(
            answered["successfulRecords"],
            // An update entry carries no `requestIdentifier` member at all (source:
            // smithy_query query="shape" shape="MemoryRecordUpdateInput"), so no outcome
            // of an update is tracked by one, and nothing failed, so no outcome carries
            // an error.
            json!([{"memoryRecordId": id, "status": "SUCCEEDED"}]),
            "case {case:?}: expected one SUCCEEDED outcome for {id:?}, got {:?}",
            answered["successfulRecords"]
        );

        let after = stored_record(&router, MEMORY, &id).await;
        for member in [
            "content",
            "namespaces",
            "memoryStrategyId",
            "timestamp",
            "metadata",
        ] {
            let expected = stated
                .get(member)
                .cloned()
                .unwrap_or_else(|| before[member].clone());
            assert_eq!(
                after[member], expected,
                "case {case:?}: expected {member} to be {expected:?} after the update, got {:?}",
                after[member]
            );
        }
        assert_eq!(
            after["memoryRecordId"], before["memoryRecordId"],
            "case {case:?}: an update keeps the record's id, got {:?}",
            after["memoryRecordId"]
        );
        assert_eq!(
            after["createdAt"], before["createdAt"],
            "case {case:?}: an update keeps the instant the record was created, got {:?}",
            after["createdAt"]
        );
    }
}

/// Which record one entry of a row addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// A record the container holds, created by the case.
    Held,
    /// A well-formed `memoryRecordId` no batch ever minted.
    Unminted,
}

/// An entry naming a record the container does not hold is reported under `failedRecords`
/// — with the id THAT entry named and the not-found condition — while every other entry of
/// the same request is applied, and the call still answers 200 even when every entry is
/// refused.
///
/// Rows differ along how many entries a request carries and where the unheld ones sit in
/// it: alone, every entry, before a held record, after one, and around two.
#[tokio::test]
async fn an_entry_naming_an_unheld_record_is_reported_failed_beside_the_applied_ones() {
    let (router, _engine) = emulator();

    let cases: Vec<(&str, Vec<Target>)> = vec![
        ("one entry, unheld", vec![Target::Unminted]),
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
        let mut entries = Vec::new();
        let mut held = Vec::new();
        let mut unminted = Vec::new();
        for (at, target) in targets.iter().enumerate() {
            let id = match target {
                Target::Held => {
                    let id =
                        create_record(&router, MEMORY, &format!("req-{at}"), Value::Null).await;
                    held.push(id.clone());
                    id
                }
                Target::Unminted => {
                    let id = unminted_record_id(&format!("absent-{at}-"));
                    unminted.push(id.clone());
                    id
                }
            };
            entries.push(json!({
                "memoryRecordId": id,
                "timestamp": 1_700_000_500,
                "content": {"text": format!("entry {at} applied")},
            }));
        }

        let (status, answered) = batch_update(&router, MEMORY, json!({"records": entries})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a batch whose entries were refused still answers 200, got {status} \
             with {answered:?}"
        );

        let successful: Vec<String> = answered["successfulRecords"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|outcome| outcome["memoryRecordId"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(
            successful, held,
            "case {case:?}: expected the held records reported successful in request order, got \
             {:?}",
            answered["successfulRecords"]
        );

        let failed = answered["failedRecords"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            failed.len(),
            unminted.len(),
            "case {case:?}: expected one failed outcome per unheld entry, got {failed:?}"
        );
        for (outcome, named) in failed.iter().zip(unminted.iter()) {
            assert_eq!(
                outcome,
                &json!({
                    "memoryRecordId": named,
                    "status": "FAILED",
                    "errorCode": 404,
                    "errorMessage": RECORD_NOT_FOUND,
                }),
                "case {case:?}: expected the failed outcome to keep the id the entry named \
                 ({named:?}) and report the not-found condition, got {outcome:?}"
            );
        }

        // Every entry the container could take was applied, and nothing was created for
        // the ids it could not.
        for id in &held {
            let record = stored_record(&router, MEMORY, id).await;
            assert!(
                record["content"]["text"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("entry ")),
                "case {case:?}: expected {id:?} to carry the content its entry stated, got {:?}",
                record["content"]
            );
        }
        for id in &unminted {
            let (status, body) = get_record(&router, MEMORY, id).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a refused entry creates nothing, so {id:?} is still unheld, got \
                 {status} with {body:?}"
            );
        }
    }
}

/// `recordExpirySpecification` decides each updated record's expiry: a duration configures
/// or overwrites one, `REMOVE` clears one, and an absent specification resets and reapplies
/// the last applied duration to a record that has an expiry while leaving a record that has
/// none non-expiring.
///
/// Rows cover the published minimum of `recordExpiryDurationDays` (31) and a value above
/// it, the one other union member (`action: REMOVE`, the sole `RecordExpiryAction` value),
/// and the absent specification over both record states — including a record whose expiry
/// has been pulled close, so a reset can be told from no write at all.
#[tokio::test]
async fn the_record_expiry_specification_decides_each_updated_record_s_expiry() {
    let (router, engine) = emulator();

    // (case, the expiry the record was created with, days to pull its expiry closer by,
    //  the specification the update states, the expiry expected afterwards in days from
    //  the update)
    let cases: Vec<(&str, Value, i64, Value, Option<i64>)> = vec![
        (
            "a duration configures an expiry on a record that had none",
            Value::Null,
            0,
            json!({"recordExpiryDurationDays": 31}),
            Some(31),
        ),
        (
            "a duration overwrites a configured expiry",
            json!({"recordExpiryDurationDays": 31}),
            0,
            json!({"recordExpiryDurationDays": 90}),
            Some(90),
        ),
        (
            "REMOVE clears a configured expiry",
            json!({"recordExpiryDurationDays": 31}),
            0,
            json!({"action": "REMOVE"}),
            None,
        ),
        (
            "REMOVE leaves a record that has no expiry non-expiring",
            Value::Null,
            0,
            json!({"action": "REMOVE"}),
            None,
        ),
        (
            "no specification leaves a record that has no expiry non-expiring",
            Value::Null,
            0,
            Value::Null,
            None,
        ),
        (
            "no specification resets a configured expiry from the last applied duration",
            json!({"recordExpiryDurationDays": 31}),
            30,
            Value::Null,
            Some(31),
        ),
        (
            "no specification reapplies a longer configured duration",
            json!({"recordExpiryDurationDays": 90}),
            80,
            Value::Null,
            Some(90),
        ),
    ];

    for (case, created_with, pull_closer_days, stated, expected_days) in cases {
        let id = create_record(&router, MEMORY, "req-expiry", created_with).await;
        if pull_closer_days > 0 {
            pull_record_expiry_closer(
                &engine,
                MEMORY,
                &id,
                Duration::from_secs(
                    u64::try_from(pull_closer_days * SECONDS_PER_DAY).unwrap_or_default(),
                ),
            );
        }

        let mut request = json!({
            "records": [{"memoryRecordId": id, "timestamp": 1_700_000_000}],
        });
        if !stated.is_null() {
            request["recordExpirySpecification"] = stated.clone();
        }
        let applied_at = now_seconds();
        let (status, answered) = batch_update(&router, MEMORY, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from BatchUpdateMemoryRecords, got {status} with \
             {answered:?}"
        );

        let record = stored_record(&router, MEMORY, &id).await;
        match expected_days {
            None => assert_eq!(
                record["expiresAt"],
                Value::Null,
                "case {case:?}: expected the record not to expire, got {:?}",
                record["expiresAt"]
            ),
            Some(days) => {
                let expires_at = record["expiresAt"].as_i64().unwrap_or_default();
                let expected = applied_at + days * SECONDS_PER_DAY;
                assert!(
                    (expires_at - expected).abs() <= EXPIRY_TOLERANCE_SECONDS,
                    "case {case:?}: expected an expiry {days} days after the update ({expected}), \
                     got {expires_at}"
                );
            }
        }
    }
}

/// A record whose configured expiry the clock has already passed is gone whether or not
/// anybody calls, so an entry naming one is reported failed exactly as an entry naming a
/// record that never existed — and the record is not readable afterwards either.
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

    let (status, answered) = batch_update(
        &router,
        MEMORY,
        json!({"records": [{"memoryRecordId": id, "timestamp": 1_700_000_000}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from BatchUpdateMemoryRecords, got {status} with {answered:?}"
    );
    assert_eq!(
        answered["successfulRecords"],
        json!([]),
        "an expired record cannot be updated, got {:?}",
        answered["successfulRecords"]
    );
    assert_eq!(
        answered["failedRecords"],
        json!([{
            "memoryRecordId": id,
            "status": "FAILED",
            "errorCode": 404,
            "errorMessage": RECORD_NOT_FOUND,
        }]),
        "expected the expired record reported failed with the not-found condition, got {:?}",
        answered["failedRecords"]
    );

    let (status, body) = get_record(&router, MEMORY, &id).await;
    assert_eq!(
        status, 404,
        "the expired record is gone for every reader, got {status} with {body:?}"
    );
}

/// A batch update whose `memoryId` names no memory container is refused as a whole — the
/// container is created through the CONTROL plane, so there is nothing to update in — in
/// the sentence every call on a container's memory ITEMS words that level with, and
/// whatever its entries named.
#[tokio::test]
async fn a_batch_update_in_a_container_the_account_does_not_hold_is_refused() {
    let (router, _engine) = emulator();

    let (status, body) = batch_update(
        &router,
        UNHELD_MEMORY,
        json!({
            "records": [{
                "memoryRecordId": unminted_record_id("no-container-"),
                "timestamp": 1_700_000_000,
            }],
        }),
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
