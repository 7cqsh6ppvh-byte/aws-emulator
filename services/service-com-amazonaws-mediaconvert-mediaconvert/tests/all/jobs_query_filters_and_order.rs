// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the three rules a jobs query's filter list and its answer
//! obey, each asserted over a table that spans what the rule generalises over rather than
//! the one request it was noticed at:
//!
//! 1. every value of the `queue` filter key is a REFERENCE to a queue resource ("queue -
//!    Your Queue's name or ARN"), so it is resolved against the account's queues before
//!    the query is started and a value resolving to nothing refuses the WHOLE query with
//!    the member-naming 404 — whichever form it came in, and whatever its neighbours in
//!    the same `Values` array resolve to;
//! 2. the keys of ONE filter list narrow together: a job is matched only when it satisfies
//!    every key the list names, one key by ANY of the values it was paired with ("Note
//!    that MediaConvert queries jobs using OR logic", over that key's `Values` array);
//! 3. the matches are reported newest-first — by descending creation time — whichever
//!    `Order` the request carried, and the `nextToken` pages walk that one sequence.
//!
//! Every case drives the real restJson1 wire path through the crate's one test harness, so
//! what is asserted is the bytes a client would see, never an internal call.
//!
//! The rest of the jobs query — its asynchronous status, the page it reports whole, the
//! `JobsQueryFilterKey` catalogue and the store's ceilings — is `tests/all/jobs_query.rs`.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_mediaconvert_mediaconvert::state::not_found_message;
use service_com_amazonaws_mediaconvert_mediaconvert::ComAmazonawsMediaconvertMediaconvertState;

use super::job_lifecycle::{queue_arn, settings, Emulator, Reply, ROLE};
use super::job_search::job_ids;
// Posting a query, pinning its completion span and waiting past it are the jobs query
// suite's own helpers, reused here rather than copied.
use super::jobs_query::{pin_query_span, run_query, start_query, SHORT_QUERY};

/// The queues this suite creates: two that hold jobs, and one that is deleted before the
/// queries run, so a reference to it resolves to nothing the same way a name nobody ever
/// created does.
const QUEUE_EAST: &str = "filters-east";
const QUEUE_WEST: &str = "filters-west";
const QUEUE_DELETED: &str = "filters-deleted";

/// A name no queue of the account carries, in either reference form.
const QUEUE_NEVER: &str = "filters-never-created";

/// Create one queue, failing the case if the fixture itself could not be set up.
async fn create_queue(emulator: &Emulator, name: &str) {
    let created = emulator.create_queue(json!({ "name": name })).await;
    assert_eq!(
        created.status, 201,
        "the fixture queue {name:?} must be created: got {} with body {}",
        created.status, created.body
    );
}

/// Submit one job to `queue` reading `file_input`, and answer its id.
async fn create_job(emulator: &Emulator, queue: &str, file_input: &str, modifier: &str) -> String {
    let created = emulator
        .create_job(json!({
            "role": ROLE,
            "queue": queue,
            "settings": settings(file_input, modifier)
        }))
        .await;
    assert_eq!(
        created.status, 201,
        "the fixture job {modifier:?} on {queue:?} must be created: got {} with body {}",
        created.status, created.body
    );
    created.string("/job/id")
}

/// How many jobs queries the store holds — read to prove a refused request started none.
fn stored_queries(emulator: &Emulator) -> usize {
    emulator
        .engine
        .state::<ComAmazonawsMediaconvertMediaconvertState>()
        .lock()
        .jobs_queries
        .len()
}

/// Assert `reply` is the modelled 404 for a queue reference that resolved to nothing, and
/// that it started no query.
fn assert_queue_not_found(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 404,
        "case {case:?}: expected HTTP 404, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type.as_deref(),
        Some("NotFoundException"),
        "case {case:?}: expected NotFoundException, got {:?} with body {}",
        reply.error_type,
        reply.body
    );
    assert_eq!(
        reply.string("/message"),
        not_found_message("queue"),
        "case {case:?}: expected the refusal to name the filter key the reference arrived \
         under, got body {}",
        reply.body
    );
    assert!(
        reply.at("/id").is_null(),
        "case {case:?}: a refused query must answer no id, got {}",
        reply.body
    );
}

