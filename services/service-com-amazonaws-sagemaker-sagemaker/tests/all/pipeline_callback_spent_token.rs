// SPDX-License-Identifier: CC0-1.0

//! What this service answers a worker that reports an outcome for a callback step that is no
//! longer awaiting one — a SPENT callback token.
//!
//! The rule under test: a report presented for a step whose status is neither `Executing`
//! nor `Stopping` is refused HTTP 400 `ValidationException`, naming the step and the outcome
//! the call asked for, and it changes nothing — the step keeps the outcome, the output
//! parameters and the reason the first, winning call gave it, and so does its run.
//!
//! That refusal is of the REQUEST and not of a concurrent write: nothing a retry could
//! resolve, which is why the code a retrying worker branches on must not read as a
//! transient conflict.
//!
//! Rows differ along the outcome the winning call reported (success with output parameters,
//! failure with a reason), along the operation the spent token is re-presented to (which is
//! what words the refusal's outcome), along the step's name as the definition declared it
//! (the sentence's variable part), and along whether the re-presenting call carries a
//! `ClientRequestToken` at all.
//!
//! No row holds a step at `Stopping`, the other status in which an outcome can still be
//! reported: a stop of a run with a waiting callback step leaves that step `Executing` and
//! sends the additional message the worker answers (`StopPipelineExecution`'s own doc, and
//! [`super::pipeline_callback_step`]'s stop case), so nothing here puts a step in that
//! status. It is admitted because `StepStatus` declares it and a step in it is still
//! awaiting its worker, not because any row reaches it.
//!
//! The arrangement reaches Amazon SQS (the queue a callback step hands its work over
//! through) and IAM (the run's role), so this suite reuses the multi-service harness of
//! [`super::pipeline_callback_step`] rather than building a second one.

use serde_json::{json, Value};

use super::inference_deployment_lifecycle::{error_code, message, str_field};
use super::pipeline_callback_step::{
    callback_metadata, callback_step, given_role, sole_step, Emulator,
};
use super::pipeline_lifecycle::token;

/// Which settling operation a call is: the two halves of the Callback step's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    Success,
    Failure,
}

impl Report {
    /// The operation name a report of this kind is sent to.
    fn operation(self) -> &'static str {
        match self {
            Self::Success => "SendPipelineExecutionStepSuccess",
            Self::Failure => "SendPipelineExecutionStepFailure",
        }
    }

    /// The request body a report of this kind sends for `callback_token`, with
    /// `client_request_token` when the caller presents one.
    fn body(self, callback_token: &str, client_request_token: Option<String>) -> Value {
        let mut body = match self {
            Self::Success => json!({
                "CallbackToken": callback_token,
                "OutputParameters": [{ "Name": "Verdict", "Value": "approved" }],
            }),
            Self::Failure => json!({
                "CallbackToken": callback_token,
                "FailureReason": "the worker could not finish the work",
            }),
        };
        if let Some(presented) = client_request_token {
            body["ClientRequestToken"] = Value::String(presented);
        }
        body
    }

    /// The outcome this operation asks the step to be, as the refusal words it.
    fn outcome(self) -> &'static str {
        match self {
            Self::Success => "succeeded",
            Self::Failure => "failed",
        }
    }

    /// The `StepStatus` a step this report settled holds
    /// (`smithy_query(query="shape",shape="StepStatus")`).
    fn settled_status(self) -> &'static str {
        match self {
            Self::Success => "Succeeded",
            Self::Failure => "Failed",
        }
    }
}

/// The sentence this service refuses a report for a step that is no longer awaiting one
/// with: the fixed text `Step ` and ` cannot be <outcome> as it is not in Executing or
/// Stopping statuses.` around the step's name as the definition declared it and the run it
/// belongs to. `Executing` and `Stopping` are the two `StepStatus` members in which a step
/// can still be settled (`smithy_query(query="shape",shape="StepStatus")`).
fn spent_token_refusal(step: &str, execution_arn: &str, outcome: &str) -> String {
    format!(
        "Step {step} of pipeline execution {execution_arn} cannot be {outcome} as it is not \
         in Executing or Stopping statuses."
    )
}

