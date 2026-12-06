// SPDX-License-Identifier: CC0-1.0

//! `JobArn` is read in THREE stages, and the three refusals are distinct.
//!
//! RULE: an identifier member is first checked against the constraints its model
//! declares; a value that satisfies them is then checked for naming a resource the
//! endpoint serving the call answers for; and only such a value is resolved against the
//! resource it names — so a value outside the constraints is refused as MALFORMED (it
//! denotes nothing at all), one naming a resource of somewhere else is refused as OUT OF
//! SCOPE (it denotes a resource of an endpoint this is not), and a well-formed, in-scope
//! value that resolves to no resource is refused as unresolvable. Here that is `JobArn` on
//! every operation of this service: `@length` 1..256 plus
//! `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`
//! (`smithy_query(query="shape",shape="JobArn")`) decide the first stage; the partition
//! and Region the ARN addresses, and the job category its resource path carries, decide
//! the second; and the jobs the SageMaker control plane created decide the third. The
//! first two are `400 ValidationException` and the third is each operation family's own
//! client error; none of them writes anything, and all three state different facts, so a
//! client can tell a typo'd ARN from a call sent to the wrong endpoint from a job that is
//! gone.
//!
//! This suite pins the FIRST two stages and the boundary to the third. Which ARNs resolve
//! to a created job and which do not is `job_resolution.rs`: this
//! file used to assert that every pattern-valid ARN is SERVED, which the recorded service
//! does not do.
//!
//! The rows span what each stage generalises over: for the first, WHICH constraint the
//! value misses (the `@length` maximum and minimum, and the pattern in its partition,
//! service namespace, account, resource type and missing name segment); for the second,
//! WHICH of the three facts the ARN gets wrong and in which form, plus the rows that get
//! more than one wrong at once, over every operation; for the boundary, in-scope ARNs that
//! name no job the control plane created.
//!
//! Every answer goes over the wire through a [`MultiServiceRouter`], and the store is read
//! afterwards the way the NEXT request would read it, so what is pinned is the emulator's
//! HTTP behaviour.

use serde_json::json;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::state;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState as ServiceState;
use smithy_server_runtime::MultiServiceRouter;

// The shared harness: the wire-answer reduction and the job-directory setup every suite
// of this crate drives (`tests/all/harness.rs`).
use crate::harness::{
    create_job, create_job_at_arn, job_arn, mounted_service, send_in_region, Reply, ACCOUNT,
    COMPLETE_ROLLOUT_PATH, JOB_ARN_HEADER, REGION, SAMPLE_PATH, SAMPLE_STREAM_PATH,
    TRAJECTORY_ID_HEADER, UPDATE_REWARD_PATH,
};

/// `JobArn`'s modelled `@length` bounds
/// (`smithy_query(query="shape",shape="JobArn")`).
const JOB_ARN_MAX: usize = 256;

/// The categories the SageMaker control plane creates a job under, which are the only
/// categories a job ARN this endpoint answers for can carry.
///
/// Catalog source: `smithy_query(query="shape",shape="JobCategory",
/// model_path="services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json")`
/// — the control plane's own `JobCategory` enum, these seven values, written out here so
/// the expectation does not come from the code under test.
const JOB_CATEGORIES: [&str; 7] = [
    "AgentRFT",
    "SyntheticDataGeneration",
    "DataQualityEvaluation",
    "AgentRFTEvaluation",
    "GenAIEvaluation",
    "GapAnalysis",
    "DataTransformation",
];

/// Every operation of this service, with the URI the model binds it to
/// (`smithy_query(query="digest")`): all four carry `JobArn`, so all four read it in the
/// stages above.
const OPERATIONS: [(&str, &str); 4] = [
    ("Sample", SAMPLE_PATH),
    ("SampleWithResponseStream", SAMPLE_STREAM_PATH),
    ("CompleteRollout", COMPLETE_ROLLOUT_PATH),
    ("UpdateReward", UPDATE_REWARD_PATH),
];

/// The sentence a call whose `JobArn` is addressed to another Region is refused with,
/// written out here — the fixed text, the ARN the request spelled and the Region the
/// endpoint serves — rather than taken from the code under test.
fn mis_addressed_sentence(job_arn: &str) -> String {
    format!("Input arn {job_arn} does not match the current region {REGION}")
}

