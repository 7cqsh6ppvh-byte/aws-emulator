// SPDX-License-Identifier: CC0-1.0

//! `ListCollaborationTrainedModelInferenceJobs`, `ListTrainedModelInferenceJobs` and
//! `CancelTrainedModelInferenceJob`, end to end over HTTP.
//!
//! The rule under test for the LIST: the call reports exactly the persisted trained model
//! inference
//! jobs whose collaboration is the one the request names, whose region is the endpoint
//! the request reached, and which ran the trained model and the model version the
//! request filters on — each projected from the stored record as a
//! `CollaborationTrainedModelInferenceJobSummary`, in the one stable order the store's
//! ARN keys give, paged by `maxResults` with `nextToken` resuming. So a collaboration
//! holding none is reported as an empty list rather than refused.
//!
//! The rule under test for the CANCEL (at the end of this file): a job is addressed by
//! BOTH labels of its route — the membership it was started under and its own ARN — so the
//! cancel stops the run of the one job this regional endpoint holds under that membership
//! for that ARN, and refuses anything else as not found; the job it stops carries
//! `CANCEL_PENDING` from the call on and the clock owes it `INACTIVE`, while a job whose
//! run has already stopped is left exactly as it was, because the operation is modelled
//! `@idempotent`. The cancel's cases live beside the list's because both read and write
//! the one persisted job record and the list is how a cancelled job is read back
//! (`GetTrainedModelInferenceJob` is still a scaffold stub with its own issue); this crate
//! still declares its suites by hand in `tests/all.rs`, which a fix may not edit.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. `StartTrainedModelInferenceJob` is still a scaffold stub with its own
//! issue, so the records each case reports on are written into the SAME store the
//! handler reads through `crate::state::service_state`: this crate's state module,
//! reached from the one shared engine the router was built over.
//!
//! The rule under test for the START's REFERENCED RESOURCE (at the end of this file): a start
//! resolves the configured model algorithm association the REQUEST names inside the
//! collaboration the membership in its path belongs to, and refuses one that is not there
//! with the modelled `AccessDeniedException` (403) stating the resource type, the ARN the
//! request carried and that collaboration; an association the request named none of is the
//! one the model was trained through, so a refusal about it is stated through the trained
//! model the request did name. Those cases live beside the list's and the cancel's because
//! all three turn on the one persisted trained-model-inference chain, and this crate still
//! declares its suites by hand in `tests/all.rs`, which a fix may not edit.
//!
//! The rule under test for the MEMBERSHIP-SCOPED LIST (at the end of this file): the same
//! rule over the other scope the one job record is reported through —
//! `ListTrainedModelInferenceJobs` reports exactly the persisted jobs whose MEMBERSHIP is
//! the one the request names, whose region is the endpoint the request reached, and which
//! ran the trained model and the model version the request filters on, each projected as a
//! `TrainedModelInferenceJobSummary` (the projection that names no creator account), in
//! the one stable order the store's ARN keys give, paged by `maxResults` with `nextToken`
//! resuming — so a membership holding none is reported as an empty list rather than
//! refused. Its cases live here for the same reason the cancel's do: they read the one
//! persisted job record, the cancel is the write they read back, and this crate still
//! declares its suites by hand in `tests/all.rs`, which a fix may not edit.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::ops::types::{
    InferenceOutputConfiguration, InferenceReceiverMember,
};
use service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::state::{
    ml_input_channel_arn, trained_model_arn, trained_model_inference_job_arn,
    ComAmazonawsCleanroomsmlAwsstarkcontrolserviceState, PendingTransition,
    TrainedModelInferenceJob,
};
use service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness every suite in this crate drives the router through, defined once in
// the sibling suite rather than copied here.
use crate::training_dataset_audience_model_lifecycle::{
    label, signed_call, timestamp_seconds, Answer,
};
// The two-service fixture a membership is created through, and the two creates an
// association is really made by, all defined once in the suite that owns the
// membership-scoped cases rather than copied here: a Clean Rooms ML job is addressed under a
// Clean Rooms membership, so the cases below address jobs under memberships Clean Rooms' own
// create persisted, and name associations that service's own create minted.
use crate::configured_model_algorithm_associations::{
    collaboration_with_membership, create_algorithm, create_association, two_service_emulator,
};
// The trained model an inference-job start references, built and seeded by the suite that
// owns the trained model's own cases.
use crate::collaboration_trained_models::{
    association_arn, seed as seed_trained_model, trained_model,
};

/// The region the requests in this suite are signed for, unless a case signs for another.
const REGION: &str = "us-east-2";

