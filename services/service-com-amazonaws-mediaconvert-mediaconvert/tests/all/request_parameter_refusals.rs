// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the rules this service applies to a request PARAMETER
//! before it does any work with it, and of the sentence each refusal carries.
//!
//! Every case drives the real restJson1 wire path through the crate's one test harness —
//! the router picks the service from the request's SigV4 scope, the framework deserializes
//! and validates, the handler runs, and the response is serialized — so what is asserted
//! is the bytes a client would see, never an internal call.
//!
//! Five rules, one test each, every row a case of the rule rather than of one recorded
//! request:
//!
//! 1. a member whose value IS a resource id with a published form (a job's `{Id}`) is
//!    checked against that form before any state is read, so a value that could not be an
//!    id of that resource is a problem in the REQUEST (`BadRequestException`, 400) naming
//!    the member and the form, never a resource that was looked for and not found;
//! 2. a resource id longer than the service accepts is the same bad request, stating the
//!    length the value carried and the maximum — at every door that reads one;
//! 3. a `nextToken` this service did not issue is refused in ONE sentence, naming the
//!    member and the remedy and never the token;
//! 4. a request parameter whose value falls outside the range the service accepts for it
//!    is refused in ONE sentence, naming the member, the value and both bounds — whether
//!    the model declares that range (the framework checks it) or the member's own
//!    documentation does (the handler checks it);
//! 5. a `FilterList` naming the same filter key twice is refused, because a filter list is
//!    one object per key, and a filter VALUE longer than the model's bound is refused
//!    stating its own length;
//! 6. a member documented as a queue REFERENCE is resolved against the account's queues
//!    before the call proceeds, so a reference that resolves to nothing is the modelled
//!    `NotFoundException` (404) naming the member rather than a page a caller cannot tell
//!    from an empty queue;
//! 7. a value that is none of those the enum the model types a member as declares is
//!    refused naming the member, that enum shape and its whole value set.
//!
//! What a resolved id, token, page size, filter list or queue reference then DOES is the
//! business of the suites that own each operation; this one is only about the refusals.

use serde_json::{json, Value};
use service_com_amazonaws_mediaconvert_mediaconvert::state::{
    filter_value_too_long_message, invalid_enum_value_message, invalid_parameter_range_message,
    invalid_resource_id_message, not_found_message, resource_id_too_long_message,
    unissued_next_token_message, DUPLICATE_FILTER_MESSAGE, JOBS_QUERY_MAX_RESULTS_RANGE,
    JOB_ID_FORMAT, MAX_FILTER_VALUE_LENGTH, MAX_RESOURCE_ID_LENGTH, MAX_RESULTS_MEMBER,
    MAX_RESULTS_RANGE,
};

use super::job_lifecycle::{arn, queue_arn, settings, Emulator, Reply, ROLE};
use super::resource_tagging::encode_label;

/// Assert `reply` is the modelled bad request carrying `message`.
fn assert_bad_request(case: &str, message: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type.as_deref(),
        Some("BadRequestException"),
        "case {case:?}: expected BadRequestException, got {:?} with body {}",
        reply.error_type,
        reply.body
    );
    assert_eq!(
        reply.at("/httpStatus").as_u64(),
        Some(400),
        "case {case:?}: expected the envelope to repeat the status, got {}",
        reply.body
    );
    assert_eq!(
        reply.string("/message"),
        message,
        "case {case:?}: expected the message {message:?}, got {}",
        reply.body
    );
}

/// Assert `reply` is the modelled 404 for a reference that resolves to nothing, naming
/// `member`.
fn assert_not_found(case: &str, member: &str, reply: &Reply) {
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
        not_found_message(member),
        "case {case:?}: expected the member-naming lookup refusal, got {}",
        reply.body
    );
}

/// The two doors whose `{Id}` IS a job id: `DELETE /2017-08-29/jobs/{Id}` and
/// `GET /2017-08-29/jobs/{Id}` (`smithy_query(query="operation",operation="CancelJob,GetJob")`).
const JOB_ID_DOORS: [(&str, &str); 2] = [("CancelJob", "DELETE"), ("GetJob", "GET")];