/// The sentence a call whose `JobArn` is of another partition is refused with.
fn unsupported_partition_sentence(job_arn: &str, partition: &str) -> String {
    format!("Input arn {job_arn} has unsupported partition {partition}")
}

/// The sentence a call whose `JobArn` names a category no job is created under is refused
/// with.
fn unrecognized_category_sentence(job_arn: &str, category: &str) -> String {
    format!("Unrecognized job category '{category}' in ARN: {job_arn}")
}

/// One call of the operation bound at `path`, carrying `arn` and the body and headers that
/// operation needs, so one row can drive every operation of this service.
///
/// Every call is addressed to [`REGION`], the Region this emulator serves, whatever Region
/// the row's own ARN names: the rule under test is what the service makes of an ARN that
/// disagrees with the Region serving the call, so the suite fixes that Region rather than
/// following the ARN (`harness::send_in_region`).
async fn call(router: &MultiServiceRouter, path: &str, arn: &str) -> Reply {
    match path {
        SAMPLE_PATH | SAMPLE_STREAM_PATH => {
            sample(router, path, arn, "traj-1", &chat_payload("go")).await
        }
        COMPLETE_ROLLOUT_PATH => {
            let body = json!({
                "TrajectoryId": "traj-1",
                // The `failed` mark is the one that ESTABLISHES a trajectory for a pair
                // nothing sampled, so a call this endpoint answers for is served rather
                // than reported absent for a reason of its own
                // (`rollout_operations_resolve_the_job.rs`).
                "Status": "failed",
                "ClientToken": "tok-complete",
            });
            send_in_region(
                router,
                REGION,
                path,
                &[(JOB_ARN_HEADER, arn), ("content-type", "application/json")],
                serde_json::to_vec(&body).expect("a serializable body"),
            )
            .await
        }
        UPDATE_REWARD_PATH => {
            let body = json!({
                "TrajectoryId": "traj-1",
                "Rewards": [1.0],
                "ClientToken": "tok-reward",
            });
            send_in_region(
                router,
                REGION,
                path,
                &[(JOB_ARN_HEADER, arn), ("content-type", "application/json")],
                serde_json::to_vec(&body).expect("a serializable body"),
            )
            .await
        }
        other => unreachable!("this model binds no operation at {other}"),
    }
}

async fn sample(
    router: &MultiServiceRouter,
    path: &str,
    job_arn: &str,
    trajectory_id: &str,
    payload: &[u8],
) -> Reply {
    send_in_region(
        router,
        REGION,
        path,
        &[
            (JOB_ARN_HEADER, job_arn),
            (TRAJECTORY_ID_HEADER, trajectory_id),
            ("content-type", "application/json"),
        ],
        payload.to_vec(),
    )
    .await
}

/// An OpenAI-compatible chat-completions request body.
fn chat_payload(text: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "messages": [{ "role": "user", "content": text }] }))
        .expect("a serializable payload")
}

/// The job-category segment that takes a job ARN to exactly `total` characters: the
/// segment this data plane's pattern leaves unbounded (`[a-zA-Z0-9_\-]+`), so the only
/// things a long ARN can fail are the `@length` maximum and the category catalog.
fn padded_category(total: usize) -> String {
    let fixed = job_arn("aws", REGION, ACCOUNT, "", "r");
    let padding = total
        .checked_sub(fixed.len())
        .expect("a target length longer than the ARN's fixed parts");
    "j".repeat(padding)
}

/// A job ARN of exactly `total` characters, padded in the job-category segment
/// ([`padded_category`]).
fn job_arn_of_length(total: usize) -> String {
    let arn = job_arn("aws", REGION, ACCOUNT, &padded_category(total), "r");
    assert_eq!(
        arn.len(),
        total,
        "the padded ARN must be exactly {total} characters, got {}",
        arn.len()
    );
    arn
}

