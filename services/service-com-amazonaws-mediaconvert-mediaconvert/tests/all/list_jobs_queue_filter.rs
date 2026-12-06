// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of WHICH FORMS of a queue reference a jobs reader's `queue`
//! filter resolves.
//!
//! The rule every case below is one row of: a queue is REFERENCED in either of the two
//! forms the service hands one back in — the queue's name, or the queue ARN `CreateQueue`,
//! `GetQueue` and `ListQueues` report for it — so every door that resolves a queue
//! reference resolves both, and the two paged jobs readers report the same queue's jobs
//! whichever form the caller holds.
//! `smithy_query(query="doc",shape="ListJobsRequest",member="Queue")` is "Optional.
//! Provide a queue name to get back only jobs from that queue" and
//! `smithy_query(query="doc",shape="SearchJobsRequest",member="Queue")` is "Optional.
//! Provide a queue name, or a queue ARN, to return only jobs from that queue"; the
//! reference a client actually holds — the ARN every queue projection reports, and the
//! value `CreateJob`'s own `Queue` accepts — resolves at both. (The third reader, a jobs
//! query's `queue` filter key, is documented "Your Queue's name or ARN" and is pinned in
//! `tests/all/jobs_query.rs`.)
//!
//! The readers still differ in what an unresolvable reference gets: `SearchJobs` resolves
//! the reference against the account's queues and refuses one that names no queue, while
//! `ListJobs` narrows on the queue the value names and so simply keeps no job.
//!
//! A queue's name is stored exactly as its creator wrote it
//! (`tests/all/queue_name_identity.rs`), so a value that is NOT a MediaConvert queue ARN
//! is the whole name of a queue at both readers — including one that merely carries an
//! ARN's resource-id separator.
//!
//! Every case drives the real restJson1 wire path through the crate's one test harness, so
//! what is asserted is the bytes a client would see, never an internal call.

use std::collections::BTreeSet;

use serde_json::json;
use service_com_amazonaws_mediaconvert_mediaconvert::state::not_found_message;

use super::job_lifecycle::{queue_arn, settings, Emulator, Reply, ROLE};
use super::job_search::job_ids;
use super::resource_tagging::encode_label;

/// The two readers whose `queue` filter this suite drives, by the path each is bound to.
const LIST_JOBS: &str = "/2017-08-29/jobs";
const SEARCH_JOBS: &str = "/2017-08-29/search";

/// One read of `path`, narrowed by the `queue` value `reference`.
///
/// The value goes on the wire percent-encoded through the test binary's one encoding rule
/// ([`encode_label`]), so a row may carry any byte — a space, an ARN's `:` and `/`, a
/// character the query string reserves — and the handler still reads the value the row
/// states.
async fn filtered_by_queue(emulator: &Emulator, path: &str, reference: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!("{path}?queue={}", encode_label(reference)),
            None,
        )
        .await
}

/// A queue whose name carries the `:queues/` separator a MediaConvert queue ARN puts
/// before its resource name, WITHOUT being an ARN — so no reader may reduce it.
const ARN_LIKE_QUEUE: &str = "legacy:queues/alpha";

/// The jobs every case reads over, each on its own queue.
struct Fixture {
    /// On the queue `alpha`.
    alpha: String,
    /// A second job on the queue `alpha`.
    alpha_again: String,
    /// On the queue `beta`.
    beta: String,
    /// On the account's built-in queue.
    default_queue: String,
    /// On the queue [`ARN_LIKE_QUEUE`].
    arn_like: String,
}

impl Fixture {
    /// Every job, as the set a read with no narrowing filter reports.
    fn every_job(&self) -> BTreeSet<String> {
        BTreeSet::from([
            self.alpha.clone(),
            self.alpha_again.clone(),
            self.beta.clone(),
            self.default_queue.clone(),
            self.arn_like.clone(),
        ])
    }
}