/// One read of a job through `door`, with `id` percent-encoded for one path segment.
async fn job_door(emulator: &Emulator, method: &str, id: &str) -> Reply {
    emulator
        .send(
            method,
            &format!("/2017-08-29/jobs/{}", encode_label(id)),
            None,
        )
        .await
}

/// One read of a jobs query's results, with `id` percent-encoded for one path segment.
async fn jobs_query_door(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!("/2017-08-29/jobsQueries/{}", encode_label(id)),
            None,
        )
        .await
}

/// One search narrowed by the `queue` value `reference`, or with no `queue` member at
/// all. The value goes on the wire percent-encoded, so a row may carry an ARN's `:` and
/// `/` or a space and the handler still reads the value the row states.
async fn search_by_queue(emulator: &Emulator, reference: Option<&str>) -> Reply {
    let uri = match reference {
        Some(value) => format!("/2017-08-29/search?queue={}", encode_label(value)),
        None => "/2017-08-29/search".to_string(),
    };
    emulator.send("GET", &uri, None).await
}

/// A stored job, so no refusal below is about an empty store.
async fn fixture_job(emulator: &Emulator) -> String {
    let created = emulator
        .create_job(json!({
            "role": ROLE,
            "settings": settings("s3://example-bucket/in/a.mp4", "_a")
        }))
        .await;
    assert_eq!(
        created.status, 201,
        "the fixture job must be created, got {} with body {}",
        created.status, created.body
    );
    created.string("/job/id")
}

/// Rule 1: a value that could not be a job id is refused by the FORM check, before any
/// lookup, at every door whose member is a job id — and a value of that form is resolved
/// by the lookup instead.
///
/// The rows differ along what the form states: the digit count of the first half, the
/// length and alphabet of the second, the separator between them, and text around the
/// whole. The two id-shaped rows are the boundary: the stored id resolves, and another id
/// of the same form resolves to nothing.
#[tokio::test]
async fn a_value_that_could_not_be_a_job_id_is_refused_before_any_lookup() {
    let emulator = Emulator::new();
    let stored = fixture_job(&emulator).await;

    // The sentence itself, anchored once here so this suite is a regression test for the
    // WORDING and not only for the status: it names the member the value arrived in and
    // the form a job id takes, and carries nothing of the value the caller sent.
    assert_eq!(
        invalid_resource_id_message("id", JOB_ID_FORMAT),
        "You specified an invalid value for id. The resource ID must match the format \
         '\\d{13}-\\w{6}'.",
        "case the sentence itself: got {:?}",
        invalid_resource_id_message("id", JOB_ID_FORMAT)
    );

    let refused: Vec<(&str, String)> = vec![
        ("a short label", "not-a-valid-id".to_string()),
        ("one character", "x".to_string()),
        ("digits alone, with no suffix", "1700000000000".to_string()),
        ("one digit too few", "170000000000-abcdef".to_string()),
        ("one digit too many", "17000000000000-abcdef".to_string()),
        ("a suffix one character too short", "1700000000000-abcde".to_string()),
        ("a suffix one character too long", "1700000000000-abcdefg".to_string()),
        (
            "a suffix carrying a character the form does not admit",
            "1700000000000-abcd-f".to_string(),
        ),
        (
            "a non-digit in the first half",
            "17000000x0000-abcdef".to_string(),
        ),
        ("an underscore separator", "1700000000000_abcdef".to_string()),
        ("a job ARN rather than the id", arn(&format!("jobs/{stored}"))),
        ("the stored id with a leading space", format!(" {stored}")),
        ("the stored id with a trailing newline", format!("{stored}\n")),
        ("the stored id with one more character", format!("{stored}0")),
    ];

    for (door, method) in JOB_ID_DOORS {
        for (label, id) in &refused {
            assert_bad_request(
                &format!("{door} with {label} ({id:?})"),
                &invalid_resource_id_message("id", JOB_ID_FORMAT),
                &job_door(&emulator, method, id).await,
            );
        }

        // The boundary: an id OF the form is resolved by the lookup, so one no job holds
        // is the member-naming 404 — the whole alphabet the form admits included.
        for (label, id) in [
            ("a well-formed id no job holds", "1700000000000-zzzzzz"),
            ("another, over the form's whole alphabet", "1699999999999-a_0Zz9"),
        ] {
            assert_not_found(
                &format!("{door} with {label} ({id:?})"),
                "id",
                &job_door(&emulator, method, id).await,
            );
        }
    }

    // And the stored job is exactly where it was: every refusal above read no state and
    // wrote none.
    let read = job_door(&emulator, "GET", &stored).await;
    assert_eq!(
        read.status, 200,
        "the stored job must still be readable, got {} with body {}",
        read.status, read.body
    );
    assert_eq!(
        read.string("/job/status"),
        "SUBMITTED",
        "the stored job must be untouched by the refusals, got {}",
        read.body
    );
}

