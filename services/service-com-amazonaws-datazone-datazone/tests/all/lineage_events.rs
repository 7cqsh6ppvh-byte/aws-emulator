// SPDX-License-Identifier: CC0-1.0

//! Posting a data lineage event to a domain, and reading one back.
//!
//! RULE: `PostLineageEvent` records the OpenLineage RUN event its payload carries — a JSON
//! object reporting a `run` with a `runId`, the `job` that run belongs to, and the instant
//! the event happened at — and answers the minted `LineageEventIdentifier` and the domain
//! it was recorded in, so the next `GetLineageEvent` serves that payload back byte for byte
//! with the instant the payload stated; a payload that is not such a run event is refused
//! with HTTP 400 `ValidationException` and nothing is recorded for it ("Only open-lineage
//! run event are supported as events", smithy_query query="doc"
//! shape="PostLineageEventInput" member="event"). A post carrying an `@idempotencyToken`
//! stands for ONE request: the same token with the same payload answers the event the first
//! post recorded, and the same token with another payload is a second request claiming a
//! taken identity, refused with HTTP 409 `ConflictException`.
//!
//! The rows of each table below differ along what the rule generalises over: which
//! `OpenLineageRunState` the event is in (and whether it states one at all), how many
//! datasets the run read and wrote, whether the nodes carry a namespace, how the instant is
//! rendered, how large the payload is — and, for a refusal, each way a payload can fail to
//! be a run event.
//!
//! Every assertion is made on the HTTP answer alone, through the harness every suite in
//! this crate drives the service with.

