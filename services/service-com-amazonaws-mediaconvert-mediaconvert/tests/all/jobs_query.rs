// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the asynchronous jobs query: `StartJobsQuery` and
//! `GetJobsQueryResults`.
//!
//! Every case drives the real restJson1 wire path — the router picks the service from
//! the request's SigV4 scope, the framework deserializes and validates, the handler
//! runs, and the response is serialized — so what is asserted is the bytes a client
//! would see, never an internal call.
//!
//! The rule under test, which every case below is one row of: `StartJobsQuery` persists
//! the query the caller described and answers its id; the query leaves its non-terminal
//! `SUBMITTED` status when the clock makes its completion due, at which point it matches
//! the stored jobs — a job matching when EVERY filter key the list names is satisfied, one
//! key by ANY of the values it was paired with ("Note that MediaConvert queries jobs using
//! OR logic", over one key's `Values` array) — and `GetJobsQueryResults` reports that
//! status and, once complete, that page of jobs and the cursor for the batch after it.
//!
//! How the keys of ONE filter list narrow together, how a `queue` value is resolved and
//! which direction the matches are reported in are pinned in
//! `tests/all/jobs_query_filters_and_order.rs`.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_mediaconvert_mediaconvert::state::{
    JobEngineVersionRecord, JOB_ENGINE_VERSION_LIFETIME, MAX_JOBS_QUERIES, MAX_JOBS_QUERY_TERMS,
};
use service_com_amazonaws_mediaconvert_mediaconvert::ComAmazonawsMediaconvertMediaconvertState;

use super::job_lifecycle::{arn, Emulator, Reply, ROLE};

/// The Job engine version label the `alpha` fixture job requests.
///
/// `CreateJob` resolves a requested version against the account's catalogue, so this label
/// is SEEDED into that catalogue below rather than assumed to be in it: a version the
/// account does not publish is refused, which is a rule
/// `create_job_job_engine_version` covers.
const FIXTURE_ENGINE_VERSION: &str = "2024-09-25";

/// A completion span short enough that a case can wait past it.
///
/// `pub(crate)` beside [`pin_query_span`] and [`run_query`], so a suite elsewhere that
/// has to drive a completed query uses this span rather than a second copy of it.
pub(crate) const SHORT_QUERY: Duration = Duration::from_millis(20);

/// Comfortably past [`SHORT_QUERY`], so a case that waits always observes the
/// completion, while keeping the suite's total real waiting small.
const PAST_THE_QUERY: Duration = Duration::from_millis(150);

/// Longer than any case takes to run, so a query stays `SUBMITTED` for the whole of the
/// case that is about the non-terminal status.
const HELD_IN_SUBMITTED: Duration = Duration::from_secs(3_600);

/// Pin how long after `StartJobsQuery` a query is due to complete.
///
/// The span is state, as the job settle span is, so no case depends on how fast the
/// machine is. Nothing on a request path writes it.
///
/// `pub(crate)` because `tests/all/blank_jobs_query_id.rs` holds its fixture query in
/// `SUBMITTED` the same way, and one place that pins this span beats a second copy of it.
pub(crate) fn pin_query_span(emulator: &Emulator, span: Duration) {
    emulator
        .engine
        .state::<ComAmazonawsMediaconvertMediaconvertState>()
        .lock()
        .jobs_query_completes_after = span;
}

/// A structurally real `JobSettings` with one input and one output, carrying the two
/// codecs a jobs query can filter on.
fn settings_with_codecs(file_input: &str, audio_codec: &str, video_codec: &str) -> Value {
    json!({
        "inputs": [{ "fileInput": file_input }],
        "outputGroups": [{
            "name": "File Group",
            "outputs": [{
                "nameModifier": "_out",
                "containerSettings": { "container": "MP4" },
                "audioDescriptions": [{ "codecSettings": { "codec": audio_codec } }],
                "videoDescription": { "codecSettings": { "codec": video_codec } }
            }],
            "outputGroupSettings": {
                "type": "FILE_GROUP_SETTINGS",
                "fileGroupSettings": { "destination": "s3://example-bucket/out/" }
            }
        }]
    })
}