/// Rule 2: a resource id longer than the service accepts is a bad request stating the
/// length the request carried and the maximum, at every door that reads one.
///
/// The rows are the published bound, one past it, and far past it; the doors are the
/// three that read a resource id from their path. At the bound the length rule is
/// satisfied, so each door answers with its own next step instead — the form check for a
/// job's id, the lookup for a jobs query's.
#[tokio::test]
async fn a_resource_id_longer_than_the_service_accepts_states_its_length() {
    let emulator = Emulator::new();
    let _stored = fixture_job(&emulator).await;

    // The sentence itself, anchored once: it names the member, the length the value
    // carried and the maximum the service accepts.
    assert_eq!(
        resource_id_too_long_message("id", 81, MAX_RESOURCE_ID_LENGTH),
        "The resource ID in the value you entered for id is too long: length=81. The \
         maximum length is 80.",
        "case the sentence itself: got {:?}",
        resource_id_too_long_message("id", 81, MAX_RESOURCE_ID_LENGTH)
    );

    for length in [MAX_RESOURCE_ID_LENGTH + 1, MAX_RESOURCE_ID_LENGTH + 20, 400] {
        // An id of exactly `length` characters, made of characters the job-id form admits
        // so the only thing wrong with it is its size.
        let id = "1".repeat(length);
        let expected = resource_id_too_long_message("id", length, MAX_RESOURCE_ID_LENGTH);

        for (door, method) in JOB_ID_DOORS {
            assert_bad_request(
                &format!("{door} with an id of {length} characters"),
                &expected,
                &job_door(&emulator, method, &id).await,
            );
        }
        assert_bad_request(
            &format!("GetJobsQueryResults with an id of {length} characters"),
            &expected,
            &jobs_query_door(&emulator, &id).await,
        );
    }

    // At the bound the size rule is satisfied: each door moves on to its own next step.
    let at_the_bound = "1".repeat(MAX_RESOURCE_ID_LENGTH);
    for (door, method) in JOB_ID_DOORS {
        assert_bad_request(
            &format!("{door} with an id of exactly {MAX_RESOURCE_ID_LENGTH} characters"),
            &invalid_resource_id_message("id", JOB_ID_FORMAT),
            &job_door(&emulator, method, &at_the_bound).await,
        );
    }
    assert_not_found(
        &format!(
            "GetJobsQueryResults with an id of exactly {MAX_RESOURCE_ID_LENGTH} characters"
        ),
        "id",
        &jobs_query_door(&emulator, &at_the_bound).await,
    );
}

/// Rule 3: a `nextToken` this service did not issue is refused in one sentence, which
/// names the member and the remedy and carries no token.
///
/// The rows span the two places the wire carries the member — a query-string member and a
/// JSON body member — and the ways a token can fail to be one this service issued.
/// `tests/all/shared_next_token_refusal.rs` drives every reader of a `nextToken` through
/// the same rule; this test is the one that pins the sentence.
#[tokio::test]
async fn a_next_token_this_service_did_not_issue_is_refused_in_one_sentence() {
    let emulator = Emulator::new();

    assert_eq!(
        unissued_next_token_message(),
        "You specified an invalid value for nextToken. Remove the nextToken field and \
         resubmit your request.",
        "case the sentence itself: got {:?}",
        unissued_next_token_message()
    );

    for (label, token) in [
        ("a token that is not hex at all", "zzzz".to_string()),
        ("the hex of a key with no instant", ::hex::encode(":a-record")),
        (
            "the hex of a key with no record",
            ::hex::encode("1762000000000000000:"),
        ),
        ("an empty token", String::new()),
    ] {
        for (door, reply) in [
            (
                "SearchJobs",
                emulator
                    .send(
                        "GET",
                        &format!("/2017-08-29/search?nextToken={}", encode_label(&token)),
                        None,
                    )
                    .await,
            ),
            (
                "StartJobsQuery",
                emulator
                    .send(
                        "POST",
                        "/2017-08-29/jobsQueries",
                        Some(json!({ "nextToken": token })),
                    )
                    .await,
            ),
            (
                "DescribeEndpoints",
                emulator
                    .send(
                        "POST",
                        "/2017-08-29/endpoints",
                        Some(json!({ "nextToken": token })),
                    )
                    .await,
            ),
        ] {
            assert_bad_request(
                &format!("{door} given {label}"),
                &unissued_next_token_message(),
                &reply,
            );
        }
    }
}

