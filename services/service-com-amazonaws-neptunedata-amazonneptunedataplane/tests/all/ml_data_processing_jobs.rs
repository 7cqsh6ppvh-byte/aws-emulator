// SPDX-License-Identifier: CC0-1.0

//! The neptunedata Neptune ML DATA-PROCESSING job list, end to end over HTTP.
//!
//! RULE: `ListMLDataProcessingJobs` reports the ids of the data-processing jobs this
//! engine's ML registry HOLDS — newest first, ties broken by job id so the order is total,
//! whatever status each job carries — at most `maxItems` of them (the member's documented
//! default when the request names none), and it changes nothing a later caller sees. A job
//! id another ML registry holds is not one this list reports, and an engine that holds no
//! data-processing job lists none.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes. The
//! registry is seeded the way the operation that MINTS a data-processing job writes it,
//! which is the only place these ids can come from.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::Value;
use service_com_amazonaws_neptunedata_amazonneptunedataplane::state::{
    ComAmazonawsNeptunedataAmazonneptunedataplaneState, MlJobRecord, DEFAULT_ML_LIST_MAX_ITEMS,
};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service. `neptune-db` is neptunedata's sigv4
/// signing name, and it is what routes a request to this service.
const SIGNED_FOR_NEPTUNE_DB: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/neptune-db/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The Region the credential scope above names, which is the Region the seeded ARNs carry.
const REGION: &str = "us-east-1";

/// The published bounds of `ListMLDataProcessingJobsInput$maxItems`.
/// Source: smithy_query(query="operation", operation="ListMLDataProcessingJobs") — `maxItems`
/// targets PositiveInteger with range {min: 1, max: 1024}, and the member's own
/// documentation reads "the maximum number of items to return (from 1 to 1024; the default
/// is 10)".
const MAX_ITEMS_BOUNDS: (i32, i32) = (1, 1024);

/// An IAM role ARN a request may name, which a list of ids this engine already holds reads
/// nothing of SageMaker or Amazon S3 for.
const NEPTUNE_ROLE_ARN: &str = "arn:aws:iam::000000000001:role/NeptuneMLRole";

/// One emulator: a router carrying only this service, over one shared engine. The engine is
/// handed back so a test can seed the registry the handler reports from.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`) without its shape namespace, or the empty string when
    /// the body is not a modelled error.
    fn error_code(&self) -> &str {
        self.body["__type"]
            .as_str()
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
    }

    /// The job ids this answer carries, in the order it carries them.
    fn listed_ids(&self) -> Vec<String> {
        self.body["ids"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|id| id.as_str().unwrap_or_default().to_string())
            .collect()
    }
}