/// Start a jobs query and return its reply.
///
/// `pub(crate)` for the same reason [`run_query`] is: one place that posts a query beats a
/// second copy, so a suite elsewhere that drives `StartJobsQuery` directly — to assert how
/// a request is refused, before any result exists — posts it the same way.
pub(crate) async fn start_query(emulator: &Emulator, body: Value) -> Reply {
    emulator
        .send("POST", "/2017-08-29/jobsQueries", Some(body))
        .await
}

/// Read a jobs query's results back.
async fn query_results(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .send("GET", &format!("/2017-08-29/jobsQueries/{id}"), None)
        .await
}

/// The `id` of every job in a `GetJobsQueryResults` reply, in the order returned.
fn result_ids(reply: &Reply) -> Vec<String> {
    reply
        .at("/jobs")
        .as_array()
        .map(|jobs| {
            jobs.iter()
                .map(|job| {
                    job.pointer("/id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Start a query, wait past its completion and return the results reply.
///
/// `pub(crate)` for the same reason [`pin_query_span`] is: one place that starts a query
/// and waits for it beats a second copy, which could drift from the status and paging
/// contract this suite pins.
pub(crate) async fn run_query(emulator: &Emulator, body: Value) -> Reply {
    let started = start_query(emulator, body.clone()).await;
    assert_eq!(
        started.status, 201,
        "case {body}: StartJobsQuery must answer HTTP 201, got {} with body {}",
        started.status, started.body
    );
    let id = started.string("/id");
    assert!(
        !id.is_empty(),
        "case {body}: StartJobsQuery must answer an id, got {}",
        started.body
    );
    tokio::time::sleep(PAST_THE_QUERY).await;
    let results = query_results(emulator, &id).await;
    assert_eq!(
        results.status, 200,
        "case {body}: GetJobsQueryResults must answer HTTP 200, got {} with body {}",
        results.status, results.body
    );
    assert_eq!(
        results.string("/status"),
        "COMPLETE",
        "case {body}: a query past its due instant must be COMPLETE, got {}",
        results.body
    );
    results
}

/// The three jobs every filtering case queries over, and the labels this suite names
/// them by.
struct Fixture {
    /// `alpha`: queue `alpha`, an `.mp4` input, AAC audio, H_264 video, an engine
    /// version requested, left `SUBMITTED`.
    alpha: String,
    /// `beta`: queue `beta`, a `.mov` input, MP3 audio, H_265 video, no engine version,
    /// left `SUBMITTED`.
    beta: String,
    /// `gamma`: queue `alpha`, an `.mp4` input, AAC audio, MPEG2 video, CANCELED.
    gamma: String,
}

/// Three jobs differing in every job detail a jobs query can filter on, so one table can
/// span the whole `JobsQueryFilterKey` catalogue.
async fn seed_jobs(emulator: &Emulator) -> Fixture {
    // The catalogue entry the `alpha` job requests: available, so the job both requests
    // and uses it.
    {
        let state = emulator
            .engine
            .state::<ComAmazonawsMediaconvertMediaconvertState>();
        let mut state = state.lock();
        let released_at = ::std::time::SystemTime::now();
        state.job_engine_versions.insert(
            FIXTURE_ENGINE_VERSION.to_string(),
            JobEngineVersionRecord {
                version: FIXTURE_ENGINE_VERSION.to_string(),
                released_at,
                expires_at: released_at + JOB_ENGINE_VERSION_LIFETIME,
            },
        );
    }
    for name in ["alpha", "beta"] {
        let created = emulator.create_queue(json!({ "name": name })).await;
        assert_eq!(
            created.status, 201,
            "the fixture queue {name:?} must be created: got {} with body {}",
            created.status, created.body
        );
    }

    let mut ids = Vec::new();
    for (queue, file_input, audio, video, engine_version) in [
        (
            "alpha",
            "s3://example-bucket/in/alpha-clip.mp4",
            "AAC",
            "H_264",
            Some(FIXTURE_ENGINE_VERSION),
        ),
        (
            "beta",
            "s3://example-bucket/in/beta-clip.mov",
            "MP3",
            "H_265",
            None,
        ),
        (
            "alpha",
            "s3://example-bucket/in/gamma-clip.mp4",
            "AAC",
            "MPEG2",
            None,
        ),
    ] {
        let mut body = json!({
            "role": ROLE,
            "queue": queue,
            "settings": settings_with_codecs(file_input, audio, video)
        });
        if let Some(version) = engine_version {
            body["jobEngineVersion"] = json!(version);
        }
        let created = emulator.create_job(body).await;
        assert_eq!(
            created.status, 201,
            "the fixture job in {queue:?} must be created: got {} with body {}",
            created.status, created.body
        );
        ids.push(created.string("/job/id"));
    }

    let gamma = ids.pop().unwrap_or_default();
    let beta = ids.pop().unwrap_or_default();
    let alpha = ids.pop().unwrap_or_default();

    let canceled = emulator.cancel_job(&gamma).await;
    assert_eq!(
        canceled.status, 202,
        "the fixture job must be cancelled: got {} with body {}",
        canceled.status, canceled.body
    );

    Fixture { alpha, beta, gamma }
}

/// A completed jobs query reports exactly the jobs its filter list matches, with a job
/// matching when every key the list names is satisfied by ANY of the values that key was
/// paired with.
///
/// The table spans the whole `JobsQueryFilterKey` catalogue — the eight values
/// `smithy_query(query="shape",shape="JobsQueryFilterKey")` lists — plus the forms a
/// filter list comes in: absent, one key with one value, one key with several values and
/// several keys at once.
#[tokio::test]
async fn a_jobs_query_matches_any_value_of_every_filter_key() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    let jobs = seed_jobs(&emulator).await;
    let queue_arn = arn("queues/alpha");

    let cases: Vec<(&str, Value, Vec<&String>)> = vec![
        // No filter list narrows nothing, as a listing with no filter does not.
        ("no filter", json!({}), vec![&jobs.alpha, &jobs.beta, &jobs.gamma]),
        // `queue` — "Your Queue's name or ARN", so both forms resolve to the same queue.
        (
            "queue by name",
            json!({ "filterList": [{ "key": "queue", "values": ["alpha"] }] }),
            vec![&jobs.alpha, &jobs.gamma],
        ),
        (
            "queue by ARN",
            json!({ "filterList": [{ "key": "queue", "values": [queue_arn] }] }),
            vec![&jobs.alpha, &jobs.gamma],
        ),
        // Several values of one key are an OR over those values.
        (
            "queue, two values",
            json!({ "filterList": [{ "key": "queue", "values": ["alpha", "beta"] }] }),
            vec![&jobs.alpha, &jobs.beta, &jobs.gamma],
        ),
        // `status` — "Your job's status."
        (
            "status SUBMITTED",
            json!({ "filterList": [{ "key": "status", "values": ["SUBMITTED"] }] }),
            vec![&jobs.alpha, &jobs.beta],
        ),
        (
            "status CANCELED",
            json!({ "filterList": [{ "key": "status", "values": ["CANCELED"] }] }),
            vec![&jobs.gamma],
        ),
        (
            "status no job is in",
            json!({ "filterList": [{ "key": "status", "values": ["PROGRESSING"] }] }),
            vec![],
        ),
        // `fileInput` — "Your input file URL, or partial input file name", so a partial
        // name matches and a whole URL matches too.
        (
            "fileInput, partial name",
            json!({ "filterList": [{ "key": "fileInput", "values": ["beta-clip"] }] }),
            vec![&jobs.beta],
        ),
        (
            "fileInput, whole URL",
            json!({ "filterList": [{
                "key": "fileInput",
                "values": ["s3://example-bucket/in/alpha-clip.mp4"]
            }] }),
            vec![&jobs.alpha],
        ),
        (
            "fileInput, shared suffix",
            json!({ "filterList": [{ "key": "fileInput", "values": [".mp4"] }] }),
            vec![&jobs.alpha, &jobs.gamma],
        ),
        // `jobEngineVersionRequested` — "The Job engine version that you requested."
        (
            "jobEngineVersionRequested",
            json!({ "filterList": [{
                "key": "jobEngineVersionRequested",
                "values": [FIXTURE_ENGINE_VERSION]
            }] }),
            vec![&jobs.alpha],
        ),
        // `jobEngineVersionUsed` — "The Job engine version that your job used": the
        // `alpha` job requested a version the account's catalogue publishes and has not
        // expired, so that version is the one it uses.
        (
            "jobEngineVersionUsed",
            json!({ "filterList": [{
                "key": "jobEngineVersionUsed",
                "values": [FIXTURE_ENGINE_VERSION]
            }] }),
            vec![&jobs.alpha],
        ),
        // `errorCode` — "The error code that your job failed with": only a job that
        // failed carries one, and no fixture job here has.
        (
            "errorCode",
            json!({ "filterList": [{ "key": "errorCode", "values": ["1010"] }] }),
            vec![],
        ),
        // `audioCodec` / `videoCodec` — "Your output's audio codec" / "video codec".
        (
            "audioCodec",
            json!({ "filterList": [{ "key": "audioCodec", "values": ["AAC"] }] }),
            vec![&jobs.alpha, &jobs.gamma],
        ),
        (
            "audioCodec no output uses",
            json!({ "filterList": [{ "key": "audioCodec", "values": ["FLAC"] }] }),
            vec![],
        ),
        (
            "videoCodec",
            json!({ "filterList": [{ "key": "videoCodec", "values": ["H_265"] }] }),
            vec![&jobs.beta],
        ),
        (
            "videoCodec, two values",
            json!({ "filterList": [{ "key": "videoCodec", "values": ["H_264", "MPEG2"] }] }),
            vec![&jobs.alpha, &jobs.gamma],
        ),
        // The OR is over one key's `Values` array: filters on DIFFERENT keys narrow
        // together, so a job is kept only when it satisfies all of them.
        (
            "two keys at once, which no job satisfies",
            json!({ "filterList": [
                { "key": "videoCodec", "values": ["H_265"] },
                { "key": "queue", "values": ["alpha"] }
            ] }),
            vec![],
        ),
        (
            "two keys at once, which one job satisfies",
            json!({ "filterList": [
                { "key": "videoCodec", "values": ["MPEG2"] },
                { "key": "queue", "values": ["alpha"] }
            ] }),
            vec![&jobs.gamma],
        ),
        (
            "two keys, one matching nothing",
            json!({ "filterList": [
                { "key": "status", "values": ["PROGRESSING"] },
                { "key": "audioCodec", "values": ["MP3"] }
            ] }),
            vec![],
        ),
    ];

    for (case, body, expected) in cases {
        let results = run_query(&emulator, body).await;
        let actual: BTreeSet<String> = result_ids(&results).into_iter().collect();
        let expected: BTreeSet<String> = expected.into_iter().cloned().collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the jobs {expected:?}, got {actual:?} from body {}",
            results.body
        );
    }
}

/// A query is asynchronous: a caller reading its results straight after starting it sees
/// the non-terminal `SUBMITTED` status and no jobs; once the clock makes the completion
/// due, the status is `COMPLETE` and the page is there.
#[tokio::test]
async fn a_query_reports_submitted_until_its_completion_comes_due() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, HELD_IN_SUBMITTED);
    let jobs = seed_jobs(&emulator).await;

    let started = start_query(&emulator, json!({})).await;
    assert_eq!(
        started.status, 201,
        "StartJobsQuery must answer HTTP 201, got {} with body {}",
        started.status, started.body
    );
    let held = started.string("/id");
    let pending = query_results(&emulator, &held).await;
    assert_eq!(
        pending.string("/status"),
        "SUBMITTED",
        "a caller reading results immediately must still see SUBMITTED, got {}",
        pending.body
    );
    assert!(
        pending.at("/jobs").is_null(),
        "a query that has not completed reports no jobs yet, got {}",
        pending.body
    );

    // Polling must not make the query complete: the transition is the clock's.
    let polled_again = query_results(&emulator, &held).await;
    assert_eq!(
        polled_again.string("/status"),
        "SUBMITTED",
        "polling must not complete a query, got {}",
        polled_again.body
    );

    // The same query, with a span the case can wait past.
    pin_query_span(&emulator, SHORT_QUERY);
    let results = run_query(&emulator, json!({})).await;
    let actual: BTreeSet<String> = result_ids(&results).into_iter().collect();
    let expected: BTreeSet<String> =
        [jobs.alpha, jobs.beta, jobs.gamma].into_iter().collect();
    assert_eq!(
        actual, expected,
        "a completed query reports every stored job: expected {expected:?}, got {actual:?}"
    );
}

/// A query's result page is reported WHOLE or not at all: both the jobs it matched and
/// the cursor for the batch after them appear only once the query has completed, so a
/// caller polling a query that is still `SUBMITTED` is never handed a cursor past a page
/// it has not been shown.
///
/// The table spans the page sizes the three seeded jobs can be cut into — no `maxResults`
/// at all, and every size from one match per page up to one page for all of them — so it
/// covers both a page with a further batch behind it (a cursor to withhold) and a page
/// that is the last one (no cursor either way).
#[tokio::test]
async fn a_held_query_reports_neither_half_of_its_page() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, HELD_IN_SUBMITTED);
    seed_jobs(&emulator).await;

    // (case, maxResults, the page size once complete, whether a further batch exists)
    let cases: [(&str, Option<usize>, usize, bool); 4] = [
        ("no maxResults", None, 3, false),
        ("maxResults 1", Some(1), 1, true),
        ("maxResults 2", Some(2), 2, true),
        ("maxResults 3", Some(3), 3, false),
    ];

    for (case, max_results, page_size, has_more) in cases {
        let mut body = json!({});
        if let Some(max_results) = max_results {
            body["maxResults"] = json!(max_results);
        }

        // Held in SUBMITTED: the status, and neither half of the page.
        let started = start_query(&emulator, body.clone()).await;
        assert_eq!(
            started.status, 201,
            "case {case:?}: StartJobsQuery must answer HTTP 201, got {} with body {}",
            started.status, started.body
        );
        let held = started.string("/id");
        for poll in ["first poll", "second poll"] {
            let pending = query_results(&emulator, &held).await;
            assert_eq!(
                pending.string("/status"),
                "SUBMITTED",
                "case {case:?} ({poll}): a held query must still be SUBMITTED, got {}",
                pending.body
            );
            assert!(
                pending.at("/jobs").is_null(),
                "case {case:?} ({poll}): a query that has not completed reports no jobs, \
                 got {}",
                pending.body
            );
            assert!(
                pending.at("/nextToken").is_null(),
                "case {case:?} ({poll}): a query that has not completed reports no cursor \
                 either, got {}",
                pending.body
            );
        }

        // The same query with a span the case can wait past: now BOTH halves are there,
        // the cursor exactly when a further batch exists.
        pin_query_span(&emulator, SHORT_QUERY);
        let completed = run_query(&emulator, body.clone()).await;
        let page = result_ids(&completed);
        assert_eq!(
            page.len(),
            page_size,
            "case {case:?}: a completed query reports {page_size} jobs, got {page:?} from \
             body {}",
            completed.body
        );
        let cursor = completed.at("/nextToken").as_str().map(str::to_string);
        assert_eq!(
            cursor.is_some(),
            has_more,
            "case {case:?}: expected a cursor present={has_more}, got {cursor:?} from body \
             {}",
            completed.body
        );
        // A cursor the completed query did report starts the batch after that page.
        if let Some(cursor) = cursor {
            let mut next_body = body.clone();
            next_body["nextToken"] = json!(cursor);
            let next = run_query(&emulator, next_body).await;
            let next_page = result_ids(&next);
            assert!(
                !next_page.is_empty() && next_page.iter().all(|id| !page.contains(id)),
                "case {case:?}: the cursor must start the batch after {page:?}, got \
                 {next_page:?}"
            );
        }
        pin_query_span(&emulator, HELD_IN_SUBMITTED);
    }
}