/// One reader of a page size: the operation, how a request hands it one, the status it
/// answers an accepted one with, and the range it states in its own refusal.
struct PageSizeReader {
    operation: &'static str,
    method: &'static str,
    path: &'static str,
    /// Whether the member travels in the JSON body rather than the query string.
    in_body: bool,
    success: u16,
    /// `(minimum, maximum)`, as this operation states them.
    states: (i64, i64),
}

/// Rule 4: a page size outside the range the service accepts is refused in one sentence,
/// naming the member, the value the request supplied and both bounds.
///
/// The rows span the operations that take the member, the two places the wire carries it,
/// and values on either side of the range — including the two published bounds, which are
/// accepted. Two rows differ in the bounds they state rather than in the sentence: the
/// jobs query states its own page-size range (`crate::state::JOBS_QUERY_MAX_RESULTS_RANGE`),
/// and `DescribeEndpoints` carries no modelled range at all, so its window is checked by
/// the handler rather than by the framework — the sentence is the same either way.
#[tokio::test]
async fn a_page_size_outside_the_accepted_range_is_refused_in_one_sentence() {
    let emulator = Emulator::new();

    assert_eq!(
        invalid_parameter_range_message(MAX_RESULTS_MEMBER, "21", 1, 20),
        "You specified an invalid value for maxResults: '21'. Valid values are from 1 to 20.",
        "case the sentence itself: got {:?}",
        invalid_parameter_range_message(MAX_RESULTS_MEMBER, "21", 1, 20)
    );

    // (operation, method, path, whether the member travels in the body, the status an
    // accepted page size answers with, the range this operation states) — one row per
    // reader of the member.
    let readers = [
        PageSizeReader {
            operation: "SearchJobs",
            method: "GET",
            path: "/2017-08-29/search",
            in_body: false,
            success: 200,
            states: MAX_RESULTS_RANGE,
        },
        PageSizeReader {
            operation: "ListJobs",
            method: "GET",
            path: "/2017-08-29/jobs",
            in_body: false,
            success: 200,
            states: MAX_RESULTS_RANGE,
        },
        PageSizeReader {
            operation: "ListQueues",
            method: "GET",
            path: "/2017-08-29/queues",
            in_body: false,
            success: 200,
            states: MAX_RESULTS_RANGE,
        },
        PageSizeReader {
            operation: "ListPresets",
            method: "GET",
            path: "/2017-08-29/presets",
            in_body: false,
            success: 200,
            states: MAX_RESULTS_RANGE,
        },
        PageSizeReader {
            operation: "StartJobsQuery",
            method: "POST",
            path: "/2017-08-29/jobsQueries",
            in_body: true,
            success: 201,
            states: JOBS_QUERY_MAX_RESULTS_RANGE,
        },
        PageSizeReader {
            operation: "DescribeEndpoints",
            method: "POST",
            path: "/2017-08-29/endpoints",
            in_body: true,
            success: 200,
            states: MAX_RESULTS_RANGE,
        },
    ];

    for PageSizeReader {
        operation,
        method,
        path,
        in_body,
        success,
        states: (min, max),
    } in readers
    {
        for value in ["0", "-1", "21", "1000"] {
            let reply = if in_body {
                let number: i64 = value.parse().expect("the row's value is an integer");
                emulator
                    .send(method, path, Some(json!({ "maxResults": number })))
                    .await
            } else {
                emulator
                    .send(method, &format!("{path}?maxResults={value}"), None)
                    .await
            };
            assert_bad_request(
                &format!("{operation} with maxResults={value}"),
                &invalid_parameter_range_message(MAX_RESULTS_MEMBER, value, min, max),
                &reply,
            );
        }

        // Each bound the MODEL declares is inside the range every one of these members
        // carries, so it is served — whatever range the operation's own refusal states.
        for bound in [MAX_RESULTS_RANGE.0, MAX_RESULTS_RANGE.1] {
            let reply = if in_body {
                emulator
                    .send(method, path, Some(json!({ "maxResults": bound })))
                    .await
            } else {
                emulator
                    .send(method, &format!("{path}?maxResults={bound}"), None)
                    .await
            };
            assert_eq!(
                reply.status, success,
                "case {operation} with maxResults={bound}: inside the range, expected HTTP \
                 {success}, got {} with body {}",
                reply.status, reply.body
            );
        }
    }
}

