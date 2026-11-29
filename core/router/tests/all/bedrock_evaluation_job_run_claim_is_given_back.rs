// SPDX-License-Identifier: CC0-1.0

//! An evaluation job whose run was CLAIMED but never written back still owes that run, so a
//! client that merely polls the job finds its results and its terminal status.
//!
//! RULE: the work an accepted asynchronous job owes stays owed until something has RECORDED
//! what it established. `CreateEvaluationJob` answers the modelled 202 and the evaluation —
//! the records of every dataset its `datasetMetricConfigs` names, invoked on the model its
//! `inferenceConfig` names and saved under `outputDataConfig.s3Uri` ("the Amazon S3 URI where
//! the results of the evaluation job are saved",
//! `smithy_query(query="shape",shape="EvaluationOutputDataConfig")`) — is performed after that
//! answer, so the call that accepts the job CLAIMS that work. A claim is only as good as the
//! outcome it writes back: a claim whose holder recorded nothing established nothing, so the
//! first reporting call the clock has left the job's completion behind performs the run itself
//! rather than reporting a job as having run when its results were never saved. A run whose
//! outcome WAS recorded is never performed again, so what a client fetched out of the output
//! location stays what it fetched.
//!
//! That is the half the sibling suites cannot pin: `all/bedrock_evaluation_job_*.rs` drive the
//! happy path, where the acceptance-time run records its outcome in milliseconds. Here the
//! stored record is put into each of the claim states a job can be in when a client reads it,
//! with the results it had SAVED removed from the object store first, so what the read does
//! about the claim is observable: a listing of the output prefix reports the results again
//! exactly where the run is still owed.
//!
//! The rows span what the rule generalises over: the state of the claim (never taken, taken
//! and given back, taken and never written back, taken and still inside the span the run is
//! given, and written back) beside the task type and built-in dataset whose records are
//! evaluated.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use crate::bedrock_evaluation_job_saves_its_results_in_s3::{
    bedrock as call_bedrock, emulator_over, given_bucket, given_role, listed_keys, s3, BUCKET,
    COMPLETE_AFTER, EVALUATED_MODEL, EVALUATED_MODEL_ARN, METRIC_ACCURACY, POLL_BUDGET, POLL_STEP,
};
use crate::cloudfront_key_value_store_handshake::segment as form_encode;

/// What a stored job's run still owes when a client reads it, as the fields that answer it
/// hold: whether the job owes the run, whether anything has written back what a run
/// established, and how long ago the claim was taken.
#[derive(Debug, Clone, Copy)]
struct Claim {
    /// `EvaluationJobRecord::run_owed` — the run has not been taken, or was given back.
    owed: bool,
    /// `EvaluationJobRecord::run_recorded` — an outcome has been written back.
    recorded: bool,
    /// `EvaluationJobRecord::run_claimed_at`, as an age: how long ago the claim was taken,
    /// and `None` for a job no call has claimed the run of.
    claimed_ago: Option<Duration>,
}

/// One row: the job to submit, and what a read of it must do about the claim it is left in.
struct Row {
    case: &'static str,
    name: &'static str,
    /// `taskType` — a value of the modelled `EvaluationTaskType`.
    task_type: &'static str,
    /// `dataset.name` — a built-in prompt dataset.
    dataset: &'static str,
    /// The claim state the stored record is put into before the job is read.
    claim: Claim,
    /// Whether the read must perform the run the claim leaves owed, which is observable as
    /// the result object being saved again.
    runs_again: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a run nothing has taken",
            name: "eval-claim-owed",
            task_type: "QuestionAndAnswer",
            dataset: "Builtin.BoolQ",
            claim: Claim {
                owed: true,
                recorded: false,
                claimed_ago: None,
            },
            runs_again: true,
        },
        Row {
            case: "a run its holder took and gave back, over another task type and dataset",
            name: "eval-claim-deferred",
            task_type: "Classification",
            dataset: "Builtin.WomensEcommerceClothingReviews",
            claim: Claim {
                owed: true,
                recorded: false,
                claimed_ago: None,
            },
            runs_again: true,
        },
        Row {
            case: "a run its holder took and never wrote back",
            name: "eval-claim-lost",
            task_type: "QuestionAndAnswer",
            dataset: "Builtin.NaturalQuestions",
            claim: Claim {
                owed: false,
                recorded: false,
                claimed_ago: Some(COMPLETE_AFTER + Duration::from_secs(1)),
            },
            runs_again: true,
        },
        Row {
            case: "a run its holder took and is still performing inside the run span",
            name: "eval-claim-in-flight",
            task_type: "QuestionAndAnswer",
            dataset: "Builtin.TriviaQA",
            claim: Claim {
                owed: false,
                recorded: false,
                claimed_ago: Some(Duration::ZERO),
            },
            runs_again: false,
        },
        Row {
            case: "a run whose outcome was written back",
            name: "eval-claim-recorded",
            task_type: "Classification",
            dataset: "Builtin.WomensEcommerceClothingReviews",
            claim: Claim {
                owed: false,
                recorded: true,
                claimed_ago: None,
            },
            runs_again: false,
        },
    ]
}

impl Row {
    /// The result object this row's run saves, in the layout a reader of the output walks.
    fn expected_key(&self, job_id: &str) -> String {
        format!(
            "eval-output/{}/{job_id}/models/{EVALUATED_MODEL}/taskTypes/{}/datasets/{}/output.jsonl",
            self.name, self.task_type, self.dataset
        )
    }