/// Rule 1: `StartJobsQuery` resolves every value of a `queue` filter before it starts the
/// query, so a value naming no queue the account holds refuses the whole query with
/// `NotFoundException` naming the filter key.
///
/// The refused rows differ along WHY the reference resolves to nothing (a queue deleted
/// after it held the jobs, a name nobody ever created), the FORM it came in (a name, that
/// queue's ARN), its POSITION among values that do resolve (alone, before, after, among
/// two) and whether the list carries another key beside it — so no row's shape is what the
/// refusal keys on. The accepted rows beside them pin the boundary: every value resolving
/// starts the query and reports the jobs those queues hold, and the keys whose values are
/// job details rather than resource references are never looked up at all.
#[tokio::test]
async fn every_value_of_a_queue_filter_is_resolved_before_the_query_starts() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    for name in [QUEUE_EAST, QUEUE_WEST, QUEUE_DELETED] {
        create_queue(&emulator, name).await;
    }
    let east = create_job(&emulator, QUEUE_EAST, "s3://example-bucket/in/east.mp4", "_e").await;
    let west = create_job(&emulator, QUEUE_WEST, "s3://example-bucket/in/west.mov", "_w").await;

    // The queue is deleted while it holds no job, and queue state then reports it gone —
    // the same lookup every reader of a queue reference makes.
    let deleted = emulator
        .send("DELETE", &format!("/2017-08-29/queues/{QUEUE_DELETED}"), None)
        .await;
    assert_eq!(
        deleted.status, 202,
        "the fixture queue must be deleted: got {} with body {}",
        deleted.status, deleted.body
    );
    let gone = emulator.get_queue(QUEUE_DELETED).await;
    assert_eq!(
        gone.status, 404,
        "case GetQueue on the deleted queue: expected HTTP 404, got {} with body {}",
        gone.status, gone.body
    );

    let before = stored_queries(&emulator);

    let refused: Vec<(&str, Value)> = vec![
        (
            "a queue deleted before the query, by name",
            json!({ "filterList": [{ "key": "queue", "values": [QUEUE_DELETED] }] }),
        ),
        (
            "a queue deleted before the query, by ARN",
            json!({ "filterList": [{ "key": "queue", "values": [queue_arn(QUEUE_DELETED)] }] }),
        ),
        (
            "a name no queue was ever created under",
            json!({ "filterList": [{ "key": "queue", "values": [QUEUE_NEVER] }] }),
        ),
        (
            "the ARN of a queue nobody created",
            json!({ "filterList": [{ "key": "queue", "values": [queue_arn(QUEUE_NEVER)] }] }),
        ),
        (
            "an unknown name after a live one",
            json!({ "filterList": [{ "key": "queue", "values": [QUEUE_EAST, QUEUE_NEVER] }] }),
        ),
        (
            "an unknown name before a live one",
            json!({ "filterList": [{ "key": "queue", "values": [QUEUE_NEVER, QUEUE_EAST] }] }),
        ),
        (
            "a deleted queue's ARN among two live names",
            json!({ "filterList": [{
                "key": "queue",
                "values": [QUEUE_EAST, queue_arn(QUEUE_DELETED), QUEUE_WEST]
            }] }),
        ),
        (
            "an unknown queue beside a filter on another key",
            json!({ "filterList": [
                { "key": "queue", "values": [QUEUE_NEVER] },
                { "key": "status", "values": ["SUBMITTED"] }
            ] }),
        ),
        (
            "an unknown queue after a filter on another key",
            json!({ "filterList": [
                { "key": "fileInput", "values": [".mp4"] },
                { "key": "queue", "values": [QUEUE_NEVER] }
            ] }),
        ),
        (
            "an unknown queue in a query that also pages",
            json!({
                "maxResults": 1,
                "filterList": [{ "key": "queue", "values": [QUEUE_NEVER] }]
            }),
        ),
    ];

    for (case, body) in refused {
        let reply = start_query(&emulator, body.clone()).await;
        assert_queue_not_found(&format!("{case} ({body})"), &reply);
    }

    // None of the refusals started a query: the reference is resolved before any state is
    // written.
    let after = stored_queries(&emulator);
    assert_eq!(
        after, before,
        "a refused StartJobsQuery must store no query: the store held {before} before the \
         refusals and {after} after them"
    );

    // The boundary: a list every value of which resolves is served, and reports the jobs of
    // the queues it named.
    let accepted: Vec<(&str, Value, Vec<&String>)> = vec![
        (
            "one live queue, by name",
            json!({ "filterList": [{ "key": "queue", "values": [QUEUE_EAST] }] }),
            vec![&east],
        ),
        (
            "one live queue, by ARN",
            json!({ "filterList": [{ "key": "queue", "values": [queue_arn(QUEUE_WEST)] }] }),
            vec![&west],
        ),
        (
            "both live queues, one by name and one by ARN",
            json!({ "filterList": [{
                "key": "queue",
                "values": [QUEUE_EAST, queue_arn(QUEUE_WEST)]
            }] }),
            vec![&east, &west],
        ),
        (
            "a live queue beside a filter on another key",
            json!({ "filterList": [
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "status", "values": ["SUBMITTED"] }
            ] }),
            vec![&east],
        ),
    ];

    for (case, body, expected) in accepted {
        let results = run_query(&emulator, body.clone()).await;
        let actual: BTreeSet<String> = job_ids(&results).into_iter().collect();
        let expected: BTreeSet<String> = expected.into_iter().cloned().collect();
        assert_eq!(
            actual, expected,
            "case {case:?} ({body}): expected the jobs {expected:?}, got {actual:?} from \
             body {}",
            results.body
        );
    }

    // Only `queue` names a resource: every other key compares a job DETAIL, so a value no
    // job carries narrows to no job rather than being looked up and refused. The rows are
    // the other seven keys of the catalogue
    // (`smithy_query(query="doc",shape="JobsQueryFilter",member="Key")`).
    for (key, value) in [
        ("status", "PROGRESSING"),
        ("fileInput", "no-such-input"),
        ("jobEngineVersionRequested", "2019-01-01"),
        ("jobEngineVersionUsed", "2019-01-01"),
        ("audioCodec", "FLAC"),
        ("videoCodec", "VP9"),
        ("errorCode", "9999"),
    ] {
        let case = format!("the key {key:?} with a value no job carries ({value:?})");
        let results = run_query(
            &emulator,
            json!({ "filterList": [{ "key": key, "values": [value] }] }),
        )
        .await;
        let actual = job_ids(&results);
        assert!(
            actual.is_empty(),
            "case {case:?}: expected no job, got {actual:?} from body {}",
            results.body
        );
    }
}