/// RULE (stage one): a `JobArn` outside the modelled constraints is refused
/// `400 ValidationException` as MALFORMED — before any job is resolved, so the refusal
/// does not depend on which jobs exist — and nothing is written.
#[tokio::test]
async fn a_job_arn_outside_the_modelled_constraints_is_refused_as_malformed() {
    // Rows differ along WHICH constraint the value misses: the `@length` maximum (one
    // character past it), the `@length` minimum (the empty value), and the pattern — in
    // the partition, the service namespace, the account's digit count, the resource
    // type and the missing run segment.
    let one_past_max = job_arn_of_length(JOB_ARN_MAX + 1);
    let rows: Vec<(&str, String)> = vec![
        ("one character past the 256 maximum", one_past_max),
        ("the empty value, below the 1 minimum", String::new()),
        ("not an ARN at all", "a-job-of-my-own".to_string()),
        (
            "another service's namespace",
            job_arn("aws", "us-east-1", "123456789012", "AgentRFT", "run-1")
                .replace(":sagemaker:", ":bedrock:"),
        ),
        (
            "an account that is not twelve digits",
            job_arn("aws", "us-east-1", "12345", "AgentRFT", "run-1"),
        ),
        (
            "a resource that is not a job",
            "arn:aws:sagemaker:us-east-1:123456789012:endpoint/AgentRFT/run-1".to_string(),
        ),
        (
            "no run segment",
            "arn:aws:sagemaker:us-east-1:123456789012:job/AgentRFT".to_string(),
        ),
    ];

    for (case, arn) in rows {
        for path in [SAMPLE_PATH, SAMPLE_STREAM_PATH] {
            let (engine, router) = mounted_service();
            // A job DOES exist, under the ARN a correct request would carry, so a row is
            // refused because of its own value and not because the account holds no job.
            create_job(&engine, "AgentRFT", "run-1");

            let reply = sample(&router, path, &arn, "traj-1", &chat_payload("go")).await;
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "ValidationException"),
                "case {case:?} on {path}: expected 400 ValidationException, got {} {:?} / {}",
                reply.status,
                reply.error_type,
                reply.text()
            );
            assert!(
                !reply.message().is_empty()
                    && reply.message() != state::job_not_found_message(&arn),
                "case {case:?} on {path}: expected the malformed-value refusal rather than the \
                 job-not-found one, got {:?}",
                reply.message()
            );
            assert_eq!(
                reply.content_type.as_deref(),
                Some("application/json"),
                "case {case:?} on {path}: expected a restJson1 error document, got {:?}",
                reply.content_type
            );
            let held = engine.state::<ServiceState>().lock().trajectories.len();
            assert_eq!(
                held, 0,
                "case {case:?} on {path}: expected a refused call to write nothing, got {held} \
                 trajectory/ies"
            );
        }
    }
}

/// RULE (the boundary between the stages): an ARN this endpoint answers for — its own
/// partition, the Region serving the call and a category a job is created under — that
/// names no job the control plane created passes the first two stages and is refused by
/// the third: as unresolvable, naming the ARN the request carried, with the sentence the
/// unresolved job gets rather than a scope one.
#[tokio::test]
async fn a_well_formed_arn_that_can_name_no_created_job_is_refused_as_unresolvable() {
    // Rows differ along WHY no job resolves — another job of the same category exists, the
    // category is one nothing was created under, the name was never created — and along the
    // ARN's account and length, including the modelled 256-character maximum.
    let rows: Vec<(&str, String)> = vec![
        (
            "a name never created, in the minted account",
            job_arn("aws", REGION, ACCOUNT, "AgentRFT", "never-created"),
        ),
        (
            "a name never created, addressed through another account",
            job_arn("aws", REGION, "123456789012", "AgentRFT", "never-created"),
        ),
        (
            "a category nothing was created under",
            job_arn("aws", REGION, ACCOUNT, "DataTransformation", "run-1"),
        ),
        (
            "another job of the same category",
            job_arn("aws", REGION, ACCOUNT, "AgentRFT", "run-2"),
        ),
    ];

    for (case, arn) in rows {
        for path in [SAMPLE_PATH, SAMPLE_STREAM_PATH] {
            let (engine, router) = mounted_service();
            create_job(&engine, "AgentRFT", "run-1");

            let reply = sample(&router, path, &arn, "traj-1", &chat_payload("go")).await;
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "ValidationException"),
                "case {case:?} on {path}: expected 400 ValidationException, got {} {:?} / {}",
                reply.status,
                reply.error_type,
                reply.text()
            );
            assert!(
                reply.message().contains(&arn)
                    && reply.message() != mis_addressed_sentence(&arn),
                "case {case:?} on {path}: expected the unresolvable-job refusal to name the \
                 requested ARN {arn:?} and not a scope sentence, got {:?}",
                reply.message()
            );
            assert_eq!(
                reply.content_type.as_deref(),
                Some("application/json"),
                "case {case:?} on {path}: expected a restJson1 error document, got {:?}",
                reply.content_type
            );
            let held = engine.state::<ServiceState>().lock().trajectories.len();
            assert_eq!(
                held, 0,
                "case {case:?} on {path}: expected a refused call to write nothing, got {held} \
                 trajectory/ies"
            );
        }
    }
}