    /// The submission body.
    fn submission(&self, role_arn: &str) -> Value {
        json!({
            "jobName": self.name,
            "roleArn": role_arn,
            "outputDataConfig": {"s3Uri": format!("s3://{BUCKET}/eval-output/")},
            "evaluationConfig": {"automated": {"datasetMetricConfigs": [{
                "taskType": self.task_type,
                "dataset": {"name": self.dataset},
                "metricNames": [METRIC_ACCURACY],
            }]}},
            "inferenceConfig": {"models": [
                {"bedrockModel": {"modelIdentifier": EVALUATED_MODEL_ARN}},
            ]},
        })
    }
}

/// The prefix every row writes under, which is what a client lists.
const OUTPUT_PREFIX: &str = "eval-output";

/// List the output prefix until it reports `key`: the results of an accepted job are saved by
/// the run its submission started, so the wait is for the CONDITION, bounded by a budget
/// generous next to the span the completion is owed in.
async fn key_appears(router: &MultiServiceRouter, case: &str, key: &str) {
    let started = ::std::time::Instant::now();
    loop {
        let keys = listed_keys(router, case, OUTPUT_PREFIX).await;
        if keys.iter().any(|listed| listed == key) {
            return;
        }
        assert!(
            started.elapsed() < POLL_BUDGET,
            "case {case:?}: the results of an accepted job must appear under \
             {OUTPUT_PREFIX:?} (the run span is {COMPLETE_AFTER:?}), expected {key:?}, listing \
             reports {keys:?}"
        );
        ::tokio::time::sleep(POLL_STEP).await;
    }
}

/// Put the stored job into the claim state `row` describes, with its completion already owed,
/// so what the next READ does about that claim is what the row observes.
///
/// The record is aged rather than waited on: the store holds the due INSTANT, so moving it
/// into the past is what makes the completion due.
fn given_claim(engine: &engine::InMemoryEngine, case: &str, arn: &str, claim: Claim) {
    let state = bedrock::state::service_state(engine)
        .expect("the shared engine carries the control plane's store");
    let mut store = state.lock();
    let job = store
        .evaluation_jobs
        .get_mut(arn)
        .unwrap_or_else(|| panic!("case {case:?}: the store must hold the created job {arn}"));
    job.status = bedrock::state::EVALUATION_JOB_STATUS_IN_PROGRESS;
    job.terminal_status = bedrock::state::EVALUATION_JOB_STATUS_COMPLETED;
    job.failure_messages.clear();
    job.completed_due_at = Some(SystemTime::now() - Duration::from_secs(1));
    job.run_owed = claim.owed;
    job.run_recorded = claim.recorded;
    job.run_claimed_at = claim
        .claimed_ago
        .map(|age| SystemTime::now() - age);
}

#[tokio::test]
async fn a_run_claim_nothing_wrote_back_is_owed_again_to_the_next_read() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_over(Arc::clone(&engine));
    given_bucket(&router).await;
    let role_arn = given_role(&router).await;

    for row in rows() {
        let case = row.case;
        let (status, accepted) = call_bedrock(
            &router,
            "POST",
            "/evaluation-jobs",
            Some(row.submission(&role_arn)),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: the submission must be accepted, got {status} with {accepted:?}"
        );
        let arn = accepted
            .get("jobArn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let job_id = arn.rsplit('/').next().unwrap_or_default().to_string();
        let key = row.expected_key(&job_id);

        // The run the submission started saves the results, which is what the sibling suites
        // pin; this row then takes them away again, so performing the run is observable.
        key_appears(&router, case, &key).await;
        let (status, body) = s3(&router, "DELETE", &format!("/{BUCKET}/{key}"), &[]).await;
        assert_eq!(
            status, 204,
            "case {case:?}: the saved result object must be removable, got {status} with \
             {body:?}"
        );
        let keys = listed_keys(&router, case, OUTPUT_PREFIX).await;
        assert!(
            !keys.contains(&key),
            "case {case:?}: the result object must be gone before the job is read, got {keys:?}"
        );

        given_claim(&engine, case, &arn, row.claim);

        let (status, document) = call_bedrock(
            &router,
            "GET",
            &format!("/evaluation-jobs/{}", form_encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job must stay readable, got {status} with {document:?}"
        );
        assert_eq!(
            document.get("status").and_then(Value::as_str),
            Some("Completed"),
            "case {case:?}: a job whose completion the clock has made due reports the terminal \
             status its run ended in, got {document:?}"
        );

        let keys = listed_keys(&router, case, OUTPUT_PREFIX).await;
        assert_eq!(
            keys.contains(&key),
            row.runs_again,
            "case {case:?}: a read performs a run still owed and no other, so the result \
             object {key:?} is expected {} after it, got {keys:?}",
            if row.runs_again { "saved" } else { "absent" }
        );

        if row.runs_again {
            // The results the read saved are the job's own records, not an empty object.
            let (status, body) = s3(&router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the result object must be readable, got {status} with {body:?}"
            );
            let records: Vec<Value> = body
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    serde_json::from_str(line)
                        .unwrap_or_else(|error| panic!("case {case:?}: {line:?} is not JSON: {error}"))
                })
                .collect();
            assert!(
                !records.is_empty(),
                "case {case:?}: the result object carries the evaluated records, got {body:?}"
            );
            assert!(
                records.iter().all(|record| record
                    .pointer("/modelResponses/0/response")
                    .and_then(Value::as_str)
                    .is_some_and(|response| !response.is_empty())),
                "case {case:?}: every saved record carries what the inference answered, got \
                 {body:?}"
            );
        }

        // Reading again neither performs the run a second time nor moves the job on: the
        // claim the first read gave back was taken by that read and written back by it.
        let (status, again) = call_bedrock(
            &router,
            "GET",
            &format!("/evaluation-jobs/{}", form_encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job must stay readable, got {status} with {again:?}"
        );
        assert_eq!(
            again, document,
            "case {case:?}: a read reports the job, it does not move it on, got {document:?} \
             then {again:?}"
        );
    }
}
