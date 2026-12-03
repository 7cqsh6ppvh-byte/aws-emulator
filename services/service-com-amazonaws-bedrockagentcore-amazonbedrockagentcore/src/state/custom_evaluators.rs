// SPDX-License-Identifier: CC0-1.0

//! The evaluator an on-demand evaluation runs: [`resolve_custom_evaluator`], which reads
//! the evaluator an `evaluatorId` of the customer-evaluator family names off the component
//! that OWNS evaluators, and [`invoke_code_evaluator`], which runs the function a
//! code-based one is configured with.
//!
//! A custom evaluator is created, read, updated and deleted through the AgentCore CONTROL
//! plane (`CreateEvaluator` / `GetEvaluator` / `UpdateEvaluator` / `DeleteEvaluator`), so
//! the evaluator a data-plane evaluation runs with is the record that plane holds — an id
//! naming none is the only one reported missing. Reading that store materialises the
//! deletions the clock has already made due, which were owed at this instant whether or
//! not anybody called; nothing else of either plane's state is changed.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;

/// The control plane's own store, as this resolver reads it.
type ControlStore =
    control_plane::state::ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState;

/// The sentence a call is refused with when the component that owns evaluators cannot be
/// reached, which is this emulator's fault and not the request's.
pub const EVALUATOR_STORE_UNAVAILABLE: &str =
    "the shared engine does not carry the AgentCore control plane's state";

/// How long a code-based evaluator's function is waited for when its configuration names
/// no timeout: "The timeout in seconds for the Lambda function invocation. Defaults to
/// 60." (`smithy_query(query="shape", shape="LambdaEvaluatorConfig")` on the AgentCore
/// control plane's model).
pub const DEFAULT_EVALUATOR_LAMBDA_TIMEOUT: Duration = Duration::from_secs(60);

/// The `EvaluatorLevel` members an evaluator is defined at: "`TOOL_CALL` for individual
/// tool invocations, `TRACE` for single request-response interactions, or `SESSION` for
/// entire conversation sessions" (`smithy_query(query="shape", shape="EvaluatorLevel")` on
/// the AgentCore control plane's model).
pub const EVALUATOR_LEVEL_TOOL_CALL: &str = "TOOL_CALL";
/// See [`EVALUATOR_LEVEL_TOOL_CALL`].
pub const EVALUATOR_LEVEL_TRACE: &str = "TRACE";
/// See [`EVALUATOR_LEVEL_TOOL_CALL`].
pub const EVALUATOR_LEVEL_SESSION: &str = "SESSION";

/// What an `evaluatorId` of the customer-evaluator family resolved to.
#[derive(Debug, Clone)]
pub enum ResolvedCustomEvaluator {
    /// This account holds the evaluator: everything an evaluation runs it by.
    Held(HeldEvaluator),
    /// No evaluator of this account holds the id.
    Missing,
    /// The component that owns evaluators could not be reached, which is this emulator's
    /// own failure rather than a missing evaluator.
    StoreUnavailable,
}

/// One evaluator this account holds, as an evaluation reads it.
#[derive(Debug, Clone)]
pub struct HeldEvaluator {
    pub evaluator_id: String,
    pub evaluator_arn: String,
    /// The evaluator's own name, which a result reports beside its id.
    pub name: String,
    /// The level it was registered at ([`EVALUATOR_LEVEL_TOOL_CALL`]), which is the scope
    /// it evaluates at.
    pub level: String,
    /// The function it evaluates WITH, for a code-based evaluator; `None` for one whose
    /// configuration names no function (an LLM-as-a-Judge or a derived evaluator).
    pub lambda: Option<LambdaEvaluator>,
}

/// The function a code-based evaluator is configured with.
#[derive(Debug, Clone)]
pub struct LambdaEvaluator {
    /// "The Amazon Resource Name (ARN) of the Lambda function that implements the
    /// evaluation logic."
    pub arn: String,
    /// How long the invocation is waited for, from the configuration's own
    /// `lambdaTimeoutInSeconds` ([`DEFAULT_EVALUATOR_LAMBDA_TIMEOUT`] where it names
    /// none).
    pub timeout: Duration,
}