/// A second endpoint, for the cases that pin that a Clean Rooms ML endpoint reports its
/// own region's resources and no others.
const OTHER_REGION: &str = "eu-central-1";

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`),
/// spelled out here rather than imported so a wrong account in the handler fails.
const ACCOUNT: &str = "000000000000";

/// Another account id, for the member that receives the inference output — a 12-digit
/// `AccountId`.
const RECEIVER_ACCOUNT: &str = "123456789012";

/// A third account id, for the member paying for the inference.
const PAYER_ACCOUNT: &str = "210987654321";

/// Every value `TrainedModelInferenceJobStatus` admits, from
/// `smithy_query(query="shape", shape="TrainedModelInferenceJobStatus")`. The cases below
/// report jobs carrying entries the issue never cited, so no handler can special-case one
/// spelling.
const INFERENCE_JOB_STATUSES: &[&str] = &[
    "CREATE_PENDING",
    "CREATE_IN_PROGRESS",
    "CREATE_FAILED",
    "ACTIVE",
    "CANCEL_PENDING",
    "CANCEL_IN_PROGRESS",
    "CANCEL_FAILED",
    "INACTIVE",
];

/// Every value `MetricsStatus` and `LogsStatus` admit, from
/// `smithy_query(query="shape", shape="MetricsStatus,LogsStatus")`.
const PUBLISH_STATUSES: &[&str] = &["PUBLISH_SUCCEEDED", "PUBLISH_FAILED"];

/// The largest page `ListCollaborationTrainedModelInferenceJobsRequest$maxResults` admits
/// (`@range(min: 1, max: 100)`), spelled out rather than imported so a wrong ceiling in
/// the handler fails.
const MAX_RESULTS_CEILING: i64 = 100;

/// One emulator: a router carrying only this service, over one shared engine, and the
/// handle to that engine — the store the handler reads is the store a case seeds.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// A `UUID` (`^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`) built from
/// `index`, so a case can name as many distinct collaborations, memberships or versions
/// as it needs.
fn uuid(index: u32) -> String {
    format!("{index:08x}-2222-4333-8444-{index:012x}")
}

/// An instant that is the same on every run, so a seeded `createTime` is checked against
/// a value no clock can drift away from.
fn instant(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// The seconds since the Unix epoch of a seeded instant, as the wire reports a
/// `date-time` timestamp.
fn epoch_seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .expect("the seeded instant is past the Unix epoch")
        .as_secs()
}

/// Where an inference job's output goes: `InferenceOutputConfiguration` requires exactly
/// one receiving member (`InferenceReceiverMembers` is `@length(min: 1, max: 1)`).
fn output_configuration(accept: &str, receiver: &str) -> InferenceOutputConfiguration {
    InferenceOutputConfiguration {
        accept: accept.to_string(),
        members: vec![InferenceReceiverMember {
            account_id: receiver.to_string(),
        }],
    }
}

/// One trained model inference job to persist: the required members, with the optional
/// ones absent. A case sets only what it varies.
fn inference_job(
    collaboration: &str,
    membership: &str,
    region: &str,
    id: &str,
) -> TrainedModelInferenceJob {
    TrainedModelInferenceJob {
        arn: trained_model_inference_job_arn(membership, id, region),
        region: region.to_string(),
        membership_identifier: membership.to_string(),
        collaboration_identifier: collaboration.to_string(),
        name: format!("job-{id}"),
        trained_model_arn: trained_model_arn(membership, "model-0", region),
        trained_model_version_identifier: None,
        configured_model_algorithm_association_arn: None,
        output_configuration: output_configuration("application/json", RECEIVER_ACCOUNT),
        description: None,
        creator_account_id: ACCOUNT.to_string(),
        ml_model_inference_payer_account_id: None,
        metrics_status: None,
        metrics_status_details: None,
        logs_status: None,
        logs_status_details: None,
        tags: Default::default(),
        status: "ACTIVE".to_string(),
        pending: None,
        create_time: instant(1_760_000_000),
        update_time: instant(1_760_000_060),
    }
}

/// Write `job` into the store the handler reads, and answer the ARN it is keyed by.
fn seed(engine: &engine::InMemoryEngine, job: TrainedModelInferenceJob) -> String {
    let arn = job.arn.clone();
    engine
        .state::<ComAmazonawsCleanroomsmlAwsstarkcontrolserviceState>()
        .lock()
        .trained_model_inference_jobs
        .insert(arn.clone(), job);
    arn
}

/// `ListCollaborationTrainedModelInferenceJobs` on `collaboration`, through `region`'s
/// endpoint, with `query` appended verbatim.
async fn list(
    router: &MultiServiceRouter,
    region: &str,
    collaboration: &str,
    query: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!("/collaborations/{collaboration}/trained-model-inference-jobs{query}"),
        None,
    )
    .await
}

/// The summaries the call reported, in the order it reported them.
fn summaries(answer: &Answer) -> Vec<Value> {
    answer.body["collaborationTrainedModelInferenceJobs"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "ListCollaborationTrainedModelInferenceJobs must return a \
                 collaborationTrainedModelInferenceJobs list: {:?}",
                answer.body
            )
        })
        .clone()
}

/// The `trainedModelInferenceJobArn` of each reported summary, in the reported order.
fn listed_arns(answer: &Answer) -> Vec<String> {
    summaries(answer)
        .iter()
        .map(|summary| {
            summary["trainedModelInferenceJobArn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Assert `observed` is exactly the summary `expected` describes: every member reported
/// with the stored value, and no member the record does not hold.
fn assert_summary(case: &str, expected: &Value, observed: &Value) {
    let expected_members = expected
        .as_object()
        .expect("a case describes a summary as a JSON object");
    let observed_members = observed
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected a summary object, got {observed:?}"));
    for (member, value) in expected_members {
        let reported = observed_members.get(member).unwrap_or_else(|| {
            panic!("case {case:?}: member {member:?} is missing from {observed:?}")
        });
        if member.ends_with("Time") {
            let expected_seconds = timestamp_seconds(value);
            let reported_seconds = timestamp_seconds(reported);
            assert!(
                (expected_seconds - reported_seconds).abs() < 0.001,
                "case {case:?}: member {member:?} was stored as {value:?} but is reported as \
                 {reported:?}"
            );
            continue;
        }
        assert_eq!(
            reported, value,
            "case {case:?}: member {member:?} was stored as {value:?} but is reported as \
             {reported:?}"
        );
    }
    let extra: Vec<&String> = observed_members
        .keys()
        .filter(|member| !expected_members.contains_key(*member))
        .collect();
    assert!(
        extra.is_empty(),
        "case {case:?}: the summary reports {extra:?}, which the stored record does not hold: \
         {observed:?}"
    );
}

/// Before any inference job is started, every collaboration holds none — and a
/// collaboration holding none is reported as an empty list, not refused: the operation
/// models no not-found error for a collaboration.
///
/// The rows differ along why the collaboration holds nothing: an empty store, a store
/// holding other collaborations' jobs only, and a store holding that collaboration's own
/// jobs in another region only.
#[tokio::test]
async fn a_collaboration_holding_no_inference_jobs_reports_an_empty_list() {
    let (router, engine) = emulator();

    let cases: &[(&str, u32)] = &[
        ("empty store", 1),
        ("only other collaborations hold inference jobs", 2),
        ("this collaboration's inference jobs are in another region", 3),
    ];

    for (case, index) in cases.iter().copied() {
        let asked_about = uuid(index);
        match case {
            "only other collaborations hold inference jobs" => {
                for other in [index + 100, index + 200] {
                    seed(
                        &engine,
                        inference_job(&uuid(other), &uuid(other), REGION, &format!("j{other}")),
                    );
                }
            }
            "this collaboration's inference jobs are in another region" => {
                seed(
                    &engine,
                    inference_job(&asked_about, &uuid(index + 300), OTHER_REGION, "elsewhere"),
                );
            }
            _ => {}
        }

        let answer = list(&router, REGION, &asked_about, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            summaries(&answer).is_empty(),
            "case {case:?}: expected no summaries, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.at("nextToken"),
            Value::Null,
            "case {case:?}: a page that ends the list carries no nextToken, got {:?}",
            answer.body
        );
    }
}

/// An inference job is reported through its OWN collaboration and its own region's
/// endpoint, and through no other: the same store serves each view only what it holds.
///
/// The rows differ in how many jobs a collaboration holds (none, one, several), in how
/// many memberships they are spread over, and in the region they were started in.
#[tokio::test]
async fn inference_jobs_are_reported_only_through_their_own_collaboration_and_region() {
    let (router, engine) = emulator();

    // (case, collaboration, region, how many memberships, jobs per membership)
    let cases: &[(&str, u32, &str, u32, u32)] = &[
        ("one job, one membership", 10, REGION, 1, 1),
        ("three jobs in one membership", 11, REGION, 1, 3),
        ("four jobs across two memberships", 12, REGION, 2, 2),
        ("one job in the other region", 13, OTHER_REGION, 1, 1),
        ("two memberships in the other region", 14, OTHER_REGION, 2, 1),
        ("no jobs at all", 15, REGION, 0, 0),
    ];

    let mut expected: Vec<(&str, String, &str, Vec<String>)> = Vec::new();
    for (case, index, region, memberships, per_membership) in cases.iter().copied() {
        let collaboration = uuid(index);
        let mut arns = Vec::new();
        for membership_index in 0..memberships {
            let membership = uuid(100 * index + membership_index);
            for job_index in 0..per_membership {
                arns.push(seed(
                    &engine,
                    inference_job(
                        &collaboration,
                        &membership,
                        region,
                        &format!("job-{membership_index}-{job_index}"),
                    ),
                ));
            }
        }
        arns.sort();
        expected.push((case, collaboration, region, arns));
    }

    for (case, collaboration, region, arns) in &expected {
        let answer = list(&router, region, collaboration, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            &listed_arns(&answer),
            arns,
            "case {case:?}: expected exactly this collaboration's inference jobs, in ARN order"
        );

        // The other endpoint reports none of them, unless it holds its own.
        let elsewhere = if *region == REGION { OTHER_REGION } else { REGION };
        let across = list(&router, elsewhere, collaboration, "").await;
        assert_eq!(
            across.status, 200,
            "case {case:?}: expected HTTP 200 from {elsewhere}, got {} with {:?}",
            across.status, across.body
        );
        assert!(
            listed_arns(&across).is_empty(),
            "case {case:?}: {elsewhere}'s endpoint must report none of {region}'s inference \
             jobs, got {:?}",
            across.body
        );
    }
}

/// Each reported summary is the `CollaborationTrainedModelInferenceJobSummary` projection
/// of the stored record: every member comes back as it was stored, and an optional member
/// the record does not hold is not reported at all.
///
/// The rows differ along what the projection generalises over — the status, whether the
/// description, the model version, the association, the payer account and the metrics and
/// logs statuses are set, the output configuration's accept type and receiver, the name,
/// and the create/update instants.
#[tokio::test]
async fn a_summary_projects_the_stored_record() {
    let (router, engine) = emulator();
    let collaboration = uuid(20);
    let membership = uuid(21);

    let mut expected: Vec<(String, Value)> = Vec::new();
    for (index, status) in INFERENCE_JOB_STATUSES.iter().enumerate() {
        let id = format!("job-{index}");
        let mut record = inference_job(&collaboration, &membership, REGION, &id);
        record.status = (*status).to_string();
        record.create_time = instant(1_700_000_000 + index as u64);
        record.update_time = instant(1_700_000_500 + index as u64);
        record.output_configuration = output_configuration(
            // `InferenceOutputConfiguration$accept` is a 0..256 string; rows alternate so
            // a handler that reports one fixed content type fails here.
            if index % 2 == 0 {
                "application/json"
            } else {
                "text/csv"
            },
            if index % 3 == 0 {
                RECEIVER_ACCOUNT
            } else {
                PAYER_ACCOUNT
            },
        );
        // Every other row carries the optional members, so a handler that always
        // reports them, or never does, fails here.
        if index % 2 == 0 {
            record.description = Some(format!("the {status} job"));
            record.trained_model_version_identifier = Some(uuid(2_000 + index as u32));
            record.configured_model_algorithm_association_arn = Some(format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}\
                 /configured-model-algorithm-association/assoc-{index}"
            ));
            record.ml_model_inference_payer_account_id = Some(PAYER_ACCOUNT.to_string());
            record.metrics_status = Some(PUBLISH_STATUSES[index % PUBLISH_STATUSES.len()].to_string());
            record.metrics_status_details = Some(format!("metrics of job {index}"));
            record.logs_status = Some(PUBLISH_STATUSES[(index + 1) % PUBLISH_STATUSES.len()].to_string());
            record.logs_status_details = Some(format!("logs of job {index}"));
        }
        if index == 1 {
            // `NameString` admits 1..63 characters; a one-character name is the shortest
            // the model allows.
            record.name = "j".to_string();
        }

        let mut summary = json!({
            "trainedModelInferenceJobArn": &record.arn,
            "membershipIdentifier": &membership,
            "collaborationIdentifier": &collaboration,
            "trainedModelArn": &record.trained_model_arn,
            "name": &record.name,
            "status": &record.status,
            "creatorAccountId": ACCOUNT,
            "outputConfiguration": {
                "accept": &record.output_configuration.accept,
                "members": [{
                    "accountId": &record.output_configuration.members[0].account_id,
                }],
            },
            "createTime": epoch_seconds(record.create_time),
            "updateTime": epoch_seconds(record.update_time),
        });
        for (member, value) in [
            ("description", record.description.as_deref()),
            (
                "trainedModelVersionIdentifier",
                record.trained_model_version_identifier.as_deref(),
            ),
            (
                "configuredModelAlgorithmAssociationArn",
                record.configured_model_algorithm_association_arn.as_deref(),
            ),
            (
                "mlModelInferencePayerAccountId",
                record.ml_model_inference_payer_account_id.as_deref(),
            ),
            ("metricsStatus", record.metrics_status.as_deref()),
            (
                "metricsStatusDetails",
                record.metrics_status_details.as_deref(),
            ),
            ("logsStatus", record.logs_status.as_deref()),
            ("logsStatusDetails", record.logs_status_details.as_deref()),
        ] {
            if let Some(value) = value {
                summary[member] = json!(value);
            }
        }
        expected.push((seed(&engine, record), summary));
    }

    let answer = list(&router, REGION, &collaboration, "").await;
    assert_eq!(
        answer.status, 200,
        "listing the collaboration must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    let reported = summaries(&answer);
    assert_eq!(
        reported.len(),
        expected.len(),
        "expected one summary per stored inference job, got {:?}",
        answer.body
    );
    expected.sort_by(|left, right| left.0.cmp(&right.0));
    for ((arn, want), got) in expected.iter().zip(reported.iter()) {
        assert_summary(arn, want, got);
    }
}

/// The request filters on the trained model, and on the version of that model: a job is
/// reported only when it ran what the request names, and a filter naming something no job
/// ran reports the empty list.
///
/// The rows differ along which filter members the request carries, and along what the
/// store holds for them: two models under two memberships, versioned and unversioned jobs.
#[tokio::test]
async fn the_filters_narrow_the_list_to_the_model_and_version_a_job_ran() {
    let (router, engine) = emulator();
    let collaboration = uuid(70);
    let membership_a = uuid(71);
    let membership_b = uuid(72);
    let model_a = trained_model_arn(&membership_a, "model-a", REGION);
    let model_b = trained_model_arn(&membership_b, "model-b", REGION);
    let version_one = uuid(73);
    let version_two = uuid(74);

    // (id, the membership, the model the job ran, the version it ran)
    let stored: &[(&str, &str, &str, Option<&str>)] = &[
        ("job-a1", &membership_a, &model_a, Some(&version_one)),
        ("job-a2", &membership_a, &model_a, Some(&version_two)),
        ("job-a3", &membership_a, &model_a, None),
        ("job-b1", &membership_b, &model_b, Some(&version_one)),
        ("job-b2", &membership_b, &model_b, None),
    ];
    let mut arns = Vec::new();
    for (id, membership, model, version) in stored.iter().copied() {
        let mut record = inference_job(&collaboration, membership, REGION, id);
        record.trained_model_arn = model.to_string();
        record.trained_model_version_identifier = version.map(str::to_string);
        arns.push((id, seed(&engine, record)));
    }
    let arn_of = |id: &str| -> String {
        arns.iter()
            .find(|(stored_id, _)| *stored_id == id)
            .map(|(_, arn)| arn.clone())
            .expect("every seeded job is in the table")
    };
    let sorted = |ids: &[&str]| -> Vec<String> {
        let mut expected: Vec<String> = ids.iter().copied().map(arn_of).collect();
        expected.sort();
        expected
    };

    // (case, the query the request carries, the jobs it must report)
    let cases: Vec<(&str, String, Vec<String>)> = vec![
        (
            "no filter at all",
            String::new(),
            sorted(&["job-a1", "job-a2", "job-a3", "job-b1", "job-b2"]),
        ),
        (
            "one model",
            format!("?trainedModelArn={model_a}"),
            sorted(&["job-a1", "job-a2", "job-a3"]),
        ),
        (
            "the other model",
            format!("?trainedModelArn={model_b}"),
            sorted(&["job-b1", "job-b2"]),
        ),
        (
            "one model and one of its versions",
            format!("?trainedModelArn={model_a}&trainedModelVersionIdentifier={version_two}"),
            sorted(&["job-a2"]),
        ),
        (
            "a version alone, across both models",
            format!("?trainedModelVersionIdentifier={version_one}"),
            sorted(&["job-a1", "job-b1"]),
        ),
        (
            "a model and a version no job of it ran",
            format!("?trainedModelArn={model_b}&trainedModelVersionIdentifier={version_two}"),
            Vec::new(),
        ),
        (
            "a model no job ran",
            format!(
                "?trainedModelArn={}",
                trained_model_arn(&membership_a, "model-never-run", REGION)
            ),
            Vec::new(),
        ),
        (
            "a version no job ran",
            format!("?trainedModelVersionIdentifier={}", uuid(75)),
            Vec::new(),
        ),
    ];

    for (case, query, want) in &cases {
        let answer = list(&router, REGION, &collaboration, query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            &listed_arns(&answer),
            want,
            "case {case:?}: expected exactly the jobs the filter admits, in ARN order"
        );

        // The same filter, served one job per page, enumerates the same set.
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..=want.len() + 1 {
            let mut paged = format!("{query}{}maxResults=1", if query.is_empty() { '?' } else { '&' });
            if let Some(token) = token.as_deref() {
                paged.push_str(&format!("&nextToken={token}"));
            }
            let answer = list(&router, REGION, &collaboration, &paged).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: page {page} expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            walked.extend(listed_arns(&answer));
            token = answer
                .at("nextToken")
                .as_str()
                .map(std::string::ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            &walked, want,
            "case {case:?}: paging a filtered list must enumerate the same jobs"
        );
    }
}

/// `ListCollaborationTrainedModelInferenceJobs` is
/// `@paginated(items: collaborationTrainedModelInferenceJobs)`: whatever `maxResults` it
/// is given, following `nextToken` to the end enumerates every inference job of the
/// collaboration exactly once, in one stable order, and no page is longer than was asked
/// for.
#[tokio::test]
async fn paging_enumerates_every_inference_job_exactly_once() {
    let (router, engine) = emulator();
    let collaboration = uuid(30);
    let mut expected = Vec::new();
    for index in 0..7 {
        expected.push(seed(
            &engine,
            inference_job(
                &collaboration,
                &uuid(31 + index % 2),
                REGION,
                &format!("job-{index}"),
            ),
        ));
    }
    expected.sort();

    // Rows differ in the page size: none at all, one, a size that does not divide the
    // total, the exact total, and the ceiling the model admits.
    let cases: &[(&str, Option<i64>)] = &[
        ("no maxResults at all", None),
        ("one at a time", Some(1)),
        ("two at a time", Some(2)),
        ("three at a time, which does not divide seven", Some(3)),
        ("exactly the number persisted", Some(7)),
        ("the ceiling the model admits", Some(MAX_RESULTS_CEILING)),
    ];

    for (case, max_results) in cases.iter().copied() {
        let page_limit = max_results.unwrap_or(MAX_RESULTS_CEILING);
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One more page than the smallest size could need, so a token that never
        // terminates fails here instead of hanging.
        for page in 0..=expected.len() + 1 {
            let mut query = String::new();
            if let Some(max) = max_results {
                query.push_str(&format!("?maxResults={max}"));
            }
            if let Some(token) = token.as_deref() {
                query.push(if query.is_empty() { '?' } else { '&' });
                query.push_str(&format!("nextToken={token}"));
            }
            let answer = list(&router, REGION, &collaboration, &query).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: page {page} expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            let page_arns = listed_arns(&answer);
            assert!(
                i64::try_from(page_arns.len()).expect("a page fits in i64") <= page_limit,
                "case {case:?}: page {page} is longer than {page_limit}, got {page_arns:?}"
            );
            walked.extend(page_arns);
            token = answer
                .at("nextToken")
                .as_str()
                .map(std::string::ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: paging must terminate, still holding {token:?} after {} pages",
            expected.len() + 2
        );
        assert_eq!(
            walked, expected,
            "case {case:?}: following nextToken must enumerate every inference job exactly \
             once, in the unpaged order"
        );
    }
}

/// `maxResults` is modelled `@range(min: 1, max: 100)`: each published bound is served
/// and a value past either one is refused.
#[tokio::test]
async fn max_results_outside_the_modelled_range_is_refused() {
    let (router, engine) = emulator();
    let collaboration = uuid(40);
    seed(
        &engine,
        inference_job(&collaboration, &uuid(41), REGION, "job-0"),
    );

    for accepted in [1, MAX_RESULTS_CEILING] {
        let answer = list(
            &router,
            REGION,
            &collaboration,
            &format!("?maxResults={accepted}"),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {accepted:?}: a published bound must be served, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            listed_arns(&answer).len(),
            1,
            "case {accepted:?}: expected the one persisted inference job, got {:?}",
            answer.body
        );
    }

    for refused in [0, MAX_RESULTS_CEILING + 1] {
        let answer = list(
            &router,
            REGION,
            &collaboration,
            &format!("?maxResults={refused}"),
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {refused:?}: a value past the modelled range must be refused with HTTP 400, \
             got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {refused:?}: expected ValidationException, got {:?}",
            answer.body
        );
    }
}

/// A `nextToken` this operation never issued is refused rather than silently serving the
/// first page, and a token of the right shape past the last inference job reports the
/// empty tail.
#[tokio::test]
async fn an_unissued_next_token_is_refused() {
    let (router, engine) = emulator();
    let collaboration = uuid(50);
    let membership = uuid(51);
    seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "job-0"),
    );

    // Rows differ along how the token is wrong: not an ARN at all, an ARN of another
    // resource type in this service, a membership identifier that is not a UUID, a
    // missing trained-model-inference-job segment, an empty resource id and a short
    // account id.
    let cases: &[(&str, String)] = &[
        ("not an ARN at all", "page-2".to_string()),
        (
            "a training-dataset ARN",
            format!("arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:training-dataset/abc"),
        ),
        (
            "a trained model ARN",
            trained_model_arn(&membership, "model-0", REGION),
        ),
        (
            "an ML input channel ARN",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}\
                 /ml-input-channel/channel-0"
            ),
        ),
        (
            "a membership that is not a UUID",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/not-a-uuid\
                 /trained-model-inference-job/job-0"
            ),
        ),
        (
            "no trained-model-inference-job segment",
            format!("arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}"),
        ),
        (
            "an empty trained-model-inference-job id",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}\
                 /trained-model-inference-job/"
            ),
        ),
        (
            "a short account id",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:00000:membership/{membership}\
                 /trained-model-inference-job/j"
            ),
        ),
    ];

    for (case, token) in cases {
        let answer = list(
            &router,
            REGION,
            &collaboration,
            &format!("?nextToken={token}"),
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: an unissued nextToken must be refused with HTTP 400, got {} with \
             {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            answer.body
        );
    }

    // A token this operation DID issue the shape of — an inference job ARN past every
    // persisted one — is honoured, and reports the empty tail.
    let tail = trained_model_inference_job_arn(&uuid(52), "zzzz", REGION);
    let answer = list(&router, REGION, &collaboration, &format!("?nextToken={tail}")).await;
    assert_eq!(
        answer.status, 200,
        "a well-formed token past the last inference job must be honoured, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        listed_arns(&answer).is_empty(),
        "a token past the last inference job reports no jobs, got {:?}",
        answer.body
    );
}

/// An inference job runs asynchronously, so the status a reader reports is the one the
/// clock owes it now: a transition already due is materialised, one not yet due is not,
/// and reading changes nothing a later caller sees.
///
/// Each attempt reads the collaboration twice over: unfiltered, and narrowed to the model
/// those jobs ran — a job the filter admits carries the same clock-owed status as the same
/// job in the unfiltered page, because the transition was owed whichever call arrived.
#[tokio::test]
async fn the_reported_status_is_the_one_the_clock_owes() {
    let (router, engine) = emulator();
    let collaboration = uuid(60);
    let membership = uuid(61);
    let now = SystemTime::now();

    // (case, the stored status, when the transition falls due, the status it moves to,
    //  the status the call must report)
    let cases: &[(&str, &str, Option<Duration>, &str, &str)] = &[
        ("no transition owed", "ACTIVE", None, "ACTIVE", "ACTIVE"),
        (
            "a transition already due",
            "CREATE_PENDING",
            Some(Duration::from_secs(0)),
            "ACTIVE",
            "ACTIVE",
        ),
        (
            "a transition not yet due",
            "CREATE_PENDING",
            Some(Duration::from_secs(3_600)),
            "ACTIVE",
            "CREATE_PENDING",
        ),
        (
            "a cancel not yet due",
            "CANCEL_PENDING",
            Some(Duration::from_secs(3_600)),
            "INACTIVE",
            "CANCEL_PENDING",
        ),
    ];

    let mut expected = Vec::new();
    let mut ran_model = String::new();
    for (index, (case, stored, due_in, moves_to, reported)) in cases.iter().copied().enumerate() {
        let mut record = inference_job(&collaboration, &membership, REGION, &format!("job-{index}"));
        record.status = stored.to_string();
        record.pending = due_in.map(|due_in| PendingTransition {
            // A transition "already due" is one whose instant has passed, so it is owed
            // whether or not anybody called.
            due: if due_in.is_zero() {
                now - Duration::from_secs(1)
            } else {
                now + due_in
            },
            status: moves_to.to_string(),
        });
        ran_model = record.trained_model_arn.clone();
        expected.push((case, seed(&engine, record), reported));
    }

    let queries = [
        ("unfiltered", String::new()),
        (
            "filtered to the model these jobs ran",
            format!("?trainedModelArn={ran_model}"),
        ),
    ];
    for attempt in 0..2 {
        for (view, query) in &queries {
            let answer = list(&router, REGION, &collaboration, query).await;
            assert_eq!(
                answer.status, 200,
                "view {view:?}: attempt {attempt} expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            let reported = summaries(&answer);
            for (case, arn, want) in &expected {
                let summary = reported
                    .iter()
                    .find(|summary| {
                        summary["trainedModelInferenceJobArn"].as_str() == Some(arn.as_str())
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: {arn} is missing from the {view} page {:?}",
                            answer.body
                        )
                    });
                assert_eq!(
                    summary["status"].as_str(),
                    Some(*want),
                    "case {case:?}: attempt {attempt} of the {view} page expected status \
                     {want:?}, got {summary:?}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// `CancelTrainedModelInferenceJob`
// ---------------------------------------------------------------------------

/// Every status of `TrainedModelInferenceJobStatus` a job's RUN is still going in, from
/// `smithy_query(query="shape", shape="TrainedModelInferenceJobStatus")`. A cancel that
/// arrives while a job carries one of these stops the run; the rows of the cancel cases
/// below differ along which of them the job was in.
const RUNNING_STATUSES: &[&str] = &["CREATE_PENDING", "CREATE_IN_PROGRESS", "ACTIVE"];

/// Every status of the same enum in which there is nothing left for a cancel to stop:
/// the one a cancellation reaches, the two a job ends a failure in, and the two a
/// cancellation is already under way in.
const NOT_RUNNING_STATUSES: &[&str] = &[
    "INACTIVE",
    "CREATE_FAILED",
    "CANCEL_FAILED",
    "CANCEL_PENDING",
    "CANCEL_IN_PROGRESS",
];

/// The status a cancelled job carries until the cancellation has run its course, and the
/// one it carries from then on. Spelled out rather than imported from the crate, so a
/// wrong status in the handler fails here.
const CANCELLING: &str = "CANCEL_PENDING";
const CANCELLED: &str = "INACTIVE";

/// How long a cancelled job may take to reach [`CANCELLED`] before this suite calls it
/// stuck. It is NOT the span the emulator chose — the cases poll for the condition and
/// this is only the generous ceiling that keeps a broken handler from hanging the suite.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before reading the job again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One emulator carrying Clean Rooms ML AND Clean Rooms over one shared engine, with the
/// handle to that engine.
///
/// Both services are registered because a job is addressed under a Clean Rooms membership:
/// the memberships the cancel cases address under are the ones Clean Rooms' own create
/// persisted, not records written behind the handler's back. The fixture is the sibling
/// suite's [`two_service_emulator`], so this crate's tests build that router once.
fn emulator_with_memberships() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    two_service_emulator()
}

/// `CancelTrainedModelInferenceJob` on `arn`, under `membership`, through `region`'s
/// endpoint.
async fn cancel(router: &MultiServiceRouter, region: &str, membership: &str, arn: &str) -> Answer {
    signed_call(
        router,
        region,
        "PATCH",
        &format!(
            "/memberships/{membership}/trained-model-inference-jobs/{}",
            label(arn)
        ),
        None,
    )
    .await
}

/// The summary the collaboration-scoped read reports for `arn`, through `region`'s
/// endpoint — the implemented read a cancelled job is read back through.
async fn reported_job(
    router: &MultiServiceRouter,
    region: &str,
    collaboration: &str,
    arn: &str,
) -> Value {
    let answer = list(router, region, collaboration, "").await;
    assert_eq!(
        answer.status, 200,
        "reading {arn} back must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    summaries(&answer)
        .into_iter()
        .find(|summary| summary["trainedModelInferenceJobArn"].as_str() == Some(arn))
        .unwrap_or_else(|| panic!("{arn} is missing from {collaboration}'s jobs: {:?}", answer.body))
}

/// The status `arn` reports, read through the same collaboration-scoped read.
async fn reported_status(
    router: &MultiServiceRouter,
    region: &str,
    collaboration: &str,
    arn: &str,
) -> String {
    reported_job(router, region, collaboration, arn)
        .await
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Read `arn` back until it reports `want`, or [`SETTLE_DEADLINE`] passes.
///
/// The cancellation's terminal status is owed by the CLOCK, so the case waits for that
/// CONDITION rather than for a span: nothing here depends on how fast the host runs.
async fn poll_until_status(
    router: &MultiServiceRouter,
    region: &str,
    collaboration: &str,
    arn: &str,
    want: &str,
    case: &str,
) {
    let deadline = SystemTime::now() + SETTLE_DEADLINE;
    loop {
        let status = reported_status(router, region, collaboration, arn).await;
        if status == want {
            return;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case:?}: {arn} never reached {want:?}, it still reports {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Cancelling a job whose run is still going stops that run: the call is accepted, the job
/// reports `CANCEL_PENDING` straight after it, its `updateTime` is the cancel's rather than
/// the one the record carried, and the clock owes it `INACTIVE`.
///
/// The rows differ along the status the run was in when the cancel arrived — every status
/// of [`RUNNING_STATUSES`], including the two the issue never cited.
#[tokio::test]
async fn cancelling_a_running_job_stops_it_and_the_clock_owes_it_inactive() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "cancel-running").await;

    for (index, status) in RUNNING_STATUSES.iter().copied().enumerate() {
        let mut record = inference_job(
            &collaboration,
            &membership,
            REGION,
            &format!("running-{index}"),
        );
        record.status = status.to_string();
        let stored_update = epoch_seconds(record.update_time) as f64;
        let arn = seed(&engine, record);

        let answer = cancel(&router, REGION, &membership, &arn).await;
        assert_eq!(
            answer.status, 200,
            "case {status:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );

        let summary = reported_job(&router, REGION, &collaboration, &arn).await;
        let reported_status = summary["status"].as_str().unwrap_or_default();
        // The cancel put the job on its way to stopping: it reports the transient status,
        // or — on a host slow enough for the clock-owed transition to have fallen due
        // between the cancel and this read — the one that transition materialises. What it
        // may never report is the status its run was going in.
        assert!(
            reported_status == CANCELLING || reported_status == CANCELLED,
            "case {status:?}: expected the cancelled job to report {CANCELLING:?} or \
             {CANCELLED:?}, got {summary:?}"
        );
        let reported_update = timestamp_seconds(&summary["updateTime"]);
        assert!(
            (reported_update - stored_update).abs() >= 0.001,
            "case {status:?}: the cancel is a write, so the job's updateTime must move off \
             the stored {stored_update:?}, got {reported_update:?}"
        );

        poll_until_status(&router, REGION, &collaboration, &arn, CANCELLED, status).await;
    }
}

/// A second cancel of a job already being cancelled changes nothing a later caller sees:
/// the operation is modelled `@idempotent`, so the repeat is accepted and the instant of
/// the first cancel does not move — the stop the first one started is neither re-armed nor
/// postponed.
#[tokio::test]
async fn a_repeated_cancel_changes_nothing() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "cancel-repeat").await;
    let arn = seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "repeat-0"),
    );

    let first = cancel(&router, REGION, &membership, &arn).await;
    assert_eq!(
        first.status, 200,
        "the first cancel must answer HTTP 200, got {} with {:?}",
        first.status, first.body
    );
    let after_first = reported_job(&router, REGION, &collaboration, &arn).await;

    for repeat in 1..=2 {
        let again = cancel(&router, REGION, &membership, &arn).await;
        assert_eq!(
            again.status, 200,
            "case {repeat:?}: a repeated cancel must answer HTTP 200, got {} with {:?}",
            again.status, again.body
        );
        let after_repeat = reported_job(&router, REGION, &collaboration, &arn).await;
        let reported_status = after_repeat["status"].as_str().unwrap_or_default();
        // The job is on its way to stopping, or has stopped because the clock-owed
        // transition fell due between the reads; what a repeat may never do is put it back
        // on a status its run is going in.
        assert!(
            reported_status == CANCELLING || reported_status == CANCELLED,
            "case {repeat:?}: a repeated cancel must leave the job stopping or stopped, got \
             {after_repeat:?}"
        );
        assert!(
            (timestamp_seconds(&after_repeat["updateTime"])
                - timestamp_seconds(&after_first["updateTime"]))
            .abs()
                < 0.001,
            "case {repeat:?}: a repeated cancel must leave the first cancel's updateTime \
             {:?}, got {:?}",
            after_first["updateTime"],
            after_repeat["updateTime"]
        );
    }
}

/// Cancelling a job whose run has already stopped, or whose cancellation is already under
/// way, is accepted and leaves the record exactly as it was: there is nothing left to
/// stop, and the stop the first cancel started is not postponed.
///
/// The rows differ along the status the job carried — every status of
/// [`NOT_RUNNING_STATUSES`].
#[tokio::test]
async fn cancelling_a_job_that_is_not_running_leaves_it_as_it_was() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "cancel-stopped").await;

    for (index, status) in NOT_RUNNING_STATUSES.iter().copied().enumerate() {
        let mut record = inference_job(
            &collaboration,
            &membership,
            REGION,
            &format!("stopped-{index}"),
        );
        record.status = status.to_string();
        let stored_update = epoch_seconds(record.update_time) as f64;
        let arn = seed(&engine, record);

        let answer = cancel(&router, REGION, &membership, &arn).await;
        assert_eq!(
            answer.status, 200,
            "case {status:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );

        let summary = reported_job(&router, REGION, &collaboration, &arn).await;
        assert_eq!(
            summary["status"].as_str(),
            Some(status),
            "case {status:?}: expected the job to keep its status, got {summary:?}"
        );
        let reported_update = timestamp_seconds(&summary["updateTime"]);
        assert!(
            (reported_update - stored_update).abs() < 0.001,
            "case {status:?}: nothing was cancelled, so the job's updateTime must stay \
             {stored_update:?}, got {reported_update:?}"
        );
    }
}

/// A job is cancellable only where it is ADDRESSED: through the region it was started in,
/// under the membership it was started under, by the ARN that names it. Every other
/// address is refused, and the job the refused call named is left running — with
/// `ResourceNotFoundException` (404) naming what could not be resolved (the membership,
/// when this endpoint holds none, else the job), or, when the ARN names a membership other
/// than the one in the path, with `ValidationException` (400): the two labels of the route
/// disagree, so the request addresses no resource at all.
///
/// The rows differ along which part of the address is wrong: the membership in the path,
/// the ARN in the path, and the endpoint's region.
#[tokio::test]
async fn a_job_is_cancellable_only_under_its_own_address() {
    /// What one wrong address is refused with.
    struct Refusal {
        case: &'static str,
        region: &'static str,
        path_membership: String,
        path_arn: String,
        status: u16,
        code: &'static str,
        sentence: String,
    }

    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "cancel-address").await;
    let (_, sibling_membership) =
        collaboration_with_membership(&router, REGION, "cancel-address-sibling").await;
    let (_, membership_elsewhere) =
        collaboration_with_membership(&router, OTHER_REGION, "cancel-address-elsewhere").await;

    let arn = seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "addressed-0"),
    );
    // A `TrainedModelInferenceJobArn` under this suite's membership that no job was ever
    // started for, one under the membership another region holds, and a membership
    // identifier (a modelled `UUID`) no create ever minted.
    let never_started = trained_model_inference_job_arn(&membership, "never-started", REGION);
    let never_started_elsewhere =
        trained_model_inference_job_arn(&membership_elsewhere, "never-started", OTHER_REGION);
    let absent_membership = uuid(900);

    let cases = vec![
        Refusal {
            case: "another membership of this endpoint, which the ARN does not name",
            region: REGION,
            path_membership: sibling_membership.clone(),
            path_arn: arn.clone(),
            status: 400,
            code: "ValidationException",
            sentence: format!("Resource {arn} must belong to membership Id {sibling_membership}."),
        },
        Refusal {
            case: "an ARN this endpoint holds no job for",
            region: REGION,
            path_membership: membership.clone(),
            path_arn: never_started.clone(),
            status: 404,
            code: "ResourceNotFoundException",
            sentence: format!("Trained Model Inference Job: {never_started} does not exist."),
        },
        Refusal {
            case: "a membership this endpoint holds none of",
            region: REGION,
            path_membership: absent_membership.clone(),
            path_arn: arn.clone(),
            status: 404,
            code: "ResourceNotFoundException",
            sentence: format!("Membership {absent_membership} does not exist."),
        },
        Refusal {
            case: "another region's endpoint, where the membership is not held",
            region: OTHER_REGION,
            path_membership: membership.clone(),
            path_arn: arn.clone(),
            status: 404,
            code: "ResourceNotFoundException",
            sentence: format!("Membership {membership} does not exist."),
        },
        Refusal {
            case: "another region's endpoint, under a membership that region does hold",
            region: OTHER_REGION,
            path_membership: membership_elsewhere.clone(),
            path_arn: never_started_elsewhere.clone(),
            status: 404,
            code: "ResourceNotFoundException",
            sentence: format!(
                "Trained Model Inference Job: {never_started_elsewhere} does not exist."
            ),
        },
    ];

    for Refusal {
        case,
        region,
        path_membership,
        path_arn,
        status: expected_status,
        code,
        sentence,
    } in &cases
    {
        let answer = cancel(&router, region, path_membership, path_arn).await;
        assert_eq!(
            answer.status, *expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            *code,
            "case {case:?}: expected {code}, got {:?}",
            answer.body
        );
        let message = answer.at("message").as_str().unwrap_or_default().to_string();
        assert_eq!(
            &message, sentence,
            "case {case:?}: expected the refusal to say {sentence:?}, got {message:?}"
        );
        let status = reported_status(&router, REGION, &collaboration, &arn).await;
        assert_eq!(
            status, "ACTIVE",
            "case {case:?}: a refused cancel must leave the job running, it reports \
             {status:?}"
        );
    }
}

/// A `TrainedModelInferenceJobArn` in any partition, region and account: the resource path
/// its own shape spells out (`membership/<uuid>/trained-model-inference-job/<id>`), from
/// `smithy_query(query="shape", shape="TrainedModelInferenceJobArn")`'s pattern
/// `^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:membership/<uuid>/trained-model-inference-job/[-a-zA-Z0-9_/.]+$`.
/// Spelled out here rather than taken from the crate, so a wrong ARN in a handler fails.
fn job_arn_in(partition: &str, region: &str, account: &str, membership: &str, id: &str) -> String {
    format!(
        "arn:{partition}:cleanrooms-ml:{region}:{account}:membership/{membership}/\
         trained-model-inference-job/{id}"
    )
}

/// The not-found refusal is worded for the KIND of resource that could not be resolved,
/// and the trained-model-inference-job kind's recorded sentence puts a COLON after the
/// kind: `Trained Model Inference Job: <identifier> does not exist.`
///
/// The sentence follows the kind rather than the operation, so the same cancel that words
/// an unresolvable job this way words an unresolvable MEMBERSHIP in the membership kind's
/// own sentence — no colon — and the identifier in each is the one the request carried for
/// the kind that was looked for.
///
/// The rows differ along what the rule generalises over: the shape of the job id the ARN
/// carries (a UUID, the dots and slashes and underscores its pattern admits, a single
/// character, the shortest and a long id), the ARN's partition, region and account, and
/// which kind the call cannot resolve.
#[tokio::test]
async fn an_unresolvable_inference_job_is_refused_with_a_colon_after_the_kind() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "cancel-wording").await;
    // One real job exists under the membership, so every miss below is a miss on a store
    // that holds records rather than on an empty one.
    let seeded = seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "wording-0"),
    );

    // (case, the ARN the request carries for a job this endpoint holds none for)
    let unresolvable_jobs: Vec<(&str, String)> = vec![
        (
            "a job id that is a UUID",
            trained_model_inference_job_arn(
                &membership,
                "3f0a1c25-7b64-4d08-9a51-2c6e8f40b7d9",
                REGION,
            ),
        ),
        (
            "a job id carrying the dots, slashes and underscores its pattern admits",
            trained_model_inference_job_arn(&membership, "team.ml/jobs/nightly_run.v2", REGION),
        ),
        (
            "a one-character job id",
            trained_model_inference_job_arn(&membership, "j", REGION),
        ),
        (
            "a long job id",
            trained_model_inference_job_arn(&membership, &"z".repeat(200), REGION),
        ),
        (
            "an ARN of another partition",
            job_arn_in(
                "aws-us-gov",
                REGION,
                ACCOUNT,
                &membership,
                "d41c9b7e-5a28-4f31-8b60-71de3a9c0f45",
            ),
        ),
        (
            "an ARN naming another region and another account",
            job_arn_in(
                "aws",
                OTHER_REGION,
                RECEIVER_ACCOUNT,
                &membership,
                "elsewhere/job-9",
            ),
        ),
    ];

    for (case, arn) in &unresolvable_jobs {
        let answer = cancel(&router, REGION, &membership, arn).await;
        let expected = format!("Trained Model Inference Job: {arn} does not exist.");
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            answer.body
        );
        let message = answer.at("message").as_str().unwrap_or_default().to_string();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal to say {expected:?}, got {message:?}"
        );
    }

    // The same operation, a different KIND: a membership this endpoint holds none of is
    // reported in the membership kind's own sentence, which carries no colon. So the colon
    // above belongs to the job kind and not to this call.
    let absent_membership = uuid(911);
    let answer = cancel(&router, REGION, &absent_membership, &seeded).await;
    let expected = format!("Membership {absent_membership} does not exist.");
    assert_eq!(
        answer.status, 404,
        "case \"an absent membership\": expected HTTP 404, got {} with {:?}",
        answer.status, answer.body
    );
    let message = answer.at("message").as_str().unwrap_or_default().to_string();
    assert_eq!(
        message, expected,
        "case \"an absent membership\": expected the refusal to say {expected:?}, got \
         {message:?}"
    );

    // None of the refusals touched the job that does exist.
    let status = reported_status(&router, REGION, &collaboration, &seeded).await;
    assert_eq!(
        status, "ACTIVE",
        "a refused cancel must leave the seeded job running, it reports {status:?}"
    );
}

/// A job's ARN names the membership it belongs to, and the route names one too: when the
/// two disagree the request addresses no resource at all, so it is refused as an invalid
/// REQUEST — `ValidationException` (400), stating the ARN the request carried and the
/// membership its path named — rather than as a resource that was looked for and not found.
///
/// The rows differ along what the rule generalises over: whose membership the ARN names (a
/// sibling membership of the same collaboration, one of another collaboration, one no
/// create ever minted), the ARN's partition, and whether a job exists for the ARN at all.
#[tokio::test]
async fn a_cancel_whose_arn_names_another_membership_is_refused_as_invalid() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "cancel-foreign").await;
    let (_, sibling_membership) =
        collaboration_with_membership(&router, REGION, "cancel-foreign-sibling").await;
    // A job that really exists, under `membership`: the refusals below name its ARN under
    // another membership, so each one is refused for the disagreement and not for a miss.
    let seeded = seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "foreign-0"),
    );
    let unminted_membership = uuid(920);

    // (case, the membership the path names, the ARN the request carries)
    let cases: Vec<(&str, String, String)> = vec![
        (
            "a job of another membership of this endpoint",
            sibling_membership.clone(),
            seeded.clone(),
        ),
        (
            "an ARN naming a membership no create ever minted",
            membership.clone(),
            trained_model_inference_job_arn(&unminted_membership, "unminted-0", REGION),
        ),
        (
            "an ARN of another partition naming another membership",
            membership.clone(),
            job_arn_in(
                "aws-cn",
                REGION,
                ACCOUNT,
                &sibling_membership,
                "f0e1d2c3-b4a5-4968-8776-5a4b3c2d1e0f",
            ),
        ),
    ];

    for (case, path_membership, arn) in &cases {
        let answer = cancel(&router, REGION, path_membership, arn).await;
        let expected = format!("Resource {arn} must belong to membership Id {path_membership}.");
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            answer.body
        );
        let message = answer.at("message").as_str().unwrap_or_default().to_string();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal to say {expected:?}, got {message:?}"
        );
    }

    // The job the refused calls named is still running, and still cancellable under its
    // own membership.
    let status = reported_status(&router, REGION, &collaboration, &seeded).await;
    assert_eq!(
        status, "ACTIVE",
        "a refused cancel must leave the job running, it reports {status:?}"
    );
    let accepted = cancel(&router, REGION, &membership, &seeded).await;
    assert_eq!(
        accepted.status, 200,
        "the cancel under the ARN's own membership must answer HTTP 200, got {} with {:?}",
        accepted.status, accepted.body
    );
}

// ---------------------------------------------------------------------------
// `StartTrainedModelInferenceJob` — the reference the start names
// ---------------------------------------------------------------------------

/// One value of `InferenceInstanceType`, from
/// `smithy_query(query="shape", shape="InferenceInstanceType")`: the start's
/// `resourceConfig.instanceType` is `@required`, so the requests below carry one.
const INFERENCE_INSTANCE_TYPE: &str = "ml.m5.large";

/// `StartTrainedModelInferenceJob` under `membership`, through `region`'s endpoint.
async fn start(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    request: Value,
) -> Answer {
    signed_call(
        router,
        region,
        "POST",
        &format!("/memberships/{membership}/trained-model-inference-jobs"),
        Some(request),
    )
    .await
}

/// The body a start carries: every member `StartTrainedModelInferenceJob` declares
/// `@required` (`smithy_query(query="operation",
/// operation="StartTrainedModelInferenceJob")`), naming `model` as the trained model to run
/// and, when `association` is given, the configured model algorithm association to run it
/// through. Nothing here is outside its modelled constraints, so an answer below is about
/// the resource the start referenced and not about the shape of the request.
fn start_request(
    membership: &str,
    region: &str,
    model: &str,
    association: Option<&str>,
) -> Value {
    let mut request = json!({
        "name": "inference-reference",
        "trainedModelArn": model,
        "resourceConfig": { "instanceType": INFERENCE_INSTANCE_TYPE, "instanceCount": 1 },
        "outputConfiguration": {
            "accept": "application/json",
            "members": [{ "accountId": RECEIVER_ACCOUNT }],
        },
        "dataSource": { "mlInputChannelArn": ml_input_channel_arn(membership, "channel-0", region) },
    });
    if let Some(association) = association {
        request["configuredModelAlgorithmAssociationArn"] = json!(association);
    }
    request
}

/// An association this collaboration really holds: `CreateConfiguredModelAlgorithm` then
/// `CreateConfiguredModelAlgorithmAssociation`, both under `membership` through `region`'s
/// endpoint, so the association a case names is one the owning operation minted.
async fn held_association(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    name: &str,
) -> String {
    let algorithm = create_algorithm(router, region, &format!("cma-for-{name}")).await;
    let created = create_association(
        router,
        region,
        membership,
        json!({ "name": name, "configuredModelAlgorithmArn": algorithm }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateConfiguredModelAlgorithmAssociation {name:?} failed: {:?}",
        created.body
    );
    created
        .at("configuredModelAlgorithmAssociationArn")
        .as_str()
        .expect("the create answers the ARN it minted")
        .to_string()
}

/// A start resolves the configured model algorithm association the REQUEST names inside the
/// collaboration the membership in its path belongs to — the collaboration read from the
/// membership Clean Rooms persisted — and an association that is not in that collaboration
/// is refused the modelled `AccessDeniedException` (403) stating the resource TYPE that was
/// looked for, the ARN the request carried for it, the collaboration it was looked for in,
/// the remediation, and the one clause every authorization refusal of this service ends in.
/// Nothing is started by such a call.
///
/// The rows differ along what the rule generalises over: the form of the ARN the request
/// carried (an id nothing minted, one carrying the punctuation the shape admits, one another
/// collaboration holds, one another region's endpoint holds), which membership — hence which
/// collaboration — the call was made under, and whether the trained model the start would run
/// is held at all, which the association's own resolution does not depend on.
#[tokio::test]
async fn a_start_refuses_an_association_outside_the_memberships_collaboration() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration_a, membership_a) =
        collaboration_with_membership(&router, REGION, "start-reference-a").await;
    let (collaboration_b, membership_b) =
        collaboration_with_membership(&router, REGION, "start-reference-b").await;
    let (_, membership_elsewhere) =
        collaboration_with_membership(&router, OTHER_REGION, "start-reference-elsewhere").await;

    // One association really held in each of the three scopes.
    let held_in_a = held_association(&router, REGION, &membership_a, "assoc-in-a").await;
    let held_in_b = held_association(&router, REGION, &membership_b, "assoc-in-b").await;
    let held_elsewhere =
        held_association(&router, OTHER_REGION, &membership_elsewhere, "assoc-elsewhere").await;

    // A trained model in each collaboration, each trained through its own collaboration's
    // association, so the only reference a case leaves unresolved is the one it names.
    let mut model = trained_model(&collaboration_a, &membership_a, REGION, "ref-model-a");
    model.configured_model_algorithm_association_arn = held_in_a.clone();
    let model_a = seed_trained_model(&engine, model);
    let mut model = trained_model(&collaboration_b, &membership_b, REGION, "ref-model-b");
    model.configured_model_algorithm_association_arn = held_in_b.clone();
    let model_b = seed_trained_model(&engine, model);

    // Two well-formed `ConfiguredModelAlgorithmAssociationArn` values no create ever minted.
    let never_minted = association_arn(
        &membership_a,
        "00000000000000000000000000000000",
        REGION,
    );
    let punctuated = association_arn(&membership_a, "team_a/assoc.v2-final", REGION);
    // A `TrainedModelArn` under this collaboration's membership that no create ever minted:
    // the association the request names is resolved on its own terms, so a start naming it is
    // refused about the ASSOCIATION even when nothing is known about the model.
    let model_never_trained = trained_model_arn(&membership_a, "ref-never-trained", REGION);

    // (case, the membership in the path, the collaboration it belongs to, the trained model
    //  the start names, the association the start names)
    let cases: &[(&str, &String, &String, &String, &String)] = &[
        (
            "an association id nothing minted",
            &membership_a,
            &collaboration_a,
            &model_a,
            &never_minted,
        ),
        (
            "an id carrying the punctuation the shape admits",
            &membership_a,
            &collaboration_a,
            &model_a,
            &punctuated,
        ),
        (
            "an association another collaboration of this endpoint holds",
            &membership_a,
            &collaboration_a,
            &model_a,
            &held_in_b,
        ),
        (
            "an association another region's endpoint holds",
            &membership_a,
            &collaboration_a,
            &model_a,
            &held_elsewhere,
        ),
        (
            "the first collaboration's association, under the second's membership",
            &membership_b,
            &collaboration_b,
            &model_b,
            &held_in_a,
        ),
        (
            "an absent association, with a trained model this endpoint holds none of",
            &membership_a,
            &collaboration_a,
            &model_never_trained,
            &never_minted,
        ),
    ];

    for (case, membership, collaboration, model, association) in cases {
        let answer = start(
            &router,
            REGION,
            membership,
            start_request(membership, REGION, model, Some(association)),
        )
        .await;
        assert_eq!(
            answer.status, 403,
            "case {case:?}: expected HTTP 403, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "AccessDeniedException",
            "case {case:?}: expected AccessDeniedException, got {:?}",
            answer.body
        );
        // The sentence is spelled out here rather than built from the crate's formatter, so
        // a changed template fails this case.
        let expected = format!(
            "CONFIGURED_MODEL_ALGORITHM_ASSOCIATION: {association} not found in the \
             collaboration: {collaboration}. Please ensure the arn is correct and that it \
             exists in the collaboration. because no resource-based policy allows the \
             cleanrooms-ml:StartTrainedModelInferenceJob action"
        );
        let message = answer.at("message").as_str().unwrap_or_default().to_string();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal to say {expected:?}, got {message:?}"
        );
    }

    // Nothing was started: the collaboration-scoped read reports no job for either
    // collaboration the refused calls were made under.
    for collaboration in [&collaboration_a, &collaboration_b] {
        let listed = list(&router, REGION, collaboration, "").await;
        assert_eq!(
            listed_arns(&listed),
            Vec::<String>::new(),
            "a refused start persisted a job in {collaboration}: {:?}",
            listed.body
        );
    }
}