/// The page a query matched is fixed when the query completes: polling it again reports
/// the same jobs, and a job created after the query completed is not in it.
#[tokio::test]
async fn a_completed_querys_results_do_not_change_under_the_caller() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    let jobs = seed_jobs(&emulator).await;

    let started = start_query(&emulator, json!({})).await;
    let id = started.string("/id");
    tokio::time::sleep(PAST_THE_QUERY).await;

    let first = query_results(&emulator, &id).await;
    let before: Vec<String> = result_ids(&first);
    assert_eq!(
        before.len(),
        3,
        "the completed query must have matched the three stored jobs, got {}",
        first.body
    );

    let later = emulator
        .create_job(json!({
            "role": ROLE,
            "settings": settings_with_codecs("s3://example-bucket/in/late.mp4", "AAC", "H_264")
        }))
        .await;
    assert_eq!(
        later.status, 201,
        "the later job must be created: got {} with body {}",
        later.status, later.body
    );
    let late_id = later.string("/job/id");

    let second = query_results(&emulator, &id).await;
    let after: Vec<String> = result_ids(&second);
    assert_eq!(
        after, before,
        "case poll twice: a completed query's page must not change, got {after:?} after \
         {before:?}"
    );
    assert!(
        !after.contains(&late_id),
        "case job created after completion: {late_id:?} must not be in {after:?}"
    );

    // A query started now does match it, so the page is matched per query, not cached.
    let fresh = run_query(&emulator, json!({})).await;
    let fresh_ids: BTreeSet<String> = result_ids(&fresh).into_iter().collect();
    let expected: BTreeSet<String> = [jobs.alpha, jobs.beta, jobs.gamma, late_id]
        .into_iter()
        .collect();
    assert_eq!(
        fresh_ids, expected,
        "a query started after the job was created must match it: expected {expected:?}, \
         got {fresh_ids:?}"
    );
}