/// Create the queues and the jobs, and answer the job ids by the label this suite names
/// them with.
async fn seed(emulator: &Emulator) -> Fixture {
    for name in ["alpha", "beta", ARN_LIKE_QUEUE] {
        let created = emulator.create_queue(json!({ "name": name })).await;
        assert_eq!(
            created.status, 201,
            "the fixture queue {name:?} must be created: got {} with body {}",
            created.status, created.body
        );
    }

    let mut ids = Vec::new();
    for (queue, modifier) in [
        ("alpha", "_alpha"),
        ("alpha", "_alpha_again"),
        ("beta", "_beta"),
        ("Default", "_default"),
        (ARN_LIKE_QUEUE, "_arn_like"),
    ] {
        let created = emulator
            .create_job(json!({
                "role": ROLE,
                "queue": queue,
                "settings": settings("s3://example-bucket/in/a.mp4", modifier)
            }))
            .await;
        assert_eq!(
            created.status, 201,
            "the fixture job {modifier:?} on {queue:?} must be created: got {} with body {}",
            created.status, created.body
        );
        ids.push(created.string("/job/id"));
    }

    let arn_like = ids.pop().unwrap_or_default();
    let default_queue = ids.pop().unwrap_or_default();
    let beta = ids.pop().unwrap_or_default();
    let alpha_again = ids.pop().unwrap_or_default();
    let alpha = ids.pop().unwrap_or_default();

    Fixture {
        alpha,
        alpha_again,
        beta,
        default_queue,
        arn_like,
    }
}

/// One row of the reference-form table: how a failing assertion names it, the `queue`
/// value it sends, and the queue that value REFERENCES — `None` for a value that
/// references no queue this account holds, which `ListJobs` answers with an empty page
/// and `SearchJobs` with the member-naming 404.
type Row<'a> = (&'a str, String, Option<&'a BTreeSet<String>>);