/// The other half of the same rule. The gate refuses only a reference it resolved to
/// nothing: an association the request names that IS in the membership's collaboration
/// leaves the call to the operation. And a refusal about an association the request named
/// NONE of — the one the model was trained through, which only the model's own record names
/// — is stated through the trained model the request did name, the only ARN such a call
/// carried for it.
///
/// The rows differ along which reference is in play: the association named and held, no
/// association named with the model's own held, no association named with the model's own
/// gone, and a trained model this endpoint holds none of.
#[tokio::test]
async fn a_start_states_an_association_it_was_never_given_through_the_trained_model() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "start-model-reference").await;
    let held = held_association(&router, REGION, &membership, "assoc-for-model").await;

    // A model trained through an association this collaboration holds, and one trained
    // through an association nothing minted.
    let mut record = trained_model(&collaboration, &membership, REGION, "held-assoc");
    record.configured_model_algorithm_association_arn = held.clone();
    let model_with_association = seed_trained_model(&engine, record);
    let model_without_association = seed_trained_model(
        &engine,
        trained_model(&collaboration, &membership, REGION, "absent-assoc"),
    );
    let model_never_trained = trained_model_arn(&membership, "never-trained", REGION);

    // (case, the trained model the start names, the association it names, the sentence the
    //  refusal states — or `None` when the reference resolves and the gate must not refuse)
    let cases: &[(&str, &String, Option<&String>, Option<String>)] = &[
        (
            "the association the request names is held in this collaboration",
            &model_with_association,
            Some(&held),
            None,
        ),
        (
            "no association named, the model's own is held",
            &model_with_association,
            None,
            None,
        ),
        (
            "no association named, the model's own is gone",
            &model_without_association,
            None,
            Some(format!(
                "Configured Model Algorithm Association not found for Trained Model \
                 {model_without_association}. because no resource-based policy allows the \
                 cleanrooms-ml:StartTrainedModelInferenceJob action"
            )),
        ),
        (
            "a trained model this endpoint holds none of",
            &model_never_trained,
            Some(&held),
            Some(format!(
                "Configured Model Algorithm Association not found for Trained Model \
                 {model_never_trained}. because no resource-based policy allows the \
                 cleanrooms-ml:StartTrainedModelInferenceJob action"
            )),
        ),
    ];

    for (case, model, association, refusal) in cases {
        let answer = start(
            &router,
            REGION,
            &membership,
            start_request(&membership, REGION, model, association.map(String::as_str)),
        )
        .await;
        match refusal {
            Some(expected) => {
                assert_eq!(
                    answer.status, 403,
                    "case {case:?}: expected HTTP 403, got {} with {:?}",
                    answer.status, answer.body
                );
                let message = answer.at("message").as_str().unwrap_or_default().to_string();
                assert_eq!(
                    &message, expected,
                    "case {case:?}: expected the refusal to say {expected:?}, got {message:?}"
                );
            }
            None => {
                assert_ne!(
                    answer.status, 403,
                    "case {case:?}: a reference that resolves must not be refused, got {:?}",
                    answer.body
                );
                assert_ne!(
                    answer.error_code(),
                    "AccessDeniedException",
                    "case {case:?}: a reference that resolves must not be refused, got {:?}",
                    answer.body
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// `ListTrainedModelInferenceJobs`
// ---------------------------------------------------------------------------

/// `ListTrainedModelInferenceJobs` on `membership`, through `region`'s endpoint, with
/// `query` appended verbatim.
async fn list_under_membership(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    query: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!("/memberships/{membership}/trained-model-inference-jobs{query}"),
        None,
    )
    .await
}

/// The summaries the membership-scoped call reported, in the order it reported them.
fn membership_summaries(answer: &Answer) -> Vec<Value> {
    answer.body["trainedModelInferenceJobs"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "ListTrainedModelInferenceJobs must return a trainedModelInferenceJobs list: {:?}",
                answer.body
            )
        })
        .clone()
}

/// The `trainedModelInferenceJobArn` of each summary the membership-scoped call reported,
/// in the reported order.
fn membership_listed_arns(answer: &Answer) -> Vec<String> {
    membership_summaries(answer)
        .iter()
        .map(|summary| {
            summary["trainedModelInferenceJobArn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Until a job is started under it, every membership holds none — and a membership holding
/// none is reported as an empty list, not refused: the operation models no not-found error
/// for a membership.
///
/// The rows differ along why the membership holds nothing: an empty store, a store holding
/// another membership's jobs only, and a store holding that membership's own jobs in
/// another region only.
#[tokio::test]
async fn a_membership_holding_no_inference_jobs_reports_an_empty_list() {
    let (router, engine) = emulator();
    let collaboration = uuid(300);
    let membership = uuid(301);
    let other_membership = uuid(302);

    let cases: &[&str] = &[
        "an empty store",
        "another membership's jobs only",
        "its own jobs, in another region only",
    ];
    for case in cases.iter().copied() {
        match case {
            "another membership's jobs only" => {
                seed(
                    &engine,
                    inference_job(&collaboration, &other_membership, REGION, "elsewhere-0"),
                );
            }
            "its own jobs, in another region only" => {
                seed(
                    &engine,
                    inference_job(&collaboration, &membership, OTHER_REGION, "other-region-0"),
                );
            }
            _ => {}
        }

        let answer = list_under_membership(&router, REGION, &membership, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a membership holding no jobs must answer HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            membership_listed_arns(&answer).is_empty(),
            "case {case:?}: expected no jobs, got {:?}",
            answer.body
        );
        assert!(
            answer.at("nextToken").is_null(),
            "case {case:?}: an empty list carries no nextToken, got {:?}",
            answer.body
        );
    }
}

/// Each reported summary is the projection of the stored record: every member the record
/// holds is reported with the stored value, and a member the record does not hold — the
/// creator account the collaboration-scoped summary carries and this one does not model —
/// is not reported at all.
///
/// The rows differ along what the projection generalises over: the status, whether the
/// description, the model version, the association, the payer account and the metrics and
/// logs statuses are set, the output configuration's accept type and receiver, the name,
/// and the create/update instants.
#[tokio::test]
async fn a_membership_summary_projects_the_stored_record() {
    let (router, engine) = emulator();
    let collaboration = uuid(310);
    let membership = uuid(311);

    let mut expected: Vec<(String, Value)> = Vec::new();
    for (index, status) in INFERENCE_JOB_STATUSES.iter().enumerate() {
        let id = format!("summary-{index}");
        let mut record = inference_job(&collaboration, &membership, REGION, &id);
        record.status = (*status).to_string();
        record.create_time = instant(1_700_000_000 + index as u64);
        record.update_time = instant(1_700_000_500 + index as u64);
        record.output_configuration = output_configuration(
            // `InferenceOutputConfiguration$accept` is a 0..256 string; rows alternate so
            // a handler that reports one fixed content type fails here.
            if index % 2 == 0 {
                "application/json"
            } else {
                "text/csv"
            },
            if index % 3 == 0 {
                RECEIVER_ACCOUNT
            } else {
                PAYER_ACCOUNT
            },
        );
        // Every other row carries the optional members, so a handler that always reports
        // them, or never does, fails here.
        if index % 2 == 0 {
            record.description = Some(format!("the {status} job"));
            record.trained_model_version_identifier = Some(uuid(3_000 + index as u32));
            record.configured_model_algorithm_association_arn = Some(format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}\
                 /configured-model-algorithm-association/assoc-{index}"
            ));
            record.ml_model_inference_payer_account_id = Some(PAYER_ACCOUNT.to_string());
            record.metrics_status =
                Some(PUBLISH_STATUSES[index % PUBLISH_STATUSES.len()].to_string());
            record.metrics_status_details = Some(format!("metrics of job {index}"));
            record.logs_status =
                Some(PUBLISH_STATUSES[(index + 1) % PUBLISH_STATUSES.len()].to_string());
            record.logs_status_details = Some(format!("logs of job {index}"));
        }
        if index == 1 {
            // `NameString` admits 1..63 characters; a one-character name is the shortest
            // the model allows.
            record.name = "j".to_string();
        }

        let mut summary = json!({
            "trainedModelInferenceJobArn": &record.arn,
            "membershipIdentifier": &membership,
            "collaborationIdentifier": &collaboration,
            "trainedModelArn": &record.trained_model_arn,
            "name": &record.name,
            "status": &record.status,
            "outputConfiguration": {
                "accept": &record.output_configuration.accept,
                "members": [{
                    "accountId": &record.output_configuration.members[0].account_id,
                }],
            },
            "createTime": epoch_seconds(record.create_time),
            "updateTime": epoch_seconds(record.update_time),
        });
        for (member, value) in [
            ("description", record.description.as_deref()),
            (
                "trainedModelVersionIdentifier",
                record.trained_model_version_identifier.as_deref(),
            ),
            (
                "configuredModelAlgorithmAssociationArn",
                record.configured_model_algorithm_association_arn.as_deref(),
            ),
            (
                "mlModelInferencePayerAccountId",
                record.ml_model_inference_payer_account_id.as_deref(),
            ),
            ("metricsStatus", record.metrics_status.as_deref()),
            (
                "metricsStatusDetails",
                record.metrics_status_details.as_deref(),
            ),
            ("logsStatus", record.logs_status.as_deref()),
            ("logsStatusDetails", record.logs_status_details.as_deref()),
        ] {
            if let Some(value) = value {
                summary[member] = json!(value);
            }
        }
        expected.push((seed(&engine, record), summary));
    }

    let answer = list_under_membership(&router, REGION, &membership, "").await;
    assert_eq!(
        answer.status, 200,
        "listing the membership must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    let reported = membership_summaries(&answer);
    assert_eq!(
        reported.len(),
        expected.len(),
        "expected one summary per stored inference job, got {:?}",
        answer.body
    );
    expected.sort_by(|left, right| left.0.cmp(&right.0));
    for ((arn, want), got) in expected.iter().zip(reported.iter()) {
        assert_summary(arn, want, got);
    }
}

/// The membership-scoped list reports the jobs of the membership the request names, held
/// by the region the request reached, and no others: a job of another membership, and one
/// of this membership in another region, is reported by neither endpoint's call for it.
#[tokio::test]
async fn inference_jobs_are_reported_only_through_their_own_membership_and_region() {
    let (router, engine) = emulator();
    let collaboration = uuid(320);
    let membership = uuid(321);
    let other_membership = uuid(322);

    let here = seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "here-0"),
    );
    let other_member = seed(
        &engine,
        inference_job(&collaboration, &other_membership, REGION, "other-member-0"),
    );
    let other_region = seed(
        &engine,
        inference_job(&collaboration, &membership, OTHER_REGION, "other-region-0"),
    );

    // (case, the endpoint's region, the membership addressed, the jobs it must report)
    let cases: &[(&str, &str, &str, &[&String])] = &[
        ("its own membership, its own region", REGION, &membership, &[&here]),
        (
            "the other membership, same region",
            REGION,
            &other_membership,
            &[&other_member],
        ),
        (
            "the same membership through the other region",
            OTHER_REGION,
            &membership,
            &[&other_region],
        ),
        (
            "the other membership through the other region",
            OTHER_REGION,
            &other_membership,
            &[],
        ),
    ];

    for (case, region, addressed, want) in cases.iter().copied() {
        let answer = list_under_membership(&router, region, addressed, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let mut expected: Vec<String> = want.iter().map(|arn| (*arn).clone()).collect();
        expected.sort();
        assert_eq!(
            membership_listed_arns(&answer),
            expected,
            "case {case:?}: expected exactly the jobs that endpoint holds under that \
             membership, got {:?}",
            answer.body
        );
    }
}

/// The request filters on the trained model, and on the version of that model: a job of
/// the addressed membership is reported only when it ran what the request names, and a
/// filter naming something no job of it ran reports the empty list.
///
/// The rows differ along which filter members the request carries, and along what the
/// store holds for them: two models under the addressed membership, versioned and
/// unversioned jobs, and a job of another membership that ran one of those models.
#[tokio::test]
async fn the_membership_list_narrows_to_the_model_and_version_a_job_ran() {
    let (router, engine) = emulator();
    let collaboration = uuid(330);
    let membership = uuid(331);
    let other_membership = uuid(332);
    let model_a = trained_model_arn(&membership, "model-a", REGION);
    let model_b = trained_model_arn(&membership, "model-b", REGION);
    let version_one = uuid(333);
    let version_two = uuid(334);

    // (id, the membership the job was started under, the model it ran, the version it ran)
    let stored: &[(&str, &str, &str, Option<&str>)] = &[
        ("job-a1", &membership, &model_a, Some(&version_one)),
        ("job-a2", &membership, &model_a, Some(&version_two)),
        ("job-a3", &membership, &model_a, None),
        ("job-b1", &membership, &model_b, Some(&version_one)),
        ("job-b2", &membership, &model_b, None),
        ("job-x1", &other_membership, &model_a, Some(&version_one)),
    ];
    let mut arns = Vec::new();
    for (id, started_under, model, version) in stored.iter().copied() {
        let mut record = inference_job(&collaboration, started_under, REGION, id);
        record.trained_model_arn = model.to_string();
        record.trained_model_version_identifier = version.map(str::to_string);
        arns.push((id, seed(&engine, record)));
    }
    let arn_of = |id: &str| -> String {
        arns.iter()
            .find(|(stored_id, _)| *stored_id == id)
            .map(|(_, arn)| arn.clone())
            .expect("every seeded job is in the table")
    };
    let sorted = |ids: &[&str]| -> Vec<String> {
        let mut expected: Vec<String> = ids.iter().copied().map(arn_of).collect();
        expected.sort();
        expected
    };

    // (case, the query the request carries, the jobs it must report)
    let cases: Vec<(&str, String, Vec<String>)> = vec![
        (
            "no filter at all",
            String::new(),
            sorted(&["job-a1", "job-a2", "job-a3", "job-b1", "job-b2"]),
        ),
        (
            "one model",
            format!("?trainedModelArn={model_a}"),
            sorted(&["job-a1", "job-a2", "job-a3"]),
        ),
        (
            "the other model",
            format!("?trainedModelArn={model_b}"),
            sorted(&["job-b1", "job-b2"]),
        ),
        (
            "one model and one of its versions",
            format!("?trainedModelArn={model_a}&trainedModelVersionIdentifier={version_two}"),
            sorted(&["job-a2"]),
        ),
        (
            "a version alone, across both models",
            format!("?trainedModelVersionIdentifier={version_one}"),
            sorted(&["job-a1", "job-b1"]),
        ),
        (
            "a model and a version no job of it ran",
            format!("?trainedModelArn={model_b}&trainedModelVersionIdentifier={version_two}"),
            Vec::new(),
        ),
        (
            "a model no job ran",
            format!(
                "?trainedModelArn={}",
                trained_model_arn(&membership, "model-never-run", REGION)
            ),
            Vec::new(),
        ),
        (
            "a version no job ran",
            format!("?trainedModelVersionIdentifier={}", uuid(335)),
            Vec::new(),
        ),
    ];

    for (case, query, want) in &cases {
        let answer = list_under_membership(&router, REGION, &membership, query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            &membership_listed_arns(&answer),
            want,
            "case {case:?}: expected exactly the jobs the filter admits, in ARN order"
        );

        // The same filter, served one job per page, enumerates the same set: the filter
        // is applied before the page fills, so no token names a job the list skips.
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..=want.len() + 1 {
            let mut paged =
                format!("{query}{}maxResults=1", if query.is_empty() { '?' } else { '&' });
            if let Some(token) = token.as_deref() {
                paged.push_str(&format!("&nextToken={token}"));
            }
            let answer = list_under_membership(&router, REGION, &membership, &paged).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: page {page} expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            walked.extend(membership_listed_arns(&answer));
            token = answer
                .at("nextToken")
                .as_str()
                .map(std::string::ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            &walked, want,
            "case {case:?}: paging a filtered list must enumerate the same jobs"
        );
    }
}

/// `ListTrainedModelInferenceJobs` is `@paginated(items: trainedModelInferenceJobs)`:
/// whatever `maxResults` it is given, following `nextToken` to the end enumerates every
/// inference job of the membership exactly once, in one stable order, and no page is
/// longer than was asked for.
#[tokio::test]
async fn paging_a_membership_enumerates_every_inference_job_exactly_once() {
    let (router, engine) = emulator();
    let collaboration = uuid(340);
    let membership = uuid(341);
    let mut expected = Vec::new();
    for index in 0..7 {
        expected.push(seed(
            &engine,
            inference_job(&collaboration, &membership, REGION, &format!("paged-{index}")),
        ));
    }
    // A job of another membership, so a walk that forgets the scope reports eight.
    seed(
        &engine,
        inference_job(&collaboration, &uuid(342), REGION, "paged-elsewhere"),
    );
    expected.sort();

    // Rows differ in the page size: none at all, one, a size that does not divide the
    // total, the exact total, and the ceiling the model admits.
    let cases: &[(&str, Option<i64>)] = &[
        ("no maxResults at all", None),
        ("one at a time", Some(1)),
        ("two at a time", Some(2)),
        ("three at a time, which does not divide seven", Some(3)),
        ("exactly the number persisted", Some(7)),
        ("the ceiling the model admits", Some(MAX_RESULTS_CEILING)),
    ];

    for (case, max_results) in cases.iter().copied() {
        let page_limit = max_results.unwrap_or(MAX_RESULTS_CEILING);
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One more page than the smallest size could need, so a token that never
        // terminates fails here instead of hanging.
        for page in 0..=expected.len() + 1 {
            let mut query = String::new();
            if let Some(max) = max_results {
                query.push_str(&format!("?maxResults={max}"));
            }
            if let Some(token) = token.as_deref() {
                query.push(if query.is_empty() { '?' } else { '&' });
                query.push_str(&format!("nextToken={token}"));
            }
            let answer = list_under_membership(&router, REGION, &membership, &query).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: page {page} expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            let page_arns = membership_listed_arns(&answer);
            assert!(
                i64::try_from(page_arns.len()).expect("a page fits in i64") <= page_limit,
                "case {case:?}: page {page} is longer than {page_limit}, got {page_arns:?}"
            );
            walked.extend(page_arns);
            token = answer
                .at("nextToken")
                .as_str()
                .map(std::string::ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: paging must terminate, still holding {token:?} after {} pages",
            expected.len() + 2
        );
        assert_eq!(
            walked, expected,
            "case {case:?}: following nextToken must enumerate every inference job of the \
             membership exactly once, in the unpaged order"
        );
    }
}

/// `maxResults` is modelled `@range(min: 1, max: 100)`: each published bound is served and
/// a value past either one is refused.
#[tokio::test]
async fn max_results_outside_the_modelled_range_is_refused_by_the_membership_list() {
    let (router, engine) = emulator();
    let collaboration = uuid(350);
    let membership = uuid(351);
    seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "bounded-0"),
    );

    for accepted in [1, MAX_RESULTS_CEILING] {
        let answer =
            list_under_membership(&router, REGION, &membership, &format!("?maxResults={accepted}"))
                .await;
        assert_eq!(
            answer.status, 200,
            "case {accepted:?}: a published bound must be served, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            membership_listed_arns(&answer).len(),
            1,
            "case {accepted:?}: expected the one persisted inference job, got {:?}",
            answer.body
        );
    }

    for refused in [0, MAX_RESULTS_CEILING + 1] {
        let answer =
            list_under_membership(&router, REGION, &membership, &format!("?maxResults={refused}"))
                .await;
        assert_eq!(
            answer.status, 400,
            "case {refused:?}: a value past the modelled range must be refused with HTTP 400, \
             got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {refused:?}: expected ValidationException, got {:?}",
            answer.body
        );
    }
}

/// A `nextToken` this operation never issued is refused rather than silently serving the
/// first page, and a token of the right shape past the last inference job reports the
/// empty tail.
#[tokio::test]
async fn an_unissued_next_token_is_refused_by_the_membership_list() {
    let (router, engine) = emulator();
    let collaboration = uuid(360);
    let membership = uuid(361);
    seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "token-0"),
    );

    // Rows differ along how the token is wrong: not an ARN at all, an ARN of another
    // resource type in this service, a membership identifier that is not a UUID, a
    // missing trained-model-inference-job segment, an empty resource id and a short
    // account id.
    let cases: &[(&str, String)] = &[
        ("not an ARN at all", "page-2".to_string()),
        (
            "a training-dataset ARN",
            format!("arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:training-dataset/abc"),
        ),
        (
            "a trained model ARN",
            trained_model_arn(&membership, "model-0", REGION),
        ),
        (
            "an ML input channel ARN",
            ml_input_channel_arn(&membership, "channel-0", REGION),
        ),
        (
            "a membership that is not a UUID",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/not-a-uuid\
                 /trained-model-inference-job/job-0"
            ),
        ),
        (
            "no trained-model-inference-job segment",
            format!("arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}"),
        ),
        (
            "an empty trained-model-inference-job id",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}\
                 /trained-model-inference-job/"
            ),
        ),
        (
            "a short account id",
            format!(
                "arn:aws:cleanrooms-ml:{REGION}:00000:membership/{membership}\
                 /trained-model-inference-job/j"
            ),
        ),
    ];

    for (case, token) in cases {
        let answer =
            list_under_membership(&router, REGION, &membership, &format!("?nextToken={token}"))
                .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: an unissued nextToken must be refused with HTTP 400, got {} with \
             {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            answer.body
        );
    }

    // A token this operation DID issue the shape of — an inference job ARN past every
    // persisted one — is honoured, and reports the empty tail.
    let tail = trained_model_inference_job_arn(&membership, "zzzz", REGION);
    let answer =
        list_under_membership(&router, REGION, &membership, &format!("?nextToken={tail}")).await;
    assert_eq!(
        answer.status, 200,
        "a well-formed token past the last inference job must be honoured, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        membership_listed_arns(&answer).is_empty(),
        "a token past the last inference job reports no jobs, got {:?}",
        answer.body
    );
}