/// One row of the filter-list table: the list a request carries and the jobs it leaves.
struct Row {
    case: &'static str,
    filter_list: Value,
    expected: BTreeSet<String>,
}

/// Rule 2: the keys of one filter list narrow TOGETHER, while the values of one key are an
/// OR.
///
/// The rows differ along the number of keys (one, two, three), the number of values per key
/// (one, several), whether the keys overlap on a job (a job each key keeps, a job only one
/// of them keeps, no job at all), and which keys are paired — so the rule cannot hold for
/// the pair one request happened to name and fail for another.
#[tokio::test]
async fn the_keys_of_one_filter_list_narrow_together() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    for name in [QUEUE_EAST, QUEUE_WEST] {
        create_queue(&emulator, name).await;
    }

    // Two queues, two inputs and two statuses, so every pair of keys has a row that
    // overlaps on one job and a row that overlaps on none.
    let east_submitted =
        create_job(&emulator, QUEUE_EAST, "s3://example-bucket/in/east.mp4", "_es").await;
    let east_canceled =
        create_job(&emulator, QUEUE_EAST, "s3://example-bucket/archive/east.mov", "_ec").await;
    let west_submitted =
        create_job(&emulator, QUEUE_WEST, "s3://example-bucket/in/west.mov", "_ws").await;
    let canceled = emulator.cancel_job(&east_canceled).await;
    assert_eq!(
        canceled.status, 202,
        "the fixture job must be cancelled: got {} with body {}",
        canceled.status, canceled.body
    );

    let rows = vec![
        // One key is the narrowing that key states, and its values are an OR.
        Row {
            case: "one key, one value",
            filter_list: json!([{ "key": "queue", "values": [QUEUE_EAST] }]),
            expected: BTreeSet::from([east_submitted.clone(), east_canceled.clone()]),
        },
        Row {
            case: "one key, two values",
            filter_list: json!([{ "key": "queue", "values": [QUEUE_EAST, QUEUE_WEST] }]),
            expected: BTreeSet::from([
                east_submitted.clone(),
                east_canceled.clone(),
                west_submitted.clone(),
            ]),
        },
        // Two keys, overlapping on one job.
        Row {
            case: "a queue and the status one of its jobs is in",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "status", "values": ["SUBMITTED"] }
            ]),
            expected: BTreeSet::from([east_submitted.clone()]),
        },
        Row {
            case: "a queue and the status its other job is in",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "status", "values": ["CANCELED"] }
            ]),
            expected: BTreeSet::from([east_canceled.clone()]),
        },
        // Two keys no single job satisfies: the answer is an empty page, not the union.
        Row {
            case: "a queue and an input only another queue's job reads",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "fileInput", "values": ["west"] }
            ]),
            expected: BTreeSet::new(),
        },
        Row {
            case: "a queue and a status no job of it is in",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_WEST] },
                { "key": "status", "values": ["CANCELED"] }
            ]),
            expected: BTreeSet::new(),
        },
        Row {
            case: "an input and a status no job reading it is in",
            filter_list: json!([
                { "key": "fileInput", "values": [".mov"] },
                { "key": "status", "values": ["PROGRESSING"] }
            ]),
            expected: BTreeSet::new(),
        },
        // A key no job satisfies at all empties the page, whatever the other keys keep.
        Row {
            case: "a queue holding two jobs and a status no job is in",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST, QUEUE_WEST] },
                { "key": "status", "values": ["COMPLETE"] }
            ]),
            expected: BTreeSet::new(),
        },
        // The OR inside one key, under the AND across keys.
        Row {
            case: "two queues and one status",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST, QUEUE_WEST] },
                { "key": "status", "values": ["SUBMITTED"] }
            ]),
            expected: BTreeSet::from([east_submitted.clone(), west_submitted.clone()]),
        },
        Row {
            case: "one queue and two statuses",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "status", "values": ["SUBMITTED", "CANCELED"] }
            ]),
            expected: BTreeSet::from([east_submitted.clone(), east_canceled.clone()]),
        },
        // Three keys at once, which one job satisfies and which none does.
        Row {
            case: "three keys, which one job satisfies",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "status", "values": ["SUBMITTED"] },
                { "key": "fileInput", "values": ["/in/"] }
            ]),
            expected: BTreeSet::from([east_submitted.clone()]),
        },
        Row {
            case: "three keys, which no job satisfies",
            filter_list: json!([
                { "key": "queue", "values": [QUEUE_EAST] },
                { "key": "status", "values": ["CANCELED"] },
                { "key": "fileInput", "values": ["/in/"] }
            ]),
            expected: BTreeSet::new(),
        },
        // A pair of keys naming no queue at all, so the rule is not about the queue key.
        Row {
            case: "an input and a status one job reading it is in",
            filter_list: json!([
                { "key": "fileInput", "values": [".mov"] },
                { "key": "status", "values": ["SUBMITTED"] }
            ]),
            expected: BTreeSet::from([west_submitted.clone()]),
        },
    ];

    for row in rows {
        let body = json!({ "filterList": row.filter_list });
        let results = run_query(&emulator, body.clone()).await;
        let actual: BTreeSet<String> = job_ids(&results).into_iter().collect();
        assert_eq!(
            actual, row.expected,
            "case {:?} ({body}): expected the jobs {:?}, got {actual:?} from body {}",
            row.case, row.expected, results.body
        );
    }
}