/// Both readers narrow by the queue a reference names, in either form a queue is
/// referenced in.
///
/// One table of reference forms, driven through both readers: a plain name, a name padded
/// with whitespace (a different name), the built-in queue's name, a name no queue holds,
/// the ARN of a queue that holds jobs, the ARN of the built-in queue, the ARN of a queue
/// nobody created, the bare `queues/<name>` resource id of an ARN, and the name of a queue
/// that carries an ARN's resource-id separator without being an ARN.
///
/// The one place the readers differ is what an unresolvable reference gets, out of each
/// member's own documentation: `SearchJobs`' is a queue REFERENCE resolved against the
/// account's queues, so a value that resolves to no queue is refused (the rule
/// `tests/all/request_parameter_refusals.rs` owns), while `ListJobs` narrows to the queue
/// the value names and keeps no job for a queue nothing holds.
#[tokio::test]
async fn each_jobs_reader_narrows_by_the_queue_a_reference_names() {
    let emulator = Emulator::new();
    let jobs = seed(&emulator).await;

    let on_alpha = BTreeSet::from([jobs.alpha.clone(), jobs.alpha_again.clone()]);
    let on_beta = BTreeSet::from([jobs.beta.clone()]);
    let on_default = BTreeSet::from([jobs.default_queue.clone()]);
    let on_arn_like = BTreeSet::from([jobs.arn_like.clone()]);
    let none: BTreeSet<String> = BTreeSet::new();

    // (case, the `queue` value, the jobs of the queue it references)
    let cases: Vec<Row> = vec![
        ("a queue name", "alpha".to_string(), Some(&on_alpha)),
        ("another queue name", "beta".to_string(), Some(&on_beta)),
        (
            "the built-in queue's name",
            "Default".to_string(),
            Some(&on_default),
        ),
        ("a name no queue holds", "no-such-queue".to_string(), None),
        (
            "a name padded with whitespace, which no queue holds",
            "alpha ".to_string(),
            None,
        ),
        // The crux: the ARN form of a reference names the same queue its name does, at
        // every reader that resolves a queue reference.
        (
            "the ARN of a queue that holds jobs",
            queue_arn("alpha"),
            Some(&on_alpha),
        ),
        (
            "the ARN of the built-in queue",
            queue_arn("Default"),
            Some(&on_default),
        ),
        (
            "the ARN of a queue nobody created",
            queue_arn("no-such-queue"),
            None,
        ),
        // A resource id on its own is not an ARN, so neither reader reduces it: the whole
        // value is a queue name, which no queue holds.
        (
            "the resource id of a queue's ARN, without the ARN",
            "queues/alpha".to_string(),
            None,
        ),
        // Nor is a value that merely carries the separator an ARN puts before the
        // resource name: it is the whole name of a queue, for both readers.
        (
            "a queue name carrying an ARN's resource-id separator",
            ARN_LIKE_QUEUE.to_string(),
            Some(&on_arn_like),
        ),
    ];

    for (case, reference, referenced) in cases {
        // `ListJobs` narrows: a row whose reference names a queue is that queue's jobs,
        // and a row that names none keeps no job.
        let expected_listed = referenced.unwrap_or(&none);
        let case_listed = format!("{LIST_JOBS} narrowed by {case} ({reference:?})");
        let reply = filtered_by_queue(&emulator, LIST_JOBS, &reference).await;
        assert_eq!(
            reply.status, 200,
            "case {case_listed:?}: expected HTTP 200, got {} with body {}",
            reply.status, reply.body
        );
        let reported: BTreeSet<String> = job_ids(&reply).into_iter().collect();
        assert_eq!(
            &reported, expected_listed,
            "case {case_listed:?}: expected the jobs {expected_listed:?}, got {reported:?} \
             from body {}",
            reply.body
        );

        // `SearchJobs` resolves the reference first: a row it resolves reports the jobs it
        // keeps, and a row it resolves to no queue is the member-naming 404.
        let case_searched = format!("{SEARCH_JOBS} narrowed by {case} ({reference:?})");
        let reply = filtered_by_queue(&emulator, SEARCH_JOBS, &reference).await;
        match referenced {
            Some(expected) => {
                assert_eq!(
                    reply.status, 200,
                    "case {case_searched:?}: expected HTTP 200, got {} with body {}",
                    reply.status, reply.body
                );
                let reported: BTreeSet<String> = job_ids(&reply).into_iter().collect();
                assert_eq!(
                    &reported, expected,
                    "case {case_searched:?}: expected the jobs {expected:?}, got {reported:?} \
                     from body {}",
                    reply.body
                );
            }
            None => {
                assert_eq!(
                    reply.status, 404,
                    "case {case_searched:?}: a reference resolving to no queue must be \
                     refused, expected HTTP 404, got {} with body {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.string("/message"),
                    not_found_message("queue"),
                    "case {case_searched:?}: expected the member-naming lookup refusal, got {}",
                    reply.body
                );
            }
        }
    }

    // A narrowed read is still a report: every job is where it was afterwards.
    let unfiltered = emulator.send("GET", LIST_JOBS, None).await;
    let reported: BTreeSet<String> = job_ids(&unfiltered).into_iter().collect();
    assert_eq!(
        reported,
        jobs.every_job(),
        "expected the stored jobs {:?} after the narrowed reads, got {reported:?} from body {}",
        jobs.every_job(),
        unfiltered.body
    );
}

