// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListLineageEvents`, the reporting operation that reads a
//! domain's data lineage events back out of the store.
//!
//! RULE: a listing reports the lineage events the addressed domain holds, each rendered
//! from the stored record, selected by the window `timestampAfter`/`timestampBefore` name
//! over the instant the event itself states and by the processing `processingStatus` names,
//! in one total order over that instant which `sortOrder` runs either way, in pages of at
//! most `maxResults` rows carrying a `nextToken` only while a selected event is left over
//! (smithy_query operation="ListLineageEvents"). A value outside the member set the model
//! declares for an enum member, a page size outside the modelled range and a `nextToken`
//! this service never issued are all refused as invalid input; a scope this store serves no
//! domain for is denied whatever else the request carries that the model admits.
//!
//! [`crate::lineage_events`] drives the family's posts and reads; this suite is the
//! listing. The rows of each table below differ along what the rule generalises over:
//! which instant an event states (before the epoch, at it, and after it, rendered in UTC
//! and at an offset), the order the events were POSTED in as against the order of those
//! instants, which run state the event carries, how many datasets the run read and wrote,
//! the page size, the direction, and each way a window or a filter can select none, some or
//! all of them.
//!
//! Every assertion is made on the HTTP answer alone, so a handler that answered from
//! anything other than the stored events fails here.

use crate::harness::{Answer, Emulator};
use crate::lineage_events::{
    dataset, event_path, events_path, post_event, run_event, stated_second, with_datasets,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The `LineageEventProcessingStatus` members the model publishes (SOURCE: smithy_query
/// shape="LineageEventProcessingStatus").
const PROCESSING_STATUS_VALUES: &[&str] = &["FAILED", "PROCESSING", "REQUESTED", "SUCCESS"];

/// The `SortOrder` members the model publishes (SOURCE: smithy_query shape="SortOrder").
const SORT_ORDER_VALUES: &[&str] = &["ASCENDING", "DESCENDING"];

/// The terminal status a processed event reports.
const PROCESSED: &str = "SUCCESS";

/// A GENEROUS deadline for the processing the clock owes every posted event, far longer
/// than the span the service gives one step of it, so a loaded host still reaches the
/// terminal status. The wait is for the CONDITION; this only bounds how long it is looked
/// for.
const PROCESSED_DEADLINE: Duration = Duration::from_secs(90);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One event the fixture posts: the case it stands for, the run state it carries (or none),
/// and the instant it states.
struct Row {
    case: &'static str,
    event_type: Option<&'static str>,
    event_time: &'static str,
}

/// The events the fixture posts. The rows differ along the instant they state — before the
/// epoch, at it, and after it, rendered in UTC and at an offset from it — and along the
/// `OpenLineageRunState` they carry, including stating none (SOURCE: smithy_query
/// shape="OpenLineageRunState").
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an instant before the epoch",
            event_type: Some("START"),
            event_time: "1969-07-20T20:17:40Z",
        },
        Row {
            case: "the epoch itself",
            event_type: Some("RUNNING"),
            event_time: "1970-01-01T00:00:00Z",
        },
        Row {
            case: "an instant rendered at an offset from UTC",
            event_type: Some("COMPLETE"),
            event_time: "2024-03-01T12:00:00+02:00",
        },
        Row {
            case: "an instant rendered in UTC, one hour after that one",
            event_type: Some("ABORT"),
            event_time: "2024-03-01T11:00:00Z",
        },
        Row {
            case: "a later instant, with no run state stated at all",
            event_type: None,
            event_time: "2025-06-30T23:59:59Z",
        },
        Row {
            case: "the latest instant of the fixture",
            event_type: Some("FAIL"),
            event_time: "2026-02-03T04:05:06Z",
        },
    ]
}

/// The order the fixture POSTS the rows in: not the order of the instants they state, so no
/// ordering assertion can pass on the order the events were recorded in.
const POST_ORDER: &[usize] = &[3, 0, 5, 2, 4, 1];

/// One event the fixture recorded: its case, the instant it stated and the id the post
/// minted for it.
struct Posted {
    case: &'static str,
    event_time: &'static str,
    id: String,
}