/// RULE (the second stage): a `JobArn` this endpoint does not answer for — one of another
/// partition, one addressed to another Region, or one whose job category no job is created
/// under — is refused `400 ValidationException` stating the fact about the ARN, on EVERY
/// operation of this service, before the job the ARN names is resolved, and with nothing
/// written.
#[tokio::test]
async fn a_job_arn_this_endpoint_does_not_answer_for_is_refused_before_the_job_is_resolved() {
    // Rows differ along WHICH of the three facts the ARN gets wrong and along the form of
    // the offending field: the partition (both of the non-commercial ones the member's
    // `aws[a-z\-]*` admits); the Region (another Region of the served partition, the empty
    // Region the pattern's `[a-z0-9\-]*` admits, which is the Region of no endpoint, and
    // the two neighbours of the served name a prefix comparison would let through — one the
    // served name is a prefix of and one that is a prefix of it); and the job category (a
    // name of no job kind, one carrying the `_` and `-` this data plane's pattern admits
    // where the control plane's does not, and one differing from a real category only in
    // case). Three rows break more than one of the facts at once, where the outermost ARN
    // field decides.
    //
    // The job is created AT THE ROW'S OWN ARN, so every one of these calls would resolve a
    // job if the ARN's scope were not read, and the refusal cannot be the unresolved one.
    let rows: Vec<(&str, String, String)> = vec![
        {
            let arn = job_arn("aws-cn", REGION, ACCOUNT, "AgentRFT", "run-1");
            (
                "another partition, otherwise addressed to the served Region",
                arn.clone(),
                unsupported_partition_sentence(&arn, "aws-cn"),
            )
        },
        {
            let arn = job_arn("aws-us-gov", REGION, "123456789012", "GapAnalysis", "run-2");
            (
                "the GovCloud partition",
                arn.clone(),
                unsupported_partition_sentence(&arn, "aws-us-gov"),
            )
        },
        {
            let arn = job_arn("aws-cn", "cn-north-1", ACCOUNT, "Widget", "run-3");
            (
                "another partition AND another Region AND an unknown category",
                arn.clone(),
                unsupported_partition_sentence(&arn, "aws-cn"),
            )
        },
        {
            let arn = job_arn("aws", "us-west-2", ACCOUNT, "AgentRFT", "run-4");
            (
                "another Region of the served partition",
                arn.clone(),
                mis_addressed_sentence(&arn),
            )
        },
        {
            let arn = job_arn("aws", "eu-west-1", ACCOUNT, "AgentRFTEvaluation", "run-5");
            (
                "another Region, evaluation category",
                arn.clone(),
                mis_addressed_sentence(&arn),
            )
        },
        {
            let arn = job_arn("aws", "", ACCOUNT, "AgentRFT", "run-6");
            (
                "the empty Region the pattern admits, which is no Region of this endpoint",
                arn.clone(),
                mis_addressed_sentence(&arn),
            )
        },
        {
            let arn = job_arn("aws", "us-east-10", ACCOUNT, "AgentRFT", "run-7");
            (
                "a Region name the served one is a prefix of",
                arn.clone(),
                mis_addressed_sentence(&arn),
            )
        },
        {
            let arn = job_arn("aws", "us-east", ACCOUNT, "AgentRFT", "run-8");
            (
                "a Region name that is a prefix of the served one",
                arn.clone(),
                mis_addressed_sentence(&arn),
            )
        },
        {
            let arn = job_arn("aws", "us-west-2", ACCOUNT, "Widget", "run-9");
            (
                "another Region AND an unknown category",
                arn.clone(),
                mis_addressed_sentence(&arn),
            )
        },
        {
            let arn = job_arn("aws", REGION, ACCOUNT, "Widget", "run-10");
            (
                "a category no job is created under",
                arn.clone(),
                unrecognized_category_sentence(&arn, "Widget"),
            )
        },
        {
            let arn = job_arn("aws", REGION, "123456789012", "rft_job_2", "run-11");
            (
                "a category carrying the underscore this pattern admits",
                arn.clone(),
                unrecognized_category_sentence(&arn, "rft_job_2"),
            )
        },
        {
            let arn = job_arn("aws", REGION, ACCOUNT, "agentic-rft", "run-12");
            (
                "a category carrying the hyphen this pattern admits",
                arn.clone(),
                unrecognized_category_sentence(&arn, "agentic-rft"),
            )
        },
        {
            let arn = job_arn("aws", REGION, ACCOUNT, "agentrft", "run-13");
            (
                "a category differing from a real one only in case",
                arn.clone(),
                unrecognized_category_sentence(&arn, "agentrft"),
            )
        },
        {
            // The longest ARN the member's `@length` admits: no category of that length
            // exists, so the modelled maximum is in scope of this stage and not of the
            // first one.
            let arn = job_arn_of_length(JOB_ARN_MAX);
            (
                "a category taking the ARN to the modelled 256-character maximum",
                arn.clone(),
                unrecognized_category_sentence(&arn, &padded_category(JOB_ARN_MAX)),
            )
        },
    ];

    for (case, arn, expected) in rows {
        for (operation, path) in OPERATIONS {
            let (engine, router) = mounted_service();
            create_job_at_arn(&engine, &arn);

            let reply = call(&router, path, &arn).await;
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "ValidationException"),
                "case {case:?} on {operation}: expected 400 ValidationException for an ARN this \
                 endpoint does not answer for, got {} {:?} / {}",
                reply.status,
                reply.error_type,
                reply.text()
            );
            assert_eq!(
                reply.message(),
                expected,
                "case {case:?} on {operation}: expected {expected:?}, got {:?}",
                reply.message()
            );
            assert_eq!(
                reply.content_type.as_deref(),
                Some("application/json"),
                "case {case:?} on {operation}: expected a restJson1 error document, got {:?}",
                reply.content_type
            );
            let held = engine.state::<ServiceState>().lock().trajectories.len();
            assert_eq!(
                held, 0,
                "case {case:?} on {operation}: expected a refused call to write nothing, got \
                 {held} trajectory/ies"
            );
        }
    }
}