/// The matches are ordered newest-first, whichever `order` the request asks for, and paged
/// at `maxResults` with a `nextToken` the caller hands to the next `StartJobsQuery` ("Use
/// this string to request the next batch of jobs via the StartJobsQuery API") to get the
/// batch after it, with nothing repeated or skipped.
#[tokio::test]
async fn the_matches_are_ordered_and_paged() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    let jobs = seed_jobs(&emulator).await;
    let newest_first = vec![jobs.gamma.clone(), jobs.beta.clone(), jobs.alpha.clone()];

    // A jobs query reports the most recent match first whatever direction was asked for.
    for (case, order) in [
        ("no order", None),
        ("DESCENDING", Some("DESCENDING")),
        ("ASCENDING", Some("ASCENDING")),
    ] {
        let mut body = json!({});
        if let Some(order) = order {
            body["order"] = json!(order);
        }
        let results = run_query(&emulator, body).await;
        assert_eq!(
            &result_ids(&results),
            &newest_first,
            "case {case:?}: expected {newest_first:?}, got {:?} from body {}",
            result_ids(&results),
            results.body
        );
        assert!(
            results.at("/nextToken").is_null(),
            "case {case:?}: one page holds every match, so no nextToken, got {}",
            results.body
        );
    }

    // Every page size from one match per page up to one page for all of them.
    for page_size in 1..=3usize {
        let mut seen: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut body = json!({ "maxResults": page_size });
            if let Some(token) = cursor.as_deref() {
                body["nextToken"] = json!(token);
            }
            let results = run_query(&emulator, body).await;
            let page = result_ids(&results);
            assert!(
                page.len() <= page_size,
                "case maxResults={page_size}: a page holds at most {page_size} jobs, got \
                 {page:?}"
            );
            seen.extend(page);
            let token = results.at("/nextToken").as_str().map(str::to_string);
            match token {
                Some(token) => cursor = Some(token),
                None => break,
            }
        }
        assert_eq!(
            seen, newest_first,
            "case maxResults={page_size}: paging must walk every match once, in order, \
             got {seen:?}"
        );
    }
}