/// The payload of row `index`: an OpenLineage run event whose job and run name the row, with
/// the datasets of the run on every other row so the reported summary has both a listing
/// with datasets and one without.
fn payload(index: usize, row: &Row) -> Vec<u8> {
    let job = json!({
        "namespace": "lineage-listing",
        "name": format!("job-{index}"),
    });
    let event = run_event(
        row.event_type,
        &format!("run-{index}"),
        job,
        row.event_time,
    );
    let event = if index.is_multiple_of(2) {
        with_datasets(
            event,
            vec![dataset("warehouse", &format!("input-{index}"))],
            vec![dataset("warehouse", &format!("output-{index}"))],
        )
    } else {
        event
    };
    serde_json::to_vec(&event).expect("a JSON payload serializes")
}

/// One `ListLineageEvents` call against `domain`, carrying `query` as its query string.
async fn list(dz: &Emulator, domain: &str, query: &str) -> Answer {
    dz.call("GET", &format!("{}{query}", events_path(domain)), None)
        .await
}

/// The rows of a listing, in the order it reported them.
fn items(body: &Value) -> Vec<Value> {
    body.get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `id` of every row of a listing, in the order it reported them.
fn listed_ids(body: &Value) -> Vec<String> {
    items(body)
        .iter()
        .map(|row| {
            row.get("id")
                .and_then(Value::as_str)
                .unwrap_or("<absent>")
                .to_string()
        })
        .collect()
}

/// The `nextToken` a listing answered with, if it carried one.
fn next_token(body: &Value) -> Option<String> {
    body.get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The epoch second a reported row states its `eventTime` at: restJson1 puts a plain
/// timestamp in a body on the wire as an epoch-second number.
fn row_second(row: &Value) -> i64 {
    row.get("eventTime")
        .and_then(Value::as_f64)
        .map_or(i64::MIN, |secs| secs as i64)
}

/// `at` as the `date-time` string a `@httpQuery` timestamp is carried as — the format
/// Smithy defaults a query binding to.
fn query_instant(at: i64) -> String {
    ::aws_smithy_types::DateTime::from_secs(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("an epoch second formats as a date-time")
}

/// A domain holding one event per row, posted in [`POST_ORDER`]. Answers the domain and the
/// recorded events ordered by the instant each one STATES, ascending — the order the
/// listing has to report them in.
async fn fixture(dz: &Emulator, name: &str) -> (String, Vec<Posted>) {
    let domain = dz.available_domain(name).await;
    let rows = rows();
    let mut posted: Vec<Posted> = Vec::new();
    for index in POST_ORDER {
        let row = &rows[*index];
        let answer = post_event(dz, &domain, &payload(*index, row), None).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: posting the fixture's event expected 200, got {} {:?}",
            row.case, answer.status, answer.body
        );
        posted.push(Posted {
            case: row.case,
            event_time: row.event_time,
            id: answer.s("id"),
        });
    }
    posted.sort_by_key(|event| stated_second(event.event_time));
    (domain, posted)
}

/// Look again until every event of `expected` is listed in the terminal processing status,
/// or a generous deadline passes. Waits for the CONDITION the clock owes, never for a fixed
/// time.
async fn await_every_event_processed(dz: &Emulator, domain: &str, expected: &[String]) {
    let started = Instant::now();
    loop {
        let answer = list(dz, domain, &format!("?processingStatus={PROCESSED}")).await;
        if answer.status == 200 && listed_ids(&answer.body).len() == expected.len() {
            return;
        }
        assert!(
            started.elapsed() < PROCESSED_DEADLINE,
            "the domain's {} events were never all listed as {PROCESSED}: last answer {} {:?}",
            expected.len(),
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn the_listing_runs_over_the_instants_the_events_state_in_either_direction() {
    let dz = Emulator::new();
    let (domain, events) = fixture(&dz, "lineage-listing-order").await;
    let ascending: Vec<String> = events.iter().map(|event| event.id.clone()).collect();
    let descending: Vec<String> = ascending.iter().rev().cloned().collect();

    // A request naming no order, and each member of `SortOrder`: the unordered listing runs
    // the same way as the ascending one, and `DESCENDING` is that same sequence backwards.
    for (case, query, expected) in [
        ("no sortOrder at all", String::new(), &ascending),
        ("sortOrder=ASCENDING", "?sortOrder=ASCENDING".to_string(), &ascending),
        (
            "sortOrder=DESCENDING",
            "?sortOrder=DESCENDING".to_string(),
            &descending,
        ),
    ] {
        let answer = list(&dz, &domain, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            &listed_ids(&answer.body),
            expected,
            "case {case:?}: expected the events in the order of the instants they state, \
             got {:?}",
            answer.body
        );
        assert!(
            next_token(&answer.body).is_none(),
            "case {case:?}: a listing that reported every event expected no token, got {:?}",
            answer.body
        );
    }

    // Each row reports the instant its own payload stated, and the domain it was recorded
    // in, so the order above is the order of instants the listing itself reports.
    let answer = list(&dz, &domain, "").await;
    let reported = items(&answer.body);
    for (event, row) in events.iter().zip(reported.iter()) {
        assert_eq!(
            row_second(row),
            stated_second(event.event_time),
            "case {:?}: the row expected the instant the payload stated ({:?}), got {row:?}",
            event.case,
            event.event_time
        );
        assert_eq!(
            row.get("domainId").and_then(Value::as_str),
            Some(domain.as_str()),
            "case {:?}: the row expected the domain the event is in, got {row:?}",
            event.case
        );
    }
    let instants: Vec<i64> = reported.iter().map(row_second).collect();
    assert!(
        instants.windows(2).all(|pair| pair[0] <= pair[1]),
        "the unordered listing expected ascending instants, got {instants:?}"
    );
}

#[tokio::test]
async fn every_page_size_walks_the_listing_exactly_once() {
    let dz = Emulator::new();
    let (domain, events) = fixture(&dz, "lineage-listing-paging").await;
    let ascending: Vec<String> = events.iter().map(|event| event.id.clone()).collect();
    let descending: Vec<String> = ascending.iter().rev().cloned().collect();

    // Every page size from one row to more rows than the domain holds, plus the top of the
    // modelled range, in both directions: whichever it is, the pages together are the
    // listing, each event reported exactly once.
    for (order, expected) in [("ASCENDING", &ascending), ("DESCENDING", &descending)] {
        for page_size in [1usize, 2, 3, 5, 6, 7, 50] {
            let mut walked: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0usize;
            loop {
                let query = match &token {
                    Some(token) => {
                        format!("?sortOrder={order}&maxResults={page_size}&nextToken={token}")
                    }
                    None => format!("?sortOrder={order}&maxResults={page_size}"),
                };
                let answer = list(&dz, &domain, &query).await;
                assert_eq!(
                    answer.status, 200,
                    "case {order} at page size {page_size}, page {pages}: expected 200, \
                     got {} {:?}",
                    answer.status, answer.body
                );
                let ids = listed_ids(&answer.body);
                assert!(
                    ids.len() <= page_size,
                    "case {order} at page size {page_size}, page {pages}: expected at most \
                     {page_size} rows, got {ids:?}"
                );
                token = next_token(&answer.body);
                assert!(
                    token.is_none() || ids.len() == page_size,
                    "case {order} at page size {page_size}, page {pages}: a token came with \
                     a short page {ids:?}"
                );
                walked.extend(ids);
                pages += 1;
                assert!(
                    pages <= expected.len() + 1,
                    "case {order} at page size {page_size}: the pages never ran out after \
                     {pages} of them, walked {walked:?}"
                );
                if token.is_none() {
                    break;
                }
            }
            assert_eq!(
                &walked, expected,
                "case {order} at page size {page_size}: walking the pages expected the \
                 listing's own order, got {walked:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_window_and_the_status_narrow_the_listing_jointly() {
    let dz = Emulator::new();
    let (domain, events) = fixture(&dz, "lineage-listing-window").await;
    let ascending: Vec<String> = events.iter().map(|event| event.id.clone()).collect();
    // The statuses the cases below name are asserted once the clock has carried every event
    // to its TERMINAL status, which cannot drift under the cases while they run.
    await_every_event_processed(&dz, &domain, &ascending).await;
    let at = |index: usize| stated_second(events[index].event_time);
    let every: Vec<usize> = (0..events.len()).collect();

    for (case, after, before, status, expect) in [
        ("no bound and no status at all", None, None, None, every.clone()),
        (
            "timestampAfter at the instant one event states",
            Some(at(2)),
            None,
            None,
            vec![2, 3, 4, 5],
        ),
        (
            "timestampBefore at that same instant",
            None,
            Some(at(2)),
            None,
            vec![0, 1, 2],
        ),
        (
            "a window between two stated instants",
            Some(at(2)),
            Some(at(4)),
            None,
            vec![2, 3, 4],
        ),
        (
            "a window of one instant",
            Some(at(3)),
            Some(at(3)),
            None,
            vec![3],
        ),
        (
            "a window one second inside both of those ends",
            Some(at(2) + 1),
            Some(at(4) - 1),
            None,
            vec![3],
        ),
        (
            "the instant before the epoch as the lower bound",
            Some(at(0)),
            None,
            None,
            every.clone(),
        ),
        (
            "a window that ends before the earliest event",
            None,
            Some(at(0) - 1),
            None,
            vec![],
        ),
        (
            "bounds that cross",
            Some(at(4)),
            Some(at(1)),
            None,
            vec![],
        ),
        (
            "the status every processed event has reached",
            None,
            None,
            Some(PROCESSED),
            every.clone(),
        ),
        (
            "that status inside a window",
            Some(at(3)),
            None,
            Some(PROCESSED),
            vec![3, 4, 5],
        ),
        (
            "a status no event of the domain is in",
            None,
            None,
            Some("REQUESTED"),
            vec![],
        ),
        (
            "another status no event of the domain is in",
            None,
            None,
            Some("FAILED"),
            vec![],
        ),
        (
            "a status no event is in, inside a window that holds events",
            Some(at(0)),
            Some(at(5)),
            Some("PROCESSING"),
            vec![],
        ),
    ] {
        let mut query: Vec<String> = Vec::new();
        if let Some(after) = after {
            query.push(format!("timestampAfter={}", query_instant(after)));
        }
        if let Some(before) = before {
            query.push(format!("timestampBefore={}", query_instant(before)));
        }
        if let Some(status) = status {
            query.push(format!("processingStatus={status}"));
        }
        let query = if query.is_empty() {
            String::new()
        } else {
            format!("?{}", query.join("&"))
        };
        let answer = list(&dz, &domain, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?} ({query}): expected 200, got {} {:?}",
            answer.status, answer.body
        );
        let expected: Vec<String> = expect.iter().map(|index| ascending[*index].clone()).collect();
        assert_eq!(
            listed_ids(&answer.body),
            expected,
            "case {case:?} ({query}): expected {expected:?}, got {:?}",
            answer.body
        );
        assert!(
            next_token(&answer.body).is_none(),
            "case {case:?}: a page that reported every selected event expected no token, \
             got {:?}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_listing_reports_only_the_addressed_domains_events() {
    let dz = Emulator::new();
    let (first, first_events) = fixture(&dz, "lineage-listing-scope-one").await;
    let (second, second_events) = fixture(&dz, "lineage-listing-scope-two").await;

    for (domain, own, other) in [
        (&first, &first_events, &second_events),
        (&second, &second_events, &first_events),
    ] {
        let answer = list(&dz, domain, "").await;
        assert_eq!(
            answer.status, 200,
            "listing {domain}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        let reported = listed_ids(&answer.body);
        let expected: Vec<String> = own.iter().map(|event| event.id.clone()).collect();
        assert_eq!(
            reported, expected,
            "listing {domain}: expected its own events {expected:?}, got {:?}",
            answer.body
        );
        for event in other.iter() {
            assert!(
                !reported.contains(&event.id),
                "listing {domain}: reported {}, which belongs to the other domain: {:?}",
                event.id,
                answer.body
            );
        }
    }

    // A domain of its own, holding no event at all: an empty page, not a refusal.
    let empty_domain = dz.available_domain("lineage-listing-scope-empty").await;
    let empty = list(&dz, &empty_domain, "").await;
    assert_eq!(
        (empty.status, listed_ids(&empty.body)),
        (200, Vec::<String>::new()),
        "a domain holding no lineage event expected an empty page, got {} {:?}",
        empty.status,
        empty.body
    );
    assert!(
        next_token(&empty.body).is_none(),
        "an empty page expected no token, got {:?}",
        empty.body
    );
}

#[tokio::test]
async fn a_listed_row_describes_the_event_its_own_reader_serves() {
    let dz = Emulator::new();
    let (domain, events) = fixture(&dz, "lineage-listing-rows").await;
    let ascending: Vec<String> = events.iter().map(|event| event.id.clone()).collect();
    // Compared once the processing of every event is terminal, so the status the listing
    // reports and the status its reader reports cannot differ by a step of the clock.
    await_every_event_processed(&dz, &domain, &ascending).await;

    let answer = list(&dz, &domain, "").await;
    assert_eq!(
        answer.status, 200,
        "the listing expected 200, got {} {:?}",
        answer.status, answer.body
    );
    let reported = items(&answer.body);
    assert_eq!(
        reported.len(),
        events.len(),
        "the listing expected every event of the domain, got {:?}",
        answer.body
    );

    for (index, (event, row)) in events.iter().zip(reported.iter()).enumerate() {
        let case = event.case;
        let read = dz.call("GET", &event_path(&domain, &event.id), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the listed event must be readable, got {} {:?}",
            read.status, read.body
        );
        for (member, listed, served) in [
            ("id", row.get("id").and_then(Value::as_str), read.h("id")),
            (
                "domainId",
                row.get("domainId").and_then(Value::as_str),
                read.h("domain-id"),
            ),
            (
                "createdBy",
                row.get("createdBy").and_then(Value::as_str),
                read.h("created-by"),
            ),
            (
                "processingStatus",
                row.get("processingStatus").and_then(Value::as_str),
                read.h("processing-status"),
            ),
        ] {
            assert_eq!(
                listed,
                Some(served.as_str()),
                "case {case:?}: the listed {member} must be the one the reader serves, \
                 got {row:?}"
            );
        }
        let status = row
            .get("processingStatus")
            .and_then(Value::as_str)
            .unwrap_or("<absent>");
        assert!(
            PROCESSING_STATUS_VALUES.contains(&status),
            "case {case:?}: the reported processingStatus must be a modelled member, \
             got {status:?}"
        );
        assert!(
            row.get("createdAt").and_then(Value::as_f64).is_some(),
            "case {case:?}: the row must report when the event was recorded, got {row:?}"
        );

        // The summary reports what the service read out of the payload: the run, the job it
        // belongs to, and the datasets the run read and wrote.
        let summary = row
            .get("eventSummary")
            .and_then(|summary| summary.get("openLineageRunEventSummary"))
            .cloned()
            .unwrap_or(Value::Null);
        let posted_index = rows()
            .iter()
            .position(|candidate| candidate.case == case)
            .expect("every listed event is one of the fixture's rows");
        assert_eq!(
            summary.get("runId").and_then(Value::as_str),
            Some(format!("run-{posted_index}").as_str()),
            "case {case:?}: the summary must report the run the payload named, got {summary:?}"
        );
        assert_eq!(
            summary
                .get("job")
                .and_then(|job| job.get("name"))
                .and_then(Value::as_str),
            Some(format!("job-{posted_index}").as_str()),
            "case {case:?}: the summary must report the job the payload named, got {summary:?}"
        );
        let expected_type = rows()[posted_index].event_type;
        assert_eq!(
            summary.get("eventType").and_then(Value::as_str),
            expected_type,
            "case {case:?}: the summary must report the run state the payload stated, \
             got {summary:?}"
        );
        let datasets = |member: &str| -> Vec<String> {
            summary
                .get(member)
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .map(|entry| {
                            entry
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("<absent>")
                                .to_string()
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let expected_datasets = if posted_index.is_multiple_of(2) {
            (
                vec![format!("input-{posted_index}")],
                vec![format!("output-{posted_index}")],
            )
        } else {
            (Vec::new(), Vec::new())
        };
        assert_eq!(
            (datasets("inputs"), datasets("outputs")),
            expected_datasets,
            "case {case:?}: the summary must report the datasets the run read and wrote, \
             got {summary:?}"
        );
        assert_eq!(
            row_second(row),
            stated_second(event.event_time),
            "row {index} ({case:?}): the listed eventTime must be the stated instant"
        );
    }
}

/// One listing request that carries something the model does not admit, and the answer it
/// must get.
struct RefusalCase {
    label: &'static str,
    query: String,
    /// `None` when the request is admitted and answers a page.
    refused: Option<(u16, &'static str)>,
}

#[tokio::test]
async fn a_listing_carrying_what_the_model_does_not_admit_is_refused() {
    let dz = Emulator::new();
    let (domain, events) = fixture(&dz, "lineage-listing-refusals").await;

    let mut cases: Vec<RefusalCase> = Vec::new();
    // Every member of each enum the listing takes is admitted — including the ones no event
    // of the domain is in, which select nothing rather than failing.
    for status in PROCESSING_STATUS_VALUES {
        cases.push(RefusalCase {
            label: "a processingStatus the model declares",
            query: format!("?processingStatus={status}"),
            refused: None,
        });
    }
    for order in SORT_ORDER_VALUES {
        cases.push(RefusalCase {
            label: "a sortOrder the model declares",
            query: format!("?sortOrder={order}"),
            refused: None,
        });
    }
    // The published bounds of the modelled `maxResults` range (min 1, max 50; SOURCE:
    // smithy_query operation="ListLineageEvents"), then one step past each of them.
    for named in ["1", "50"] {
        cases.push(RefusalCase {
            label: "a page size at a published bound",
            query: format!("?maxResults={named}"),
            refused: None,
        });
    }
    for named in ["0", "51", "-1"] {
        cases.push(RefusalCase {
            label: "a page size outside the modelled range",
            query: format!("?maxResults={named}"),
            refused: Some((400, "ValidationException")),
        });
    }
    for named in ["PROCESSED", "success", ""] {
        cases.push(RefusalCase {
            label: "a processingStatus the model does not declare",
            query: format!("?processingStatus={named}"),
            refused: Some((400, "ValidationException")),
        });
    }
    for named in ["SIDEWAYS", "ascending", "DESC"] {
        cases.push(RefusalCase {
            label: "a sortOrder the model does not declare",
            query: format!("?sortOrder={named}"),
            refused: Some((400, "ValidationException")),
        });
    }
    // A `nextToken` this service never issued satisfies `PaginationToken`'s modelled length
    // (1..8192), so only the service can decide it: not hex at all, hex of an odd length,
    // and the longest value the length admits.
    for named in ["notatoken".to_string(), "abc".to_string(), "a".repeat(8192)] {
        cases.push(RefusalCase {
            label: "a nextToken this service never issued",
            query: format!("?nextToken={named}"),
            refused: Some((400, "ValidationException")),
        });
    }

    for case in cases {
        let answer = list(&dz, &domain, &case.query).await;
        let label = case.label;
        let query = &case.query;
        match case.refused {
            Some((status, code)) => assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (status, code),
                "case {label:?} ({query}): expected the modelled refusal, got {} {:?}",
                answer.status,
                answer.body
            ),
            None => {
                assert_eq!(
                    answer.status, 200,
                    "case {label:?} ({query}): expected 200, got {} {:?}",
                    answer.status, answer.body
                );
                assert!(
                    listed_ids(&answer.body).len() <= events.len(),
                    "case {label:?} ({query}): expected at most the domain's own events, \
                     got {:?}",
                    answer.body
                );
            }
        }
    }

    // And a scope this store serves no domain for is DENIED, before the service's own
    // checks: every member of these requests satisfies its modelled constraints, so nothing
    // refuses them earlier, and the identifier satisfies `DomainId`'s modelled pattern.
    for (scope_case, query) in [
        ("no other member", String::new()),
        ("a sortOrder the model declares", "?sortOrder=DESCENDING".to_string()),
        (
            "a page size at a published bound",
            "?maxResults=1".to_string(),
        ),
        ("a nextToken this service never issued", "?nextToken=notatoken".to_string()),
    ] {
        let answer = list(&dz, "dzd_nolineagelistdomain", &query).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (403, "AccessDeniedException"),
            "case {scope_case:?}: a listing of an unserved domain expected the modelled \
             denial, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body.get("message").and_then(Value::as_str),
            Some("User is not permitted to perform operation: ListLineageEvents"),
            "case {scope_case:?}: the denial must name only the operation, got {:?}",
            answer.body
        );
    }
}