async fn list_jobs(router: &MultiServiceRouter, query: &str) -> Answer {
    let request = ::http::Request::builder()
        .method("GET")
        .uri(format!("/ml/dataprocessing{query}"))
        .header("host", "neptune-db.us-east-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_NEPTUNE_DB)
        .body(Bytes::new())
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "GET /ml/dataprocessing{query} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// One seeded data-processing job: its id, how long before "now" it was created, and the
/// status it carries.
#[derive(Debug, Clone, Copy)]
struct Job {
    id: &'static str,
    created_secs_ago: u64,
    status: &'static str,
}

/// The seeded rows. The rows differ along everything the rule generalises over: WHEN each
/// job was created — two of them in the SAME instant, so the order has to be total rather
/// than whatever the registry happens to iterate — and which status each carries, from a job
/// still running to every way one can have ended. There are MORE rows than the member's
/// documented default, so a request that names no `maxItems` is answered a page rather than
/// everything.
const JOBS: [Job; 12] = [
    Job {
        id: "dp-00000000-0000-4000-8000-000000000001",
        created_secs_ago: 10,
        status: "InProgress",
    },
    // Created in the same instant as the row above, and listed after it because the job id
    // breaks the tie.
    Job {
        id: "dp-00000000-0000-4000-8000-000000000002",
        created_secs_ago: 10,
        status: "Completed",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000003",
        created_secs_ago: 20,
        status: "Completed",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000004",
        created_secs_ago: 30,
        status: "Failed",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000005",
        created_secs_ago: 40,
        status: "Stopped",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000006",
        created_secs_ago: 50,
        status: "Pending",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000007",
        created_secs_ago: 60,
        status: "InProgress",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000008",
        created_secs_ago: 70,
        status: "Completed",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000009",
        created_secs_ago: 80,
        status: "Completed",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000010",
        created_secs_ago: 90,
        status: "Stopping",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000011",
        created_secs_ago: 100,
        status: "Completed",
    },
    Job {
        id: "dp-00000000-0000-4000-8000-000000000012",
        created_secs_ago: 110,
        status: "Failed",
    },
];

/// A data-processing job id this list must never report, because the job it names lives in
/// the model-training registry instead.
const TRAINING_JOB_ID: &str = "training-00000000-0000-4000-8000-000000000001";

/// Put [`JOBS`] in the data-processing registry, plus one job in the model-training
/// registry, the way the operations that mint those jobs write them.
fn seed(engine: &engine::InMemoryEngine) {
    let now = SystemTime::now();
    let state = engine.state::<ComAmazonawsNeptunedataAmazonneptunedataplaneState>();
    let mut store = state.lock();
    for job in &JOBS {
        let record = record(job.id, now - Duration::from_secs(job.created_secs_ago), job.status);
        store.ml.data_processing_jobs.insert(job.id.to_string(), record);
    }
    let training = record(TRAINING_JOB_ID, now, "Completed");
    store
        .ml
        .model_training_jobs
        .insert(TRAINING_JOB_ID.to_string(), training);
}

fn record(id: &str, created_at: SystemTime, status: &str) -> MlJobRecord {
    MlJobRecord {
        id: id.to_string(),
        arn: ::engine::emulator_arn("sagemaker", REGION, &format!("processing-job/{id}")),
        created_at,
        status: status.to_string(),
        output_location: Some(format!("s3://neptune-ml/{id}/")),
    }
}

/// The seeded ids in the order the list must report them: newest first, ties broken by job
/// id.
fn newest_first() -> Vec<&'static str> {
    let mut listed: Vec<&Job> = JOBS.iter().collect();
    listed.sort_by_key(|job| (job.created_secs_ago, job.id));
    listed.into_iter().map(|job| job.id).collect()
}

#[tokio::test]
async fn an_engine_holding_no_data_processing_job_lists_none() {
    let Emulator { router, .. } = emulator();

    let answer = list_jobs(&router, "").await;
    assert_eq!(
        answer.status, 200,
        "case empty registry: expected 200, got {} with body {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.listed_ids(),
        Vec::<String>::new(),
        "case empty registry: expected no ids, got {:?}",
        answer.body
    );
}

#[tokio::test]
async fn the_list_reports_the_jobs_the_registry_holds_newest_first() {
    let Emulator { router, engine } = emulator();
    seed(&engine);

    let ordered = newest_first();
    let default_page: Vec<&str> = ordered
        .iter()
        .take(usize::try_from(DEFAULT_ML_LIST_MAX_ITEMS).unwrap_or(0))
        .copied()
        .collect();

    // The rows: how the request spells itself, and the ids that must come back. A request
    // naming no `maxItems` is answered the documented default; one naming the role Neptune
    // reaches SageMaker through is answered exactly the same page, because that role
    // decides nothing about which ids this engine holds.
    let role_query = format!("?neptuneIamRoleArn={NEPTUNE_ROLE_ARN}");
    let whole_query = format!("?maxItems={}", JOBS.len());
    let cases: [(&str, Vec<&str>); 3] = [
        ("", default_page.clone()),
        (role_query.as_str(), default_page.clone()),
        (whole_query.as_str(), ordered.clone()),
    ];

    for (query, expected) in cases {
        let answer = list_jobs(&router, query).await;
        assert_eq!(
            answer.status, 200,
            "case {query:?}: expected 200, got {} with body {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.listed_ids(),
            expected,
            "case {query:?}: expected {expected:?}, got {:?}",
            answer.body
        );
    }

    // Whatever status a job carries, the registry holds it, so the list reports it.
    let listed = list_jobs(&router, &format!("?maxItems={}", JOBS.len())).await.listed_ids();
    for job in &JOBS {
        assert!(
            listed.contains(&job.id.to_string()),
            "case {:?}: a {:?} job the registry holds must be listed, got {listed:?}",
            job.id,
            job.status
        );
    }

    // A job id another ML registry holds is not one this list reports: the lists report
    // their own registries.
    assert!(
        !listed.contains(&TRAINING_JOB_ID.to_string()),
        "case {TRAINING_JOB_ID:?}: a model-training job is not a data-processing job, got \
         {listed:?}"
    );
}

#[tokio::test]
async fn max_items_takes_the_newest_jobs_and_is_bounded_by_the_published_range() {
    let Emulator { router, engine } = emulator();
    seed(&engine);

    let ordered = newest_first();
    let (min_items, max_items) = MAX_ITEMS_BOUNDS;

    // Inside the published range the answer is the first `maxItems` ids of the same order,
    // so the newest jobs are the ones a bounded request sees. Both published bounds are
    // among the rows, 2 and 3 straddle the two jobs created in the same instant so the
    // tie-break decides which of them a bounded request sees, and the top bound is far
    // past the rows, so a page larger than the registry is the whole registry.
    for items in [min_items, 2, 3, DEFAULT_ML_LIST_MAX_ITEMS, max_items] {
        let answer = list_jobs(&router, &format!("?maxItems={items}")).await;
        assert_eq!(
            answer.status, 200,
            "case maxItems={items}: expected 200, got {} with body {:?}",
            answer.status, answer.body
        );
        let wanted: Vec<&str> = ordered
            .iter()
            .take(usize::try_from(items).unwrap_or(0))
            .copied()
            .collect();
        assert_eq!(
            answer.listed_ids(),
            wanted,
            "case maxItems={items}: expected {wanted:?}, got {:?}",
            answer.body
        );
    }

    // One past each published bound is outside the range the member publishes, so the
    // request is refused rather than served a guess: the request walk refuses the value the
    // modelled target shape excludes, and the handler refuses the one past the published
    // maximum, naming the member and the bounds it missed so the caller can fix the request
    // from the message.
    for (items, expected_code) in [
        (min_items - 1, "ValidationException"),
        (max_items + 1, "InvalidParameterException"),
    ] {
        let answer = list_jobs(&router, &format!("?maxItems={items}")).await;
        assert_eq!(
            answer.status, 400,
            "case maxItems={items}: a value outside {min_items}..={max_items} must be \
             refused, got {} with body {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            expected_code,
            "case maxItems={items}: expected {expected_code}, got {:?}",
            answer.body
        );
        if expected_code == "InvalidParameterException" {
            let message = answer.body["message"]
                .as_str()
                .or_else(|| answer.body["detailedMessage"].as_str())
                .unwrap_or_default();
            assert!(
                message.contains("maxItems") && message.contains(&max_items.to_string()),
                "case maxItems={items}: the refusal must name the member and the bound \
                 {max_items}, got {message:?}"
            );
        }
    }

    // The refusals left the registry exactly as it was.
    let after = list_jobs(&router, &format!("?maxItems={}", JOBS.len())).await;
    assert_eq!(
        after.listed_ids(),
        ordered,
        "a refused maxItems must not change the jobs the list reports, got {:?}",
        after.body
    );
}

#[tokio::test]
async fn listing_the_jobs_changes_nothing_a_later_caller_sees() {
    let Emulator { router, engine } = emulator();
    seed(&engine);

    let whole = format!("?maxItems={}", JOBS.len());
    let first = list_jobs(&router, &whole).await;
    // Narrower reads in between must not consume, reorder or retire anything.
    let _ = list_jobs(&router, "?maxItems=1").await;
    let _ = list_jobs(&router, "").await;
    let again = list_jobs(&router, &whole).await;

    assert_eq!(
        again.listed_ids(),
        first.listed_ids(),
        "a read must not change what a later caller sees: {:?} then {:?}",
        first.body,
        again.body
    );

    // And the registry itself still holds every seeded job, with the status each was
    // seeded with: a read reports the jobs, it does not move them on.
    let state = engine.state::<ComAmazonawsNeptunedataAmazonneptunedataplaneState>();
    let store = state.lock();
    for job in &JOBS {
        let held = store
            .ml
            .data_processing_jobs
            .get(job.id)
            .unwrap_or_else(|| panic!("case {:?}: the seeded job must still be held", job.id));
        assert_eq!(
            held.status, job.status,
            "case {:?}: expected status {:?}, got {:?}",
            job.id, job.status, held.status
        );
    }
}