/// RULE (the served half of the second stage): an ARN of the served partition, addressed to
/// the Region serving the call and naming a category a job IS created under, reaches the
/// job resolution — whatever its account — so none of the three scope sentences answers it
/// and a created job is served.
#[tokio::test]
async fn a_job_arn_this_endpoint_answers_for_reaches_the_job_resolution() {
    // Rows span the whole category catalog — including the four categories neither this
    // suite's refusals nor the other suites of this crate name — and the account, which
    // the scope reads nowhere.
    let accounts = [ACCOUNT, "123456789012"];
    for (index, category) in JOB_CATEGORIES.iter().enumerate() {
        let account = accounts[index % accounts.len()];
        let arn = job_arn("aws", REGION, account, category, "served-run");
        for (operation, path) in OPERATIONS {
            let (engine, router) = mounted_service();
            create_job_at_arn(&engine, &arn);

            let reply = call(&router, path, &arn).await;
            // The sampling pair serves the turn and `CompleteRollout` establishes the
            // trajectory; `UpdateReward` can only score one a seal has made eligible, so
            // its own answer for a resolved job is pinned by
            // `reward_resolution_precedes_its_own_checks.rs` and what this row shows for it
            // is that the scope let the call through.
            if path == UPDATE_REWARD_PATH {
                assert_eq!(
                    (reply.status, reply.error_code().as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {category:?} on {operation}: expected the resolution's own \
                     not-found answer rather than a scope refusal, got {} {:?} / {}",
                    reply.status,
                    reply.error_type,
                    reply.text()
                );
            } else {
                assert_eq!(
                    reply.status,
                    200,
                    "case {category:?} on {operation}: expected 200 for a created job this \
                     endpoint answers for, got {} {:?} / {}",
                    reply.status,
                    reply.error_type,
                    reply.text()
                );
            }
        }
    }
}