/// Rule 3: the matches come back newest-first whichever `Order` the request carried, and
/// the `nextToken` pages walk that one sequence.
///
/// The rows are the three forms the member comes in — absent, `ASCENDING`, `DESCENDING` —
/// each walked over every page size from one match per page up to one page holding them
/// all, so the ordering is asserted both on a single full page and across the cursor.
#[tokio::test]
async fn the_matches_are_newest_first_whatever_order_was_asked_for() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    create_queue(&emulator, QUEUE_EAST).await;

    // Created oldest-first, so the expected answer is the reverse of this list.
    let mut created = Vec::new();
    for index in 0..3u8 {
        created.push(
            create_job(
                &emulator,
                QUEUE_EAST,
                &format!("s3://example-bucket/in/clip-{index}.mp4"),
                &format!("_{index}"),
            )
            .await,
        );
    }
    let newest_first: Vec<String> = created.iter().rev().cloned().collect();

    for order in [None, Some("ASCENDING"), Some("DESCENDING")] {
        let label = order.unwrap_or("no order");

        // One page holding every match.
        let mut body = json!({ "filterList": [{ "key": "queue", "values": [QUEUE_EAST] }] });
        if let Some(order) = order {
            body["order"] = json!(order);
        }
        let results = run_query(&emulator, body.clone()).await;
        let reported = job_ids(&results);
        assert_eq!(
            reported, newest_first,
            "case {label:?}, one page: expected {newest_first:?}, got {reported:?} from \
             body {}",
            results.body
        );

        // The same sequence walked a page at a time, at every page size the three matches
        // can be cut into.
        for page_size in 1..=3usize {
            let mut walked: Vec<String> = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let mut paged = body.clone();
                paged["maxResults"] = json!(page_size);
                if let Some(token) = cursor.as_deref() {
                    paged["nextToken"] = json!(token);
                }
                let results = run_query(&emulator, paged).await;
                let page = job_ids(&results);
                assert!(
                    page.len() <= page_size,
                    "case {label:?}, maxResults={page_size}: a page holds at most \
                     {page_size} jobs, got {page:?}"
                );
                let expected_page: Vec<String> = newest_first
                    [walked.len()..(walked.len() + page_size).min(newest_first.len())]
                    .to_vec();
                assert_eq!(
                    page, expected_page,
                    "case {label:?}, maxResults={page_size}: expected the page \
                     {expected_page:?} after {walked:?}, got {page:?} from body {}",
                    results.body
                );
                walked.extend(page);
                match results.at("/nextToken").as_str() {
                    Some(token) => cursor = Some(token.to_string()),
                    None => break,
                }
            }
            assert_eq!(
                walked, newest_first,
                "case {label:?}, maxResults={page_size}: paging must walk every match once, \
                 newest first, got {walked:?}"
            );
        }
    }
}