use crate::harness::{Answer, Emulator};
use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// A GENEROUS deadline for the processing the clock owes a posted event: far longer than
/// the span the service gives one step of it, so a loaded host still reaches the terminal
/// status. The wait is for the CONDITION; this only bounds how long it is looked for.
const PROCESSED_DEADLINE: Duration = Duration::from_secs(60);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `LineageEventProcessingStatus` members the model publishes (smithy_query
/// shape="LineageEventProcessingStatus"): REQUESTED | PROCESSING | SUCCESS | FAILED.
const PROCESSING_STATUS_VALUES: &[&str] = &["REQUESTED", "PROCESSING", "SUCCESS", "FAILED"];

/// The terminal status a processed event reports.
const PROCESSED: &str = "SUCCESS";

/// The one sentence the service refuses a payload that is not an OpenLineage run event
/// with.
const ONLY_RUN_EVENTS: &str = "Event not supported. Only OpenLineage JobRun events are supported.";

/// The one sentence the service refuses a post whose `clientToken` already stands for a
/// different event with.
const TOKEN_CONFLICT: &str = "Conflict exception occurred while processing Lineage Event.";

/// The path `PostLineageEvent` and `ListLineageEvents` are bound to (smithy_query
/// operation="PostLineageEvent").
pub(crate) fn events_path(domain: &str) -> String {
    format!("/v2/domains/{domain}/lineage/events")
}

/// The path one event is addressed at (smithy_query operation="GetLineageEvent").
pub(crate) fn event_path(domain: &str, event: &str) -> String {
    format!("/v2/domains/{domain}/lineage/events/{event}")
}

/// One OpenLineage run event, as a producer sends it: the members a run event states, plus
/// the `producer` and `schemaURL` the OpenLineage envelope carries.
pub(crate) fn run_event(
    event_type: Option<&str>,
    run_id: &str,
    job: Value,
    event_time: &str,
) -> Value {
    let mut event = json!({
        "eventTime": event_time,
        "producer": "https://github.com/OpenLineage/OpenLineage/tree/1.9.0/integration/airflow",
        "schemaURL": "https://openlineage.io/spec/1-0-5/OpenLineage.json#/definitions/RunEvent",
        "run": { "runId": run_id },
        "job": job,
    });
    if let (Some(event_type), Some(object)) = (event_type, event.as_object_mut()) {
        object.insert("eventType".to_string(), json!(event_type));
    }
    event
}

/// A dataset an OpenLineage event lists as a run's input or output.
pub(crate) fn dataset(namespace: &str, name: &str) -> Value {
    json!({ "namespace": namespace, "name": name })
}

/// `event` with the datasets a run read and wrote added to it.
pub(crate) fn with_datasets(mut event: Value, inputs: Vec<Value>, outputs: Vec<Value>) -> Value {
    if let Some(object) = event.as_object_mut() {
        object.insert("inputs".to_string(), json!(inputs));
        object.insert("outputs".to_string(), json!(outputs));
    }
    event
}

/// One payload the service RECORDS: the case it stands for, the payload, and the instant
/// the payload states.
struct Accepted {
    case: &'static str,
    payload: Value,
    event_time: &'static str,
}

/// Every accepted payload the rule is asserted over. The rows differ along the run state
/// (each one a member of `OpenLineageRunState`, smithy_query
/// shape="OpenLineageRunState" — including `ABORT`, `OTHER` and `FAIL`, which the recorded
/// case did not carry), the number of datasets the run read and wrote, whether a node
/// carries a namespace, how the instant is rendered, and how large the payload is.
fn accepted_payloads() -> Vec<Accepted> {
    vec![
        Accepted {
            case: "a run event stating no eventType, with no datasets",
            payload: run_event(
                None,
                "4f9e1ac0-7b3a-4b6d-9f1e-2c7a5b8d3e01",
                json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
                "2026-02-03T04:05:06Z",
            ),
            event_time: "2026-02-03T04:05:06Z",
        },
        Accepted {
            case: "a START run event with one input and no outputs",
            payload: with_datasets(
                run_event(
                    Some("START"),
                    "5a1b2c3d-4e5f-4a7b-8c9d-0e1f2a3b4c5d",
                    json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
                    "2026-02-03T05:00:00Z",
                ),
                vec![dataset("glue://sales", "orders")],
                vec![],
            ),
            event_time: "2026-02-03T05:00:00Z",
        },
        Accepted {
            case: "a COMPLETE run event with two inputs and one output",
            payload: with_datasets(
                run_event(
                    Some("COMPLETE"),
                    "5a1b2c3d-4e5f-4a7b-8c9d-0e1f2a3b4c5d",
                    json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
                    "2026-02-03T05:11:12Z",
                ),
                vec![
                    dataset("glue://sales", "orders"),
                    dataset("glue://sales", "customers"),
                ],
                vec![dataset("glue://sales", "orders_rollup")],
            ),
            event_time: "2026-02-03T05:11:12Z",
        },
        Accepted {
            case: "an ABORT run event, a run state the recorded case did not carry",
            payload: run_event(
                Some("ABORT"),
                "6b2c3d4e-5f6a-4b8c-9d0e-1f2a3b4c5d6e",
                json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
                "2026-02-03T06:07:08Z",
            ),
            event_time: "2026-02-03T06:07:08Z",
        },
        Accepted {
            case: "an OTHER run event whose instant carries milliseconds",
            payload: run_event(
                Some("OTHER"),
                "7c3d4e5f-6a7b-4c9d-8e1f-2a3b4c5d6e7f",
                json!({ "namespace": "sales-etl", "name": "hourly-load" }),
                "2026-02-03T07:08:09.456Z",
            ),
            event_time: "2026-02-03T07:08:09.456Z",
        },
        Accepted {
            case: "a RUNNING run event whose instant is at an offset from UTC",
            payload: run_event(
                Some("RUNNING"),
                "8d4e5f6a-7b8c-4d0e-9f2a-3b4c5d6e7f80",
                json!({ "namespace": "sales-etl", "name": "hourly-load" }),
                "2026-02-03T10:08:09+02:00",
            ),
            event_time: "2026-02-03T10:08:09+02:00",
        },
        Accepted {
            case: "a FAIL run event whose job states no namespace",
            payload: run_event(
                Some("FAIL"),
                "9e5f6a7b-8c9d-4e1f-803b-4c5d6e7f8091",
                json!({ "name": "unnamespaced-job" }),
                "2026-02-03T08:09:10Z",
            ),
            event_time: "2026-02-03T08:09:10Z",
        },
        Accepted {
            case: "a run event carrying facets, so a payload far larger than the members read",
            payload: with_datasets(
                {
                    let mut event = run_event(
                        Some("COMPLETE"),
                        "af6a7b8c-9d0e-4f2a-813c-5d6e7f809122",
                        json!({
                            "namespace": "sales-etl",
                            "name": "wide-job",
                            "facets": { "documentation": { "description": "x".repeat(2048) } },
                        }),
                        "2026-02-03T09:10:11Z",
                    );
                    if let Some(object) = event.as_object_mut() {
                        object.insert(
                            "run".to_string(),
                            json!({
                                "runId": "af6a7b8c-9d0e-4f2a-813c-5d6e7f809122",
                                "facets": { "nominalTime": { "nominalStartTime": "2026-02-03T09:00:00Z" } },
                            }),
                        );
                    }
                    event
                },
                vec![dataset("glue://sales", "orders")],
                vec![dataset("glue://sales", "wide_output")],
            ),
            event_time: "2026-02-03T09:10:11Z",
        },
    ]
}

/// One payload the service REFUSES: the case it stands for and the payload bytes, which
/// are not always JSON.
struct Refused {
    case: &'static str,
    payload: Vec<u8>,
}

/// Every refused payload, one row per way a payload can fail to be an OpenLineage run
/// event: not JSON at all, JSON that is not an object, an object stating none of the
/// members, another KIND of OpenLineage event (a dataset event, a job event), and a run
/// event leaving out or spoiling each member the service reads.
fn refused_payloads() -> Vec<Refused> {
    let good_job = json!({ "namespace": "sales-etl", "name": "daily-rollup" });
    let run_id = "b07b8c9d-0e1f-4a3b-824d-6e7f80912233";
    vec![
        Refused {
            case: "a plain-text payload",
            payload: b"this is not a lineage event".to_vec(),
        },
        Refused {
            case: "an empty payload",
            payload: Vec::new(),
        },
        Refused {
            case: "JSON that is not an object",
            payload: serde_json::to_vec(&json!([run_event(
                Some("START"),
                run_id,
                good_job.clone(),
                "2026-02-03T04:05:06Z"
            )]))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "a JSON object stating none of a run event's members",
            payload: serde_json::to_vec(&json!({ "hello": "world" }))
                .expect("a JSON payload serializes"),
        },
        Refused {
            case: "an OpenLineage DatasetEvent, which reports a dataset rather than a run",
            payload: serde_json::to_vec(&json!({
                "eventTime": "2026-02-03T04:05:06Z",
                "producer": "https://openlineage.io/producer",
                "schemaURL": "https://openlineage.io/spec/1-0-5/OpenLineage.json#/definitions/DatasetEvent",
                "dataset": { "namespace": "glue://sales", "name": "orders" },
            }))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "an OpenLineage JobEvent, which reports a job and no run",
            payload: serde_json::to_vec(&json!({
                "eventTime": "2026-02-03T04:05:06Z",
                "producer": "https://openlineage.io/producer",
                "schemaURL": "https://openlineage.io/spec/1-0-5/OpenLineage.json#/definitions/JobEvent",
                "job": good_job.clone(),
            }))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "a run event stating no eventTime",
            payload: serde_json::to_vec(&json!({
                "producer": "https://openlineage.io/producer",
                "run": { "runId": run_id },
                "job": good_job.clone(),
            }))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "a run event whose eventTime is no instant",
            payload: serde_json::to_vec(&run_event(
                Some("START"),
                run_id,
                good_job.clone(),
                "yesterday afternoon",
            ))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "a run event whose run states no runId",
            payload: serde_json::to_vec(&json!({
                "eventTime": "2026-02-03T04:05:06Z",
                "run": { "facets": {} },
                "job": good_job.clone(),
            }))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "a run event whose runId is empty",
            payload: serde_json::to_vec(&run_event(
                Some("START"),
                "",
                good_job.clone(),
                "2026-02-03T04:05:06Z",
            ))
            .expect("a JSON payload serializes"),
        },
        Refused {
            case: "a run event whose job states no name",
            payload: serde_json::to_vec(&run_event(
                Some("START"),
                run_id,
                json!({ "namespace": "sales-etl" }),
                "2026-02-03T04:05:06Z",
            ))
            .expect("a JSON payload serializes"),
        },
        Refused {
            // `eventType` targets `OpenLineageRunState`, whose members are
            // START | RUNNING | COMPLETE | ABORT | FAIL | OTHER (smithy_query
            // shape="OpenLineageRunState"); `FINISHED` is one character past that set.
            case: "a run event whose eventType is outside OpenLineageRunState",
            payload: serde_json::to_vec(&run_event(
                Some("FINISHED"),
                run_id,
                good_job,
                "2026-02-03T04:05:06Z",
            ))
            .expect("a JSON payload serializes"),
        },
    ]
}

/// Post `payload` to `domain`, with `token` as the request's `Client-Token` when it names
/// one.
pub(crate) async fn post_event(
    dz: &Emulator,
    domain: &str,
    payload: &[u8],
    token: Option<&str>,
) -> Answer {
    let headers: Vec<(&str, &str)> = token
        .map(|token| vec![("client-token", token)])
        .unwrap_or_default();
    dz.call_payload("POST", &events_path(domain), payload, &headers)
        .await
}

/// The epoch SECOND an instant the service reported stands at, whichever rendering the
/// protocol binds it in: a header-bound timestamp is an HTTP date, a body-bound one is
/// epoch seconds, and both name one instant.
pub(crate) fn reported_second(rendered: &str) -> i64 {
    for format in [Format::HttpDate, Format::DateTime, Format::DateTimeWithOffset] {
        if let Ok(instant) = DateTime::from_str(rendered, format) {
            return instant.secs();
        }
    }
    if let Ok(seconds) = rendered.parse::<f64>() {
        #[allow(clippy::cast_possible_truncation)]
        return seconds.trunc() as i64;
    }
    panic!("the service reported {rendered:?}, which is no instant at all");
}

/// The epoch SECOND an OpenLineage `eventTime` stands at: what the service must report
/// back for an event that stated it.
pub(crate) fn stated_second(event_time: &str) -> i64 {
    for format in [Format::DateTime, Format::DateTimeWithOffset] {
        if let Ok(instant) = DateTime::from_str(event_time, format) {
            return instant.secs();
        }
    }
    panic!("the fixture's eventTime {event_time:?} is no instant");
}

/// Whether `id` is a `LineageEventIdentifier`: exactly fourteen lowercase-alphanumeric
/// characters, which is what the model's `^[a-z0-9]{14}$` pattern admits (smithy_query
/// shape="LineageEventIdentifier").
fn is_lineage_event_id(id: &str) -> bool {
    id.len() == 14
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

#[tokio::test]
async fn an_open_lineage_run_event_is_recorded_and_served_back_as_posted() {
    let dz = Emulator::new();
    let domain = dz.available_domain("lineage events").await;

    // What the service attributes a call in this domain to, read off another operation's
    // answer, so the event's `createdBy` is compared with the DataZone user the service
    // itself names rather than with a value written into this test.
    let project = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/projects"),
            Some(json!({ "name": "lineage owner" })),
        )
        .await;
    assert_eq!(
        project.status, 201,
        "CreateProject: expected 201, got {} {:?}",
        project.status, project.body
    );
    let caller = project.s("createdBy");

    let mut recorded: Vec<String> = Vec::new();
    for Accepted {
        case,
        payload,
        event_time,
    } in accepted_payloads()
    {
        let bytes = serde_json::to_vec(&payload).expect("a JSON payload serializes");
        let posted = post_event(&dz, &domain, &bytes, None).await;
        assert_eq!(
            (posted.status, posted.error_code.as_str()),
            (200, ""),
            "case {case:?}: posting a run event must be served, got {} {:?}",
            posted.status,
            posted.body
        );
        let id = posted.s("id");
        assert!(
            is_lineage_event_id(&id),
            "case {case:?}: the reported id must be a LineageEventIdentifier, got {id:?}"
        );
        assert_eq!(
            posted.s("domainId"),
            domain,
            "case {case:?}: the post must report the domain it recorded the event in, got {:?}",
            posted.body
        );
        assert!(
            !recorded.contains(&id),
            "case {case:?}: every post records its own event, but id {id:?} was already issued"
        );
        recorded.push(id.clone());

        let read = dz.call("GET", &event_path(&domain, &id), None).await;
        assert_eq!(
            (read.status, read.error_code.as_str()),
            (200, ""),
            "case {case:?}: the recorded event must be readable, got {} {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            read.raw, bytes,
            "case {case:?}: the event must be served back exactly as posted, got {:?}",
            String::from_utf8_lossy(&read.raw)
        );
        assert_eq!(
            read.h("id"),
            id,
            "case {case:?}: the read must report the id the post minted"
        );
        assert_eq!(
            read.h("domain-id"),
            domain,
            "case {case:?}: the read must report the domain the event is in"
        );
        assert_eq!(
            read.h("created-by"),
            caller,
            "case {case:?}: the event is attributed to the DataZone user the service \
             attributes this caller's work to"
        );
        assert_eq!(
            reported_second(&read.h("event-time")),
            stated_second(event_time),
            "case {case:?}: the reported eventTime must be the instant the payload stated \
             ({event_time:?}), got {:?}",
            read.h("event-time")
        );
        let status = read.h("processing-status");
        assert!(
            PROCESSING_STATUS_VALUES.contains(&status.as_str()),
            "case {case:?}: the processing status must be a modelled member, got {status:?}"
        );

        // A read reports the event and changes nothing about it: the second read answers
        // the same record.
        let again = dz.call("GET", &event_path(&domain, &id), None).await;
        assert_eq!(
            (again.status, again.raw.clone(), again.h("id")),
            (200, read.raw.clone(), id.clone()),
            "case {case:?}: a second read must report the same event, got {} {:?}",
            again.status,
            String::from_utf8_lossy(&again.raw)
        );
    }
}

#[tokio::test]
async fn a_payload_that_is_not_an_open_lineage_run_event_is_refused_and_records_nothing() {
    let dz = Emulator::new();
    let domain = dz.available_domain("lineage refusals").await;

    for Refused { case, payload } in refused_payloads() {
        let posted = post_event(&dz, &domain, &payload, None).await;
        assert_eq!(
            (posted.status, posted.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: a payload that is not a run event is refused as input, got {} {:?}",
            posted.status,
            posted.body
        );
        assert_eq!(
            posted.s("message"),
            ONLY_RUN_EVENTS,
            "case {case:?}: the refusal must carry the service's sentence for an event it \
             does not support, got {:?}",
            posted.body
        );
        assert_eq!(
            posted.body.get("id"),
            None,
            "case {case:?}: a refused post records nothing, so it names no event, got {:?}",
            posted.body
        );
    }

    // The control: the same domain records a payload that IS a run event, so the refusals
    // above are about the payload and nothing else.
    let good = serde_json::to_vec(&run_event(
        Some("START"),
        "c18c9d0e-1f2a-4b4c-835e-7f8091223344",
        json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
        "2026-02-03T04:05:06Z",
    ))
    .expect("a JSON payload serializes");
    let posted = post_event(&dz, &domain, &good, None).await;
    assert_eq!(
        posted.status, 200,
        "a run event posted to the same domain must be served, got {} {:?}",
        posted.status, posted.body
    );
}

#[tokio::test]
async fn a_client_token_stands_for_one_post() {
    let dz = Emulator::new();
    let domain = dz.available_domain("lineage idempotency").await;
    let other_domain = dz.available_domain("lineage idempotency elsewhere").await;

    let first = serde_json::to_vec(&run_event(
        Some("START"),
        "d29d0e1f-2a3b-4c5d-846f-80912233445a",
        json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
        "2026-02-03T04:05:06Z",
    ))
    .expect("a JSON payload serializes");
    let second = serde_json::to_vec(&run_event(
        Some("COMPLETE"),
        "d29d0e1f-2a3b-4c5d-846f-80912233445a",
        json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
        "2026-02-03T04:09:06Z",
    ))
    .expect("a JSON payload serializes");

    let token = "lineage-token-1";
    let posted = post_event(&dz, &domain, &first, Some(token)).await;
    assert_eq!(
        posted.status, 200,
        "the first post under a token must be served, got {} {:?}",
        posted.status, posted.body
    );
    let id = posted.s("id");

    // The SAME request again: the token's event, not a second one.
    let repeated = post_event(&dz, &domain, &first, Some(token)).await;
    assert_eq!(
        (repeated.status, repeated.s("id")),
        (200, id.clone()),
        "a repeat of the same post under one token must answer the event it recorded, got \
         {} {:?}",
        repeated.status,
        repeated.body
    );

    // The same token carrying ANOTHER payload: a second request claiming a taken identity.
    let changed = post_event(&dz, &domain, &second, Some(token)).await;
    assert_eq!(
        (changed.status, changed.error_code.as_str()),
        (409, "ConflictException"),
        "the same token carrying another event conflicts, got {} {:?}",
        changed.status,
        changed.body
    );
    assert_eq!(
        changed.s("message"),
        TOKEN_CONFLICT,
        "the conflict must carry the service's sentence for it, got {:?}",
        changed.body
    );

    // Another token is another request, so the same payload is recorded again.
    let other_token = post_event(&dz, &domain, &first, Some("lineage-token-2")).await;
    assert_eq!(
        other_token.status, 200,
        "another token posts another event, got {} {:?}",
        other_token.status, other_token.body
    );
    assert_ne!(
        other_token.s("id"),
        id,
        "another token must record an event of its own, got {:?}",
        other_token.body
    );

    // A token is scoped to the domain it was used in, so the same token in another domain
    // records that domain's own event — even with a different payload.
    let elsewhere = post_event(&dz, &other_domain, &second, Some(token)).await;
    assert_eq!(
        elsewhere.status, 200,
        "the same token in another domain posts that domain's event, got {} {:?}",
        elsewhere.status, elsewhere.body
    );
    assert_eq!(
        elsewhere.s("domainId"),
        other_domain,
        "the event must be recorded in the domain it was posted to, got {:?}",
        elsewhere.body
    );
    // An event is a resource OF its domain, so the other domain's identifier names none of
    // this domain's events.
    let crossed = dz
        .call("GET", &event_path(&other_domain, &id), None)
        .await;
    assert_eq!(
        (crossed.status, crossed.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "an event of one domain is not readable under another, got {} {:?}",
        crossed.status,
        crossed.body
    );

    // A post carrying NO token is always its own request.
    let untokened = post_event(&dz, &domain, &first, None).await;
    let untokened_again = post_event(&dz, &domain, &first, None).await;
    assert_eq!(
        (untokened.status, untokened_again.status),
        (200, 200),
        "a post without a token must be served, got {} and {}",
        untokened.status,
        untokened_again.status
    );
    assert_ne!(
        untokened.s("id"),
        untokened_again.s("id"),
        "two posts carrying no token are two requests, so each records its own event, got \
         {:?} and {:?}",
        untokened.body,
        untokened_again.body
    );
}

#[tokio::test]
async fn a_recorded_event_is_processed_by_the_clock() {
    let dz = Emulator::new();
    let domain = dz.available_domain("lineage processing").await;

    let payload = serde_json::to_vec(&run_event(
        Some("COMPLETE"),
        "e3ae1f2a-3b4c-4d6e-8580-912233445a6b",
        json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
        "2026-02-03T04:05:06Z",
    ))
    .expect("a JSON payload serializes");
    let posted = post_event(&dz, &domain, &payload, None).await;
    assert_eq!(
        posted.status, 200,
        "posting the event must be served, got {} {:?}",
        posted.status, posted.body
    );
    let id = posted.s("id");

    // Look again until the event has been processed, or a generous deadline passes: the
    // wait is for the CONDITION the clock owes, never for a fixed time.
    let started = Instant::now();
    loop {
        let read = dz.call("GET", &event_path(&domain, &id), None).await;
        assert_eq!(
            read.status, 200,
            "the recorded event must stay readable while it is processed, got {} {:?}",
            read.status, read.body
        );
        let status = read.h("processing-status");
        assert!(
            PROCESSING_STATUS_VALUES.contains(&status.as_str()),
            "the processing status must be a modelled member, got {status:?}"
        );
        if status == PROCESSED {
            // The payload is still exactly what was posted: processing reports the event,
            // it does not rewrite it.
            assert_eq!(
                read.raw, payload,
                "a processed event must still serve back the payload as posted, got {:?}",
                String::from_utf8_lossy(&read.raw)
            );
            break;
        }
        assert!(
            started.elapsed() < PROCESSED_DEADLINE,
            "event {id:?} was never processed: last status {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn a_domain_keeps_a_bounded_amount_of_lineage_events() {
    let dz = Emulator::new();
    let domain = dz.available_domain("lineage bounds").await;

    // A run event whose facets pad it towards the 300000 bytes the model admits for one
    // event (smithy_query shape="LineageEvent"), so a handful of posts reach the ceiling
    // on what one domain keeps.
    let padding = "p".repeat(250_000);
    let mut served: Vec<String> = Vec::new();
    let mut refusal: Option<Answer> = None;
    for attempt in 0..12 {
        let payload = serde_json::to_vec(&with_datasets(
            run_event(
                Some("COMPLETE"),
                &format!("0b{attempt:038}"),
                json!({
                    "namespace": "sales-etl",
                    "name": "padded-job",
                    "facets": { "documentation": { "description": padding.clone() } },
                }),
                "2026-02-03T04:05:06Z",
            ),
            vec![dataset("glue://sales", "orders")],
            vec![],
        ))
        .expect("a JSON payload serializes");
        let posted = post_event(&dz, &domain, &payload, None).await;
        if posted.status == 200 {
            served.push(posted.s("id"));
            continue;
        }
        refusal = Some(posted);
        break;
    }

    let refused = refusal.unwrap_or_else(|| {
        panic!(
            "a domain must stop taking lineage events once it is full, but {} posts of \
             {} bytes each were all served",
            served.len(),
            padding.len()
        )
    });
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (402, "ServiceQuotaExceededException"),
        "a post past what a domain keeps is refused as a quota, got {} {:?}",
        refused.status,
        refused.body
    );
    assert_eq!(
        refused.body.get("id"),
        None,
        "a refused post records nothing, so it names no event, got {:?}",
        refused.body
    );

    // The refusal stored nothing and removed nothing: every event already recorded is
    // still readable.
    let first = served
        .first()
        .expect("the first posts under the ceiling are served");
    let read = dz.call("GET", &event_path(&domain, first), None).await;
    assert_eq!(
        read.status, 200,
        "an event recorded before the ceiling must stay readable, got {} {:?}",
        read.status, read.body
    );
}

#[tokio::test]
async fn a_lineage_call_outside_a_served_domain_is_denied_and_an_unknown_event_is_a_miss() {
    let dz = Emulator::new();
    let domain = dz.available_domain("lineage scope").await;

    let payload = serde_json::to_vec(&run_event(
        Some("START"),
        "f4bf2a3b-4c5d-4e7f-8691-2233445a6b7c",
        json!({ "namespace": "sales-etl", "name": "daily-rollup" }),
        "2026-02-03T04:05:06Z",
    ))
    .expect("a JSON payload serializes");

    // A `DomainId` this store serves no domain for: well-formed, so it has passed every
    // modelled constraint, and a permission is held ON a domain, so the caller holds none
    // here.
    let unserved = "dzd_nolineagedomain";
    let posted = post_event(&dz, unserved, &payload, None).await;
    assert_eq!(
        (posted.status, posted.error_code.as_str()),
        (403, "AccessDeniedException"),
        "a post scoped to an unserved domain is denied, got {} {:?}",
        posted.status,
        posted.body
    );
    assert_eq!(
        posted.s("message"),
        "User is not permitted to perform operation: PostLineageEvent",
        "the denial must name the operation refused, got {:?}",
        posted.body
    );

    let read = dz
        .call("GET", &event_path(unserved, "abcdefgh123456"), None)
        .await;
    assert_eq!(
        (read.status, read.error_code.as_str()),
        (403, "AccessDeniedException"),
        "a read scoped to an unserved domain is denied, got {} {:?}",
        read.status,
        read.body
    );
    assert_eq!(
        read.s("message"),
        "User is not permitted to perform operation: GetLineageEvent",
        "the denial must name the operation refused, got {:?}",
        read.body
    );

    // Inside a served domain, an identifier no event was recorded under is a miss.
    let missing = dz
        .call("GET", &event_path(&domain, "zzzzzzzzzzzz99"), None)
        .await;
    assert_eq!(
        (missing.status, missing.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "an identifier naming no recorded event is a miss, got {} {:?}",
        missing.status,
        missing.body
    );
    assert!(
        !missing.s("message").contains("zzzzzzzzzzzz99"),
        "the miss must not echo the identifier asked for, got {:?}",
        missing.body
    );
}