/// Rule 5: a `FilterList` naming the same key twice is refused, whichever key it repeats
/// and however many values each object carries; a list naming each key once is served.
///
/// The rows are every `JobsQueryFilterKey` the model declares
/// (`smithy_query(query="shape",shape="JobsQueryFilterKey")`: queue, status, fileInput,
/// jobEngineVersionRequested, jobEngineVersionUsed, audioCodec, videoCodec, errorCode), so
/// the rule cannot land on the key one request happened to repeat and miss another.
#[tokio::test]
async fn a_filter_list_that_names_one_key_twice_is_refused() {
    let emulator = Emulator::new();
    // The `queue` rows name queue REFERENCES, which the query resolves before it runs, so
    // the second queue this table names is one the account holds (the first is the
    // account's built-in queue). What a reference that resolves to nothing answers is a
    // different rule (`tests/all/jobs_query_filters_and_order.rs`).
    let created = emulator.create_queue(json!({ "name": "other-queue" })).await;
    assert_eq!(
        created.status, 201,
        "the fixture queue must be created, got {} with body {}",
        created.status, created.body
    );
    // Every key the model declares, with a value of the kind that key compares.
    let keys: [(&str, &str, &str); 8] = [
        ("queue", "Default", "other-queue"),
        ("status", "SUBMITTED", "CANCELED"),
        ("fileInput", ".mp4", ".mov"),
        ("jobEngineVersionRequested", "2024-09-25", "2024-10-30"),
        ("jobEngineVersionUsed", "2024-09-25", "2024-10-30"),
        ("audioCodec", "AAC", "MP3"),
        ("videoCodec", "H_264", "H_265"),
        ("errorCode", "1404", "1434"),
    ];

    for (key, first, second) in keys {
        // The same key twice, each object carrying its own values — which is the request
        // the rule refuses: one object per key, with every value of that key in its own
        // `Values` array.
        let repeated = emulator
            .send(
                "POST",
                "/2017-08-29/jobsQueries",
                Some(json!({
                    "filterList": [
                        { "key": key, "values": [first] },
                        { "key": key, "values": [second] }
                    ]
                })),
            )
            .await;
        assert_bad_request(
            &format!("StartJobsQuery repeating the key {key:?}"),
            DUPLICATE_FILTER_MESSAGE,
            &repeated,
        );
        assert_eq!(
            repeated.string("/operation"),
            "StartJobsQuery",
            "case StartJobsQuery repeating the key {key:?}: the envelope must name the \
             operation, got {}",
            repeated.body
        );
        assert!(
            repeated.at("/id").is_null(),
            "case StartJobsQuery repeating the key {key:?}: a refused query must report no \
             id, got {}",
            repeated.body
        );

        // The same two values under ONE key is the request the service asks for, and is
        // served.
        let once = emulator
            .send(
                "POST",
                "/2017-08-29/jobsQueries",
                Some(json!({
                    "filterList": [{ "key": key, "values": [first, second] }]
                })),
            )
            .await;
        assert_eq!(
            once.status, 201,
            "case StartJobsQuery with the key {key:?} once: expected HTTP 201, got {} with \
             body {}",
            once.status, once.body
        );
        assert!(
            !once.string("/id").is_empty(),
            "case StartJobsQuery with the key {key:?} once: expected a query id, got {}",
            once.body
        );
    }

    // Distinct keys in one list narrow by each of them, so a list of them all is served.
    let distinct: Vec<Value> = keys
        .iter()
        .map(|(key, first, _)| json!({ "key": key, "values": [first] }))
        .collect();
    let served = emulator
        .send(
            "POST",
            "/2017-08-29/jobsQueries",
            Some(json!({ "filterList": distinct })),
        )
        .await;
    assert_eq!(
        served.status, 201,
        "case StartJobsQuery with every key once: expected HTTP 201, got {} with body {}",
        served.status, served.body
    );
}