/// Nothing a caller sends grows the store, or the work one query does, without a ceiling:
/// a query matches on at most [`MAX_JOBS_QUERY_TERMS`] filter values and the store holds
/// at most [`MAX_JOBS_QUERIES`] queries, and past either cap the modelled refusal comes
/// instead of the growth.
///
/// The capacity row also pins the per-call bound on settling: the whole batch of queries
/// comes due inside ONE completion window, and the next request still answers with the
/// query's own page, because completing a due query is a status flip and nothing more.
#[tokio::test]
async fn a_jobs_query_cannot_grow_the_store_or_its_own_work_without_bound() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    let jobs = seed_jobs(&emulator).await;

    // The cap itself is accepted, and still matches: the last value names a real input.
    let mut at_the_cap: Vec<String> = (1..MAX_JOBS_QUERY_TERMS)
        .map(|index| format!("no-such-input-{index}"))
        .collect();
    at_the_cap.push("beta-clip".to_string());
    assert_eq!(
        at_the_cap.len(),
        MAX_JOBS_QUERY_TERMS,
        "case at the cap: the case must send exactly {MAX_JOBS_QUERY_TERMS} values"
    );
    let results = run_query(
        &emulator,
        json!({ "filterList": [{ "key": "fileInput", "values": at_the_cap.clone() }] }),
    )
    .await;
    assert_eq!(
        result_ids(&results),
        vec![jobs.beta.clone()],
        "case at the cap: expected the one job a value names, got {}",
        results.body
    );

    // One value past it is a problem in the request, not a bigger query.
    let mut past_the_cap = at_the_cap;
    past_the_cap.push("one-too-many".to_string());
    let refused = start_query(
        &emulator,
        json!({ "filterList": [{ "key": "fileInput", "values": past_the_cap }] }),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case past the cap: expected HTTP 400, got {} with body {}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_type.as_deref(),
        Some("BadRequestException"),
        "case past the cap: expected BadRequestException, got {:?}",
        refused.error_type
    );

    // Fill the query store. Every one of these comes due inside one completion window.
    // One query is already stored: the at-the-cap row above (the refused one never was).
    let mut first = String::new();
    for index in 1..MAX_JOBS_QUERIES {
        let started = start_query(&emulator, json!({})).await;
        assert_eq!(
            started.status, 201,
            "case query #{index} of {MAX_JOBS_QUERIES}: expected HTTP 201, got {} with \
             body {}",
            started.status, started.body
        );
        if first.is_empty() {
            first = started.string("/id");
        }
    }
    for case in ["one-too-many", "and-another"] {
        let refused = start_query(&emulator, json!({})).await;
        assert_eq!(
            refused.status, 402,
            "case {case:?}: expected HTTP 402 at capacity, got {} with body {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("ServiceQuotaExceededException"),
            "case {case:?}: expected ServiceQuotaExceededException, got {:?}",
            refused.error_type
        );
    }

    // A query already stored still reads back at capacity, with the page it matched.
    tokio::time::sleep(PAST_THE_QUERY).await;
    let stored = query_results(&emulator, &first).await;
    assert_eq!(
        stored.status, 200,
        "case read at capacity: expected HTTP 200, got {} with body {}",
        stored.status, stored.body
    );
    assert_eq!(
        stored.string("/status"),
        "COMPLETE",
        "case read at capacity: the query must have completed, got {}",
        stored.body
    );
    let matched: BTreeSet<String> = result_ids(&stored).into_iter().collect();
    let expected: BTreeSet<String> = [jobs.alpha, jobs.beta, jobs.gamma].into_iter().collect();
    assert_eq!(
        matched, expected,
        "case read at capacity: expected {expected:?}, got {matched:?}"
    );
}