/// An inference job runs asynchronously, so the status the membership-scoped read reports
/// is the one the clock owes it now: a transition already due is materialised, one not yet
/// due is not, and the read itself changes nothing a later caller sees.
///
/// The rows differ along what the clock owes the stored record, and each is read twice
/// over — unfiltered and narrowed to the model those jobs ran — because the transition was
/// owed whichever call arrived.
#[tokio::test]
async fn the_membership_list_reports_the_status_the_clock_owes() {
    let (router, engine) = emulator();
    let collaboration = uuid(370);
    let membership = uuid(371);
    let now = SystemTime::now();

    // (case, the stored status, when the transition falls due, the status it moves to,
    //  the status the call must report)
    let cases: &[(&str, &str, Option<Duration>, &str, &str)] = &[
        ("no transition owed", "ACTIVE", None, "ACTIVE", "ACTIVE"),
        (
            "a transition already due",
            "CREATE_PENDING",
            Some(Duration::from_secs(0)),
            "ACTIVE",
            "ACTIVE",
        ),
        (
            "a transition not yet due",
            "CREATE_PENDING",
            Some(Duration::from_secs(3_600)),
            "ACTIVE",
            "CREATE_PENDING",
        ),
        (
            "a cancel not yet due",
            "CANCEL_PENDING",
            Some(Duration::from_secs(3_600)),
            "INACTIVE",
            "CANCEL_PENDING",
        ),
    ];

    let mut expected = Vec::new();
    let mut ran_model = String::new();
    for (index, (case, stored, due_in, moves_to, reported)) in cases.iter().copied().enumerate() {
        let mut record =
            inference_job(&collaboration, &membership, REGION, &format!("clock-{index}"));
        record.status = stored.to_string();
        record.pending = due_in.map(|due_in| PendingTransition {
            // A transition "already due" is one whose instant has passed, so it is owed
            // whether or not anybody called.
            due: if due_in.is_zero() {
                now - Duration::from_secs(1)
            } else {
                now + due_in
            },
            status: moves_to.to_string(),
        });
        ran_model = record.trained_model_arn.clone();
        expected.push((case, seed(&engine, record), reported));
    }

    let queries = [
        ("unfiltered", String::new()),
        (
            "filtered to the model these jobs ran",
            format!("?trainedModelArn={ran_model}"),
        ),
    ];
    // Read twice over: a reporting operation materialises only what the clock already
    // owed, so the second attempt answers exactly what the first one did.
    for attempt in 0..2 {
        for (view, query) in &queries {
            let answer = list_under_membership(&router, REGION, &membership, query).await;
            assert_eq!(
                answer.status, 200,
                "view {view:?}: attempt {attempt} expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            let reported = membership_summaries(&answer);
            for (case, arn, want) in &expected {
                let summary = reported
                    .iter()
                    .find(|summary| {
                        summary["trainedModelInferenceJobArn"].as_str() == Some(arn.as_str())
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: {arn} is missing from the {view} page {:?}",
                            answer.body
                        )
                    });
                assert_eq!(
                    summary["status"].as_str(),
                    Some(*want),
                    "case {case:?}: attempt {attempt} of the {view} page expected status \
                     {want:?}, got {summary:?}"
                );
            }
        }
    }
}