/// Rule 6: `SearchJobs` resolves the queue its request names before it searches, so a
/// reference that resolves to no queue is the member-naming 404 rather than a page.
///
/// The rows differ along the form of the reference and why it resolves to nothing: a name
/// no queue holds, a name that is a stored name with padding, the ARN of a queue nobody
/// created, this service's ARN for another kind of resource, another service's ARN, and a
/// bare resource id. The boundary is pinned beside them: the two forms the member offers
/// — a name and that queue's ARN — report the queue's jobs, and a request naming no queue
/// at all searches every job.
#[tokio::test]
async fn a_queue_reference_that_resolves_to_no_queue_is_refused_by_the_search() {
    let emulator = Emulator::new();
    let created = emulator.create_queue(json!({ "name": "searched" })).await;
    assert_eq!(
        created.status, 201,
        "the fixture queue must be created, got {} with body {}",
        created.status, created.body
    );
    let job = emulator
        .create_job(json!({
            "role": ROLE,
            "queue": "searched",
            "settings": settings("s3://example-bucket/in/a.mp4", "_a")
        }))
        .await;
    assert_eq!(
        job.status, 201,
        "the fixture job must be created, got {} with body {}",
        job.status, job.body
    );
    let job_id = job.string("/job/id");

    for (label, reference) in [
        ("a name no queue holds", "no-such-queue".to_string()),
        ("a stored name with padding", " searched".to_string()),
        ("the ARN of a queue nobody created", queue_arn("no-such-queue")),
        (
            "this service's ARN for another kind of resource",
            arn("presets/searched"),
        ),
        (
            "another service's ARN",
            "arn:aws:medialive:us-west-2:000000000000:queues/searched".to_string(),
        ),
        ("a bare resource id", "queues/searched".to_string()),
    ] {
        assert_not_found(
            &format!("SearchJobs given {label} ({reference:?})"),
            "queue",
            &search_by_queue(&emulator, Some(&reference)).await,
        );
    }

    // The boundary: the two forms the member offers resolve the queue and report its jobs,
    // and a request naming no queue narrows nothing.
    for (label, reference) in [
        ("the queue's name", Some("searched".to_string())),
        ("the queue's own ARN", Some(queue_arn("searched"))),
        ("no queue at all", None),
    ] {
        let reply = search_by_queue(&emulator, reference.as_deref()).await;
        assert_eq!(
            reply.status, 200,
            "case SearchJobs given {label}: expected HTTP 200, got {} with body {}",
            reply.status, reply.body
        );
        let ids: Vec<String> = reply
            .at("/jobs")
            .as_array()
            .map(|jobs| {
                jobs.iter()
                    .map(|job| job["id"].as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            ids,
            vec![job_id.clone()],
            "case SearchJobs given {label}: expected the stored job, got {ids:?} from body {}",
            reply.body
        );
    }
}

/// Rule 5, second half: a filter value longer than the model's bound is refused stating
/// the number of characters it carried and the maximum.
///
/// The rows are the bound itself, one past it and far past it: at the bound the value is
/// one the query may carry, so the query is started.
#[tokio::test]
async fn a_filter_value_longer_than_the_bound_states_its_length() {
    let emulator = Emulator::new();

    assert_eq!(
        filter_value_too_long_message(101, MAX_FILTER_VALUE_LENGTH),
        "You specified a filter value with 101 characters which exceeds the maximum allowed \
         character count of 100. To resolve: Only specify filter values that are 100, or \
         less, characters. Then resubmit your request.",
        "case the sentence itself: got {:?}",
        filter_value_too_long_message(101, MAX_FILTER_VALUE_LENGTH)
    );

    for length in [
        MAX_FILTER_VALUE_LENGTH + 1,
        MAX_FILTER_VALUE_LENGTH + 50,
        MAX_FILTER_VALUE_LENGTH * 2,
    ] {
        let value = "q".repeat(length);
        let reply = emulator
            .send(
                "POST",
                "/2017-08-29/jobsQueries",
                Some(json!({
                    "filterList": [{ "key": "queue", "values": [value] }]
                })),
            )
            .await;
        assert_bad_request(
            &format!("StartJobsQuery with a filter value of {length} characters"),
            &filter_value_too_long_message(length, MAX_FILTER_VALUE_LENGTH),
            &reply,
        );
    }

    // At the bound the value is one a filter may carry, so the query is started. The key
    // is a `queue` one, whose values the query resolves, so the queue that carries this
    // name is created first: what the length check lets through is then answered by the
    // query itself rather than by the lookup.
    let at_the_bound = "q".repeat(MAX_FILTER_VALUE_LENGTH);
    let created = emulator
        .create_queue(json!({ "name": at_the_bound.clone() }))
        .await;
    assert_eq!(
        created.status, 201,
        "the queue named by the at-the-bound value must be created, got {} with body {}",
        created.status, created.body
    );
    let started = emulator
        .send(
            "POST",
            "/2017-08-29/jobsQueries",
            Some(json!({
                "filterList": [{ "key": "queue", "values": [at_the_bound] }]
            })),
        )
        .await;
    assert_eq!(
        started.status, 201,
        "case a filter value of exactly {MAX_FILTER_VALUE_LENGTH} characters: expected HTTP \
         201, got {} with body {}",
        started.status, started.body
    );
}

/// Rule 7: a value that is none of those the enum the model types the member as declares
/// is refused naming the member, that enum shape and its whole value set.
///
/// The rows span the members this API types as an enum outside a job's settings graph, the
/// two places the wire carries them, and the shapes they target — so the sentence cannot
/// land on one member and miss another. Each expected sentence is built from the shape's
/// own declared values (`smithy_query(query="shape",shape="JobStatus,Order,QueueListBy,QueueStatus,DescribeEndpointsMode")`),
/// which is what the model gives the member.
#[tokio::test]
async fn a_value_none_of_an_enum_members_values_names_the_shape_and_its_values() {
    let emulator = Emulator::new();

    let job_status = ["SUBMITTED", "PROGRESSING", "COMPLETE", "CANCELED", "ERROR"];
    let order = ["ASCENDING", "DESCENDING"];
    let queue_list_by = ["NAME", "CREATION_DATE"];
    let queue_status = ["ACTIVE", "PAUSED"];
    let endpoints_mode = ["DEFAULT", "GET_ONLY"];
    let filter_keys = [
        "queue",
        "status",
        "fileInput",
        "jobEngineVersionRequested",
        "jobEngineVersionUsed",
        "audioCodec",
        "videoCodec",
        "errorCode",
    ];

    // (case, the request, the member the refusal names, the shape it names, its values)
    let rows: Vec<(&str, Reply, &str, &str, &[&str])> = vec![
        (
            "SearchJobs with a status no job can be in",
            emulator
                .send("GET", "/2017-08-29/search?status=FINISHED", None)
                .await,
            "status",
            "JobStatus",
            &job_status,
        ),
        (
            "ListJobs with a status no job can be in",
            emulator
                .send("GET", "/2017-08-29/jobs?status=finished", None)
                .await,
            "status",
            "JobStatus",
            &job_status,
        ),
        (
            "SearchJobs with an order it does not sort in",
            emulator
                .send("GET", "/2017-08-29/search?order=SIDEWAYS", None)
                .await,
            "order",
            "Order",
            &order,
        ),
        (
            "StartJobsQuery with an order it does not sort in",
            emulator
                .send(
                    "POST",
                    "/2017-08-29/jobsQueries",
                    Some(json!({ "order": "RANDOM" })),
                )
                .await,
            "order",
            "Order",
            &order,
        ),
        (
            "ListQueues with a key it does not list by",
            emulator
                .send("GET", "/2017-08-29/queues?listBy=AGE", None)
                .await,
            "listBy",
            "QueueListBy",
            &queue_list_by,
        ),
        (
            "CreateQueue with a status a queue cannot be in",
            emulator
                .create_queue(json!({ "name": "enum-refusal", "status": "DRAINING" }))
                .await,
            "status",
            "QueueStatus",
            &queue_status,
        ),
        (
            "DescribeEndpoints with a mode it does not have",
            emulator
                .send(
                    "POST",
                    "/2017-08-29/endpoints",
                    Some(json!({ "mode": "CREATE_ONLY" })),
                )
                .await,
            "mode",
            "DescribeEndpointsMode",
            &endpoints_mode,
        ),
        // A member NESTED in a list is named by its zero-based index in brackets, as the
        // caller wrote the array.
        (
            "StartJobsQuery with a filter key the model does not declare",
            emulator
                .send(
                    "POST",
                    "/2017-08-29/jobsQueries",
                    Some(json!({
                        "filterList": [{ "key": "queueName", "values": ["Default"] }]
                    })),
                )
                .await,
            "filterList.[0].key",
            "JobsQueryFilterKey",
            &filter_keys,
        ),
        (
            "StartJobsQuery with a bad filter key in the second object",
            emulator
                .send(
                    "POST",
                    "/2017-08-29/jobsQueries",
                    Some(json!({
                        "filterList": [
                            { "key": "queue", "values": ["Default"] },
                            { "key": "jobStatus", "values": ["SUBMITTED"] }
                        ]
                    })),
                )
                .await,
            "filterList.[1].key",
            "JobsQueryFilterKey",
            &filter_keys,
        ),
    ];

    for (case, reply, member, shape, values) in rows {
        let declared: Vec<String> = values.iter().map(|value| value.to_string()).collect();
        assert_bad_request(
            case,
            &invalid_enum_value_message(member, shape, &declared),
            &reply,
        );
    }

    // The sentence itself, anchored once: it names the member, the shape and its values,
    // tells the caller the member may be dropped, and closes with the API reference.
    assert_eq!(
        invalid_enum_value_message(
            "status",
            "QueueStatus",
            &["ACTIVE".to_string(), "PAUSED".to_string()]
        ),
        "You specified an invalid type for 'status'. Replace the value with a QueueStatus \
         (Valid values: 'ACTIVE', 'PAUSED'), or remove 'status' (if optional), then \
         resubmit your request. For more information, see the MediaConvert API reference: \
         https://docs.aws.amazon.com/mediaconvert/latest/apireference/resources.html",
        "case the sentence itself: got {:?}",
        invalid_enum_value_message(
            "status",
            "QueueStatus",
            &["ACTIVE".to_string(), "PAUSED".to_string()]
        )
    );

    // A refused value persists nothing: the queue the refused create named is not there.
    let absent = emulator.get_queue("enum-refusal").await;
    assert_eq!(
        absent.status, 404,
        "a refused create must persist no queue, got {} with body {}",
        absent.status, absent.body
    );

    // The DOCUMENTED edge of the same rule, pinned so it cannot change unnoticed: the shape
    // a refused enum member targets is identified by the value set the refusal carries
    // (`crate::state::enum_shape_of`), because the framework's violation carries the values
    // and not the shape's name — and `PresetListBy` and `JobTemplateListBy` declare the SAME
    // values, so for those two members the set identifies neither shape and this service has
    // no sentence to word. Both are still refused, and neither is named as a shape it might
    // not be. A change that lets the refusal carry the shape name (the framework's
    // `ViolationKind::EnumValue`) makes these two rows wordable, and this assertion is what
    // will then fail and send the reader to the catalogue.
    for (case, uri) in [
        ("ListPresets", "/2017-08-29/presets?listBy=AGE"),
        ("ListJobTemplates", "/2017-08-29/jobTemplates?listBy=AGE"),
    ] {
        let reply = emulator.send("GET", uri, None).await;
        assert_eq!(
            reply.status, 400,
            "case {case} with a key it does not list by: expected HTTP 400, got {} with \
             body {}",
            reply.status, reply.body
        );
        assert!(
            !reply
                .string("/message")
                .starts_with("You specified an invalid type for"),
            "case {case} with a key it does not list by: two shapes of this model share \
             this value set, so no shape may be named; got {}",
            reply.body
        );
    }
}