/// The narrowing a client that holds nothing but the ARN performs: the value every queue
/// projection reports is the value a jobs reader resolves.
///
/// A client creates a queue, keeps the `Arn` the create handed back, submits a job with it
/// and then narrows on it — the loop a "wait until my job is listed" poll runs — so the
/// reference never passes through a queue NAME at all.
#[tokio::test]
async fn a_client_holding_only_the_queue_arn_lists_that_queue_s_jobs() {
    let emulator = Emulator::new();
    let created = emulator.create_queue(json!({ "name": "arn-only" })).await;
    assert_eq!(
        created.status, 201,
        "the fixture queue must be created: got {} with body {}",
        created.status, created.body
    );
    let reference = created.string("/queue/arn");
    assert!(
        reference.starts_with("arn:"),
        "CreateQueue must report the queue's ARN, got {}",
        created.body
    );

    let job = emulator
        .create_job(json!({
            "role": ROLE,
            "queue": &reference,
            "settings": settings("s3://example-bucket/in/a.mp4", "_arn_only")
        }))
        .await;
    assert_eq!(
        job.status, 201,
        "a job submitted with the queue's ARN must be created: got {} with body {}",
        job.status, job.body
    );
    let id = job.string("/job/id");

    for (reader, path) in [("ListJobs", LIST_JOBS), ("SearchJobs", SEARCH_JOBS)] {
        for query in ["", "&status=SUBMITTED"] {
            let case = format!("{reader} by ARN with {query:?}");
            let reply = emulator
                .send(
                    "GET",
                    &format!("{path}?queue={}{query}", encode_label(&reference)),
                    None,
                )
                .await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with body {}",
                reply.status, reply.body
            );
            let reported = job_ids(&reply);
            assert_eq!(
                reported,
                vec![id.clone()],
                "case {case:?}: expected the job {id:?} the ARN's queue holds, got \
                 {reported:?} from body {}",
                reply.body
            );
        }
    }
}

/// The same rule at its sharpest: a queue whose own NAME is an ARN.
///
/// The name is stored byte for byte, so the queue is still addressed by it through the
/// operations that take a queue's own `Name`; a jobs reader, which takes a queue
/// REFERENCE, resolves that value to the queue the ARN names — the same queue both readers
/// resolve it to — rather than to the queue that happens to be named after it.
#[tokio::test]
async fn a_queue_whose_name_is_an_arn_is_still_addressed_by_that_name() {
    let emulator = Emulator::new();
    let jobs = seed(&emulator).await;
    // A queue literally NAMED the ARN of the queue `alpha`, beside `alpha` itself.
    let impostor = queue_arn("alpha");
    let created = emulator.create_queue(json!({ "name": impostor })).await;
    assert_eq!(
        created.status, 201,
        "the ARN-named fixture queue must be created: got {} with body {}",
        created.status, created.body
    );
    assert_eq!(
        created.string("/queue/name"),
        impostor,
        "the queue's name must be stored byte for byte, got {}",
        created.body
    );

    // Its own `Name` is not a reference, so the queue is read back under the name it holds.
    let fetched = emulator.get_queue(&encode_label(&impostor)).await;
    assert_eq!(
        fetched.status, 200,
        "case {impostor:?}: GetQueue must report the queue named by that value, got {} with \
         body {}",
        fetched.status, fetched.body
    );
    assert_eq!(
        fetched.string("/queue/name"),
        impostor,
        "case {impostor:?}: GetQueue must report the stored name, got {}",
        fetched.body
    );

    // Both jobs readers resolve the value as the reference it is: the jobs of `alpha`.
    let on_alpha = BTreeSet::from([jobs.alpha.clone(), jobs.alpha_again.clone()]);
    for (reader, path) in [("ListJobs", LIST_JOBS), ("SearchJobs", SEARCH_JOBS)] {
        let reply = filtered_by_queue(&emulator, path, &impostor).await;
        assert_eq!(
            reply.status, 200,
            "case {reader} {impostor:?}: expected HTTP 200, got {} with body {}",
            reply.status, reply.body
        );
        let reported: BTreeSet<String> = job_ids(&reply).into_iter().collect();
        assert_eq!(
            reported, on_alpha,
            "case {reader} {impostor:?}: a queue reference names the queue its ARN names, so \
             expected {on_alpha:?}, got {reported:?} from body {}",
            reply.body
        );
    }
}