/// The membership-scoped list reports the persisted record another handler wrote, not a
/// copy of its own: a job stopped through `CancelTrainedModelInferenceJob` is read back
/// here carrying the status that cancel gave it, and then the one the clock owes it.
#[tokio::test]
async fn a_cancelled_job_is_read_back_through_the_membership_list() {
    let (router, engine) = emulator_with_memberships();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "membership-list-cancel").await;
    let arn = seed(
        &engine,
        inference_job(&collaboration, &membership, REGION, "read-back-0"),
    );

    let answer = cancel(&router, REGION, &membership, &arn).await;
    assert_eq!(
        answer.status, 200,
        "the cancel must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );

    let summary = membership_summaries(&list_under_membership(&router, REGION, &membership, "").await)
        .into_iter()
        .find(|summary| summary["trainedModelInferenceJobArn"].as_str() == Some(arn.as_str()))
        .unwrap_or_else(|| panic!("{arn} is missing from {membership}'s jobs"));
    let status = summary["status"].as_str().unwrap_or_default();
    // The cancel put the job on its way to stopping: it reports the transient status, or —
    // on a host slow enough for the clock-owed transition to have fallen due between the
    // cancel and this read — the one that transition materialises.
    assert!(
        status == CANCELLING || status == CANCELLED,
        "the cancelled job must be read back as {CANCELLING:?} or {CANCELLED:?}, got {summary:?}"
    );

    // The terminal status is owed by the CLOCK, so wait for that CONDITION.
    let deadline = SystemTime::now() + SETTLE_DEADLINE;
    loop {
        let answer = list_under_membership(&router, REGION, &membership, "").await;
        let reported = membership_summaries(&answer)
            .into_iter()
            .find(|summary| summary["trainedModelInferenceJobArn"].as_str() == Some(arn.as_str()))
            .unwrap_or_else(|| panic!("{arn} is missing from {membership}'s jobs: {:?}", answer.body));
        let status = reported["status"].as_str().unwrap_or_default().to_string();
        if status == CANCELLED {
            break;
        }
        assert!(
            SystemTime::now() < deadline,
            "the cancelled job never reached {CANCELLED:?} in the membership-scoped list, it \
             still reports {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