/// RULE: a callback token whose step is no longer awaiting an outcome is refused HTTP 400
/// `ValidationException` naming the step and the outcome asked for, and the refused call
/// changes nothing.
#[tokio::test]
async fn a_spent_callback_token_is_refused_as_a_validation_failure() {
    /// One arrangement: the step's declared name, the call that spends the token, and the
    /// call that presents it afterwards.
    struct Row {
        case: &'static str,
        step_name: &'static str,
        winning: Report,
        spent: Report,
    }
    let rows = [
        Row {
            case: "a success-settled step, reported successful again",
            step_name: "AwaitApproval",
            winning: Report::Success,
            spent: Report::Success,
        },
        Row {
            case: "a success-settled step, reported failed",
            step_name: "Await_Signoff-2",
            winning: Report::Success,
            spent: Report::Failure,
        },
        Row {
            case: "a failure-settled step, reported successful",
            step_name: "W",
            winning: Report::Failure,
            spent: Report::Success,
        },
        Row {
            case: "a failure-settled step, reported failed again",
            step_name: "WaitForTheHumanToDecideBeforeTheModelIsPromoted",
            winning: Report::Failure,
            spent: Report::Failure,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let queue_url = emulator.given_queue(&format!("spenttokens{index}")).await;
        let role = given_role(&emulator, &format!("spentexec{index}")).await;
        let execution = emulator
            .given_run(
                &format!("spentpipe{index}"),
                &role,
                json!([callback_step(row.step_name, &queue_url, json!({}))]),
            )
            .await;
        let waiting = sole_step(case, &emulator.steps(&execution).await);
        let held = str_field(&callback_metadata(case, &waiting), "CallbackToken");

        // The winning call settles the step, so the token is spent from here on.
        let settled_by = token(&format!("win{index}"));
        let answered = emulator
            .sagemaker_ok(
                row.winning.operation(),
                &row.winning.body(&held, Some(settled_by.clone())),
            )
            .await;
        assert_eq!(
            str_field(&answered, "PipelineExecutionArn"),
            execution,
            "case {case:?}: the winning call answers the run its token belonged to, got \
             {answered}"
        );
        let settled = sole_step(case, &emulator.steps(&execution).await);
        assert_eq!(
            str_field(&settled, "StepStatus"),
            row.winning.settled_status(),
            "case {case:?}: the winning call settles the step, got {settled}"
        );

        // Presenting the spent token again is refused — with a `ClientRequestToken` of its
        // own, and then with none at all, because neither is the token that settled the
        // step and so neither is a retry of the call that did.
        let presentations = [
            ("a fresh client request token", Some(token(&format!("spent{index}")))),
            ("no client request token", None),
        ];
        for (presentation, client_request_token) in presentations {
            let (status, refused) = emulator
                .sagemaker(
                    row.spent.operation(),
                    &row.spent.body(&held, client_request_token),
                )
                .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (400, "ValidationException"),
                "case {case:?} with {presentation}: expected 400 ValidationException, got \
                 {status} with {refused}"
            );
            assert_eq!(
                message(&refused),
                spent_token_refusal(row.step_name, &execution, row.spent.outcome()),
                "case {case:?} with {presentation}: the refusal names the step and the \
                 outcome asked for, got {refused}"
            );
            assert!(
                !message(&refused).contains(&held),
                "case {case:?} with {presentation}: the token is not quoted back, got \
                 {refused}"
            );
        }

        // Nothing the refused calls carried reached the step or its run: both still report
        // exactly what the winning call left them with.
        let after = sole_step(case, &emulator.steps(&execution).await);
        assert_eq!(
            after, settled,
            "case {case:?}: a refused report leaves the step exactly as the winning call \
             settled it, got {after}"
        );

        // And the retry of the winning call still completes, rather than being refused with
        // the spent-token sentence: the member documents it completes no more than once.
        let replayed = emulator
            .sagemaker_ok(
                row.winning.operation(),
                &row.winning.body(&held, Some(settled_by)),
            )
            .await;
        assert_eq!(
            str_field(&replayed, "PipelineExecutionArn"),
            execution,
            "case {case:?}: the retry of the winning call answers its run again, got \
             {replayed}"
        );
    }
}