/// The refusals: an id no query is stored under, a cursor this service never issued, and
/// a filter that names no key.
#[tokio::test]
async fn the_modelled_refusals() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    seed_jobs(&emulator).await;

    let missing = query_results(&emulator, "no-such-query").await;
    assert_eq!(
        missing.status, 404,
        "case unknown id: expected HTTP 404, got {} with body {}",
        missing.status, missing.body
    );
    assert_eq!(
        missing.error_type.as_deref(),
        Some("NotFoundException"),
        "case unknown id: expected NotFoundException, got {:?}",
        missing.error_type
    );

    for (case, token) in [
        ("not hex", "not-a-token"),
        ("hex of nothing this service issued", "6e6f70653a6e6f7065"),
    ] {
        let refused = start_query(&emulator, json!({ "nextToken": token })).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("BadRequestException"),
            "case {case:?}: expected BadRequestException, got {:?}",
            refused.error_type
        );
    }

    let keyless = start_query(
        &emulator,
        json!({ "filterList": [{ "values": ["alpha"] }] }),
    )
    .await;
    assert_eq!(
        keyless.status, 400,
        "case filter with no key: expected HTTP 400, got {} with body {}",
        keyless.status, keyless.body
    );
    assert_eq!(
        keyless.error_type.as_deref(),
        Some("BadRequestException"),
        "case filter with no key: expected BadRequestException, got {:?}",
        keyless.error_type
    );
}