/// The evaluator `evaluator_id` names, read off the component that owns evaluators.
///
/// A READ of that store: it materialises the evaluator removals the clock already made
/// due and changes nothing else.
pub fn resolve_custom_evaluator<Eng: Send + Sync + 'static>(
    engine: &Eng,
    evaluator_id: &str,
    now: SystemTime,
) -> ResolvedCustomEvaluator {
    let Some(control) = control_plane::state::service_state(engine) else {
        return ResolvedCustomEvaluator::StoreUnavailable;
    };
    let mut store = control.lock();
    store.expire_deleted_evaluators(now);
    match held_evaluator(&store, evaluator_id) {
        Some(held) => ResolvedCustomEvaluator::Held(held),
        None => ResolvedCustomEvaluator::Missing,
    }
}

/// The record the control plane holds under `evaluator_id`, as an evaluation reads it.
fn held_evaluator(store: &ControlStore, evaluator_id: &str) -> Option<HeldEvaluator> {
    let record = store.evaluators.get(evaluator_id)?;
    Some(HeldEvaluator {
        evaluator_id: record.evaluator_id.clone(),
        evaluator_arn: record.evaluator_arn.clone(),
        name: record.name.clone(),
        level: record.level.clone(),
        lambda: configured_function(&record.evaluator_config),
    })
}

/// The function an evaluator configuration evaluates with: the one a code-based
/// configuration names, and none for every other configuration member.
fn configured_function(
    config: &control_plane::ops::types::EvaluatorConfig,
) -> Option<LambdaEvaluator> {
    use control_plane::ops::types::{CodeBasedEvaluatorConfig, EvaluatorConfig};
    let EvaluatorConfig::codeBased(CodeBasedEvaluatorConfig::lambdaConfig(configured)) = config
    else {
        return None;
    };
    Some(LambdaEvaluator {
        arn: configured.lambda_arn.clone(),
        timeout: configured
            .lambda_timeout_in_seconds
            .and_then(|seconds| u64::try_from(seconds).ok())
            .map_or(DEFAULT_EVALUATOR_LAMBDA_TIMEOUT, Duration::from_secs),
    })
}

/// What the function behind a code-based evaluator answered for one evaluated unit.
#[derive(Debug)]
pub enum CodeEvaluatorAnswer {
    /// The function RAN and returned a response payload. A function that raised returned
    /// one too — its own error report — and that is the response the evaluation reads: it
    /// either states a verdict or it does not.
    Answered(Vec<u8>),
    /// The function never ran: the invocation was refused, or it did not answer inside the
    /// evaluator's configured timeout, so there is no response to read and `detail` says
    /// why.
    NotAnswered { detail: String },
}

/// Invoke `evaluator`'s function with `payload` and report what it answered.
///
/// The function is reached the way any emulated service reaches another: through the
/// in-process callback ([`smithy_server_runtime::OperationContext::callback`]), so this
/// crate names no other service crate, and it is waited for no longer than the evaluator's
/// own configured timeout.
pub async fn invoke_code_evaluator(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    evaluator: &LambdaEvaluator,
    payload: Vec<u8>,
) -> CodeEvaluatorAnswer {
    let answered = ::tokio::time::timeout(
        evaluator.timeout,
        control_plane::state::invoke_lambda_tool(ctx, &evaluator.arn, payload, None),
    )
    .await;
    match answered {
        Ok(Ok(invocation)) => CodeEvaluatorAnswer::Answered(invocation.payload),
        Ok(Err(refused)) => CodeEvaluatorAnswer::NotAnswered { detail: refused },
        Err(_) => CodeEvaluatorAnswer::NotAnswered {
            detail: format!(
                "the function did not answer within {} seconds",
                evaluator.timeout.as_secs()
            ),
        },
    }
}