/// A `JobsQueryFilter` is a key-value pair — "each containing a Key with an associated
/// Values array" — so a filter that states only one half of it describes nothing to match
/// and is refused, whichever half is missing: it is never dropped, which would WIDEN the
/// query it was sent to narrow.
///
/// The table spans both halves, both forms the missing half comes in (absent, and an
/// empty list), several keys of the `JobsQueryFilterKey` catalogue
/// (`smithy_query(query="shape",shape="JobsQueryFilterKey")`) and both positions in a
/// filter list that also holds a well-formed filter. The accepted rows below it pin the
/// boundary: a filter list that names NO filter at all still narrows nothing, and a
/// well-formed filter still narrows.
#[tokio::test]
async fn a_filter_must_carry_both_a_key_and_a_value_to_match_on() {
    let emulator = Emulator::new();
    pin_query_span(&emulator, SHORT_QUERY);
    let jobs = seed_jobs(&emulator).await;

    // The case, the request body, and the member the filter leaves out — the one the
    // refusal has to name.
    let refusals: Vec<(&str, Value, &str)> = vec![
        (
            "values, no key",
            json!({ "filterList": [{ "values": ["alpha"] }] }),
            "Key",
        ),
        (
            "neither half",
            json!({ "filterList": [{}] }),
            "Key",
        ),
        (
            "empty values, no key",
            json!({ "filterList": [{ "values": [] }] }),
            "Key",
        ),
        (
            "key status, values absent",
            json!({ "filterList": [{ "key": "status" }] }),
            "Values",
        ),
        (
            "key status, values empty",
            json!({ "filterList": [{ "key": "status", "values": [] }] }),
            "Values",
        ),
        (
            "key queue, values absent",
            json!({ "filterList": [{ "key": "queue" }] }),
            "Values",
        ),
        (
            "key errorCode, values empty",
            json!({ "filterList": [{ "key": "errorCode", "values": [] }] }),
            "Values",
        ),
        (
            "key audioCodec, values absent",
            json!({ "filterList": [{ "key": "audioCodec" }] }),
            "Values",
        ),
        (
            "valueless filter after a well-formed one",
            json!({ "filterList": [
                { "key": "status", "values": ["SUBMITTED"] },
                { "key": "videoCodec" }
            ] }),
            "Values",
        ),
        (
            "valueless filter before a well-formed one",
            json!({ "filterList": [
                { "key": "jobEngineVersionUsed", "values": [] },
                { "key": "queue", "values": ["alpha"] }
            ] }),
            "Values",
        ),
    ];

    for (case, body, member) in refusals {
        let refused = start_query(&emulator, body.clone()).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400 for body {body}, got {} with body {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("BadRequestException"),
            "case {case:?}: expected BadRequestException, got {:?}",
            refused.error_type
        );
        let message = refused.string("/message");
        assert!(
            message.contains(member) && message.contains("filterList"),
            "case {case:?}: the refusal must name the missing member {member:?} and the \
             member it is in, got {message:?}"
        );
        assert!(
            refused.at("/id").is_null(),
            "case {case:?}: a refused query must answer no id, got {}",
            refused.body
        );
    }

    // None of those refusals started a query: a request refused for its filter list is
    // not stored at all.
    assert!(
        emulator
            .engine
            .state::<ComAmazonawsMediaconvertMediaconvertState>()
            .lock()
            .jobs_queries
            .is_empty(),
        "a refused StartJobsQuery must store no query"
    );

    // The boundary: a filter list naming no filter narrows nothing, and a filter carrying
    // both halves narrows to exactly what it names.
    let accepted: Vec<(&str, Value, Vec<&String>)> = vec![
        (
            "no filter list",
            json!({}),
            vec![&jobs.alpha, &jobs.beta, &jobs.gamma],
        ),
        (
            "empty filter list",
            json!({ "filterList": [] }),
            vec![&jobs.alpha, &jobs.beta, &jobs.gamma],
        ),
        (
            "key queue with a value",
            json!({ "filterList": [{ "key": "queue", "values": ["alpha"] }] }),
            vec![&jobs.alpha, &jobs.gamma],
        ),
        (
            "key status with a value no job is in",
            json!({ "filterList": [{ "key": "status", "values": ["PROGRESSING"] }] }),
            vec![],
        ),
    ];

    for (case, body, expected) in accepted {
        let results = run_query(&emulator, body).await;
        let actual: BTreeSet<String> = result_ids(&results).into_iter().collect();
        let expected: BTreeSet<String> = expected.into_iter().cloned().collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the jobs {expected:?}, got {actual:?} from body {}",
            results.body
        );
    }
}
