// SPDX-License-Identifier: CC0-1.0

//! The INVOCATION half of the templated SAGEMAKER PIPELINE target: the
//! `StartPipelineExecution` one occurrence makes of the pipeline the target's ARN names.
//!
//! `Target$SageMakerPipelineParameters` is "the templated target type for the Amazon
//! SageMaker `StartPipelineExecution` API operation"
//! (`smithy_query(query="doc", shape="com.amazonaws.scheduler#Target",
//! member="SageMakerPipelineParameters")`), so a schedule whose `Target$Arn` names a
//! SageMaker PIPELINE is invoked by STARTING a run of that pipeline — the same reading
//! every other templated kind is invoked by ([`super::invocation`]), where the ARN names
//! the resource and the API is the one that kind of resource is invoked by. The block's
//! one member is `PipelineParameterList`, "list of parameter names and values to use when
//! executing the SageMaker Model Building Pipeline", so each `Name`/`Value` pair of it is
//! a parameter of the run and nothing else of the request is this service's to fill in.
//!
//! ## How the call is made
//!
//! `StartPipelineExecution` is an operation of an awsJson1_1 service
//! (`smithy_query(query="service_info")` of
//! `services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/
//! com-amazonaws-sagemaker-sagemaker.json`: awsJson1_1, `sigv4Name` `sagemaker`,
//! `endpointPrefix` `api.sagemaker`), so the call is one signed POST carrying the
//! operation in `x-amz-target` and its request as the body, made over the in-process
//! callback transport and signed through the tree's one in-process signer
//! ([`::service_common::in_process_sigv4`]) — so the run it starts is one SageMaker's own
//! `ListPipelineExecutions` and `DescribePipelineExecution` answer for. Nothing here opens
//! a socket.
//!
//! ## What the request carries, and what it does NOT
//!
//! The pipeline the target's ARN names (`StartPipelineExecution$PipelineName` is "the name
//! or ARN of the pipeline", so the ARN addresses it directly), the parameters the target's
//! block states, and the idempotency token that operation REQUIRES
//! (`ClientRequestToken`, modelled `@length 32..128` and `@required`), which is the
//! INVOCATION's own execution id: every attempt of one invocation shares that id
//! ([`super::invocation`]), so a second attempt of one occurrence answers the run the
//! first one started rather than starting a second run of the pipeline.
//!
//! `Target$Input` — "the text, or well-formed JSON, passed to the target" — names no
//! member of this operation's request: what a run of a pipeline is parameterised by is
//! `PipelineParameters`, which this target states in its own block, so a schedule's
//! `Input` reaches no member here and is not written into one.
//!
//! ## What an answer means
//!
//! `StartPipelineExecution` answers the `PipelineExecutionArn` of the run it started, so a
//! call naming one started the run this occurrence owed and a call naming none started
//! nothing: that is a failed invocation, which the schedule's retry policy and its
//! dead-letter route then act on ([`super::dead_letter`]), rather than a success nothing
//! ran behind.

use ::serde_json::{Map, Value};

use crate::ops::types::Target;

use super::dead_letter::{
    failure_of_entry, failure_of_raw, unanswered, Attempt, UNREADABLE_FAILURE_CODE,
};

/// The ARN namespace of Amazon SageMaker, whose pipelines a schedule starts runs of
/// (`smithy_query(query="service_info")` of that service: `arnNamespace` `sagemaker`).
pub(crate) const SAGEMAKER_ARN_NAMESPACE: &str = "sagemaker";

/// The resource type a SageMaker pipeline's ARN names
/// (`arn:<partition>:sagemaker:<region>:<account>:pipeline/<name>`), which is the resource
/// a templated SageMaker pipeline target addresses.
const PIPELINE_RESOURCE_TYPE: &str = "pipeline";

/// The IAM action this invocation performs: EventBridge Scheduler calls
/// `StartPipelineExecution` for a schedule whose target names a pipeline, which is the
/// permission its execution role has to carry.
pub(crate) const START_PIPELINE_EXECUTION_ACTION: &str = "sagemaker:StartPipelineExecution";

/// The signing name that service authenticates under, and the endpoint prefix its API
/// answers on (`sigv4Name` `sagemaker`, `endpointPrefix` `api.sagemaker`).
const SAGEMAKER_SIGNING_NAME: &str = "sagemaker";
/// See [`SAGEMAKER_SIGNING_NAME`].
const SAGEMAKER_ENDPOINT_PREFIX: &str = "api.sagemaker";

/// The `x-amz-target` prefix that service's awsJson1_1 API names its operations under,
/// which is its own service shape's name.
const SAGEMAKER_TARGET_PREFIX: &str = "SageMaker";

/// The operation this invocation IS, as that model spells it.
const START_PIPELINE_EXECUTION_OPERATION: &str = "StartPipelineExecution";

/// The media type an awsJson1_1 body carries.
const AWS_JSON_1_1: &str = "application/x-amz-json-1.1";

/// The header an AWS protocol names a refusal's own shape in.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The lowest status that is not a success, where the answer carries a refusal rather than
/// the operation's own result.
const FIRST_ERROR_STATUS: u16 = 400;

/// How much of the answer is read. The result is a handful of members, so the bytes one
/// invocation costs are fixed here rather than by whatever the invoked service answers.
const MAX_ANSWER_BYTES: usize = 64 * 1024;

/// The members of `StartPipelineExecution`'s own request, in that operation's model
/// spelling (`smithy_query(query="operation", operation="StartPipelineExecution",
/// model_path="services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/
/// com-amazonaws-sagemaker-sagemaker.json")`).
const PIPELINE_NAME_MEMBER: &str = "PipelineName";
/// See [`PIPELINE_NAME_MEMBER`].
const CLIENT_REQUEST_TOKEN_MEMBER: &str = "ClientRequestToken";
/// See [`PIPELINE_NAME_MEMBER`].
const PIPELINE_PARAMETERS_MEMBER: &str = "PipelineParameters";
/// See [`PIPELINE_NAME_MEMBER`]. One parameter of the run is a `Parameter`, whose members
/// are its name and its value.
const PARAMETER_NAME_MEMBER: &str = "Name";
/// See [`PIPELINE_NAME_MEMBER`].
const PARAMETER_VALUE_MEMBER: &str = "Value";

/// The member of that operation's ANSWER naming the run it started:
/// "the Amazon Resource Name (ARN) of the pipeline execution".
const PIPELINE_EXECUTION_ARN_MEMBER: &str = "PipelineExecutionArn";

/// Whether `parsed` names a SageMaker PIPELINE, which is the resource a templated
/// SageMaker pipeline target addresses.
///
/// A pipeline's ARN names the pipeline directly (`pipeline/<name>`): an ARN of that service
/// naming another of its resources — a pipeline EXECUTION, a model, an endpoint — names no
/// target this module starts a run for, so a schedule pointed at one invokes nothing rather
/// than being run against a pipeline read out of it.
pub(crate) fn names_pipeline(parsed: &::service_common::arn::Arn<'_>) -> bool {
    if parsed.vendor != SAGEMAKER_ARN_NAMESPACE
        || parsed.resource_type() != PIPELINE_RESOURCE_TYPE
    {
        return false;
    }
    parsed
        .resource
        .strip_prefix(PIPELINE_RESOURCE_TYPE)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains(['/', ':']))
}

/// The `StartPipelineExecution` request one occurrence of this target makes.
///
/// The ONE statement of that request: the attempt is made with it
/// ([`start_pipeline_execution`]) and an attempt that failed is dead-lettered as it
/// ([`super::invocation`]), so the document a client resubmits to replay the invocation is
/// the request the invocation was made with.
///
/// `execution_id` is the invocation's own execution id, which the request carries as its
/// idempotency token (see the module docs). A target stating no parameter list at all, or
/// an empty one, states no parameter for the run, so the member is left ABSENT rather than
/// filled in here — the pipeline's own declared defaults are that operation's to apply.
pub(crate) fn start_pipeline_execution_request(target: &Target, execution_id: &str) -> Value {
    let text = |value: &str| Value::String(value.to_string());
    let mut request = Map::new();
    request.insert(PIPELINE_NAME_MEMBER.to_string(), text(&target.arn));
    request.insert(
        CLIENT_REQUEST_TOKEN_MEMBER.to_string(),
        text(execution_id),
    );
    let parameters: Vec<Value> = target
        .sage_maker_pipeline_parameters
        .as_ref()
        .and_then(|parameters| parameters.pipeline_parameter_list.as_ref())
        .map(|list| {
            list.iter()
                .map(|parameter| {
                    let mut pair = Map::new();
                    pair.insert(PARAMETER_NAME_MEMBER.to_string(), text(&parameter.name));
                    pair.insert(PARAMETER_VALUE_MEMBER.to_string(), text(&parameter.value));
                    Value::Object(pair)
                })
                .collect()
        })
        .unwrap_or_default();
    if !parameters.is_empty() {
        request.insert(
            PIPELINE_PARAMETERS_MEMBER.to_string(),
            Value::Array(parameters),
        );
    }
    Value::Object(request)
}

/// Start the run this target describes, and answer what the call came to.
pub(crate) async fn start_pipeline_execution(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    target: &Target,
    execution_id: &str,
) -> Attempt {
    let request = start_pipeline_execution_request(target, execution_id);
    let answered = match answered(callback, region, &request).await {
        Ok(answered) => answered,
        // The call was made and nothing came back: that establishes nothing about the
        // request, so it is reported as a failure another attempt could still come to
        // something else for.
        Err(why) => return Attempt::Failed(unanswered(&why)),
    };
    if ::service_common::in_process_refusal::is_transport_refusal(&answered.payload) {
        return Attempt::NotAttempted(
            "no service of this emulator served the pipeline execution this SageMaker target \
             names"
                .to_string(),
        );
    }
    if answered.status >= FIRST_ERROR_STATUS {
        return Attempt::Failed(failure_of_raw(
            answered.status,
            answered.error_type.as_deref(),
            &answered.payload,
        ));
    }
    started(&answered.payload)
}

/// What an ACCEPTED answer means for the occurrence: a call that named the run it started
/// delivered the occurrence, and one that named none started nothing.
///
/// A started run is named by its `PipelineExecutionArn`, so an answer carrying none is a
/// FAILED invocation — reported under [`UNREADABLE_FAILURE_CODE`], the code this service
/// reports a failure it could not read the class of under — and is retried, dead-lettered
/// and counted like any other delivery the target did not accept, rather than a success
/// with no run behind it.
fn started(payload: &[u8]) -> Attempt {
    let named = ::serde_json::from_slice::<Value>(payload)
        .ok()
        .as_ref()
        .and_then(|answered| answered.get(PIPELINE_EXECUTION_ARN_MEMBER))
        .and_then(Value::as_str)
        .is_some_and(|arn| !arn.is_empty());
    if named {
        return Attempt::Delivered;
    }
    Attempt::Failed(failure_of_entry(
        UNREADABLE_FAILURE_CODE,
        "Amazon SageMaker named no pipeline execution for this run.",
        false,
    ))
}

/// What one in-process call came back with: the status, the error shape it named and its
/// body.
struct Answered {
    status: u16,
    error_type: Option<String>,
    payload: Vec<u8>,
}

/// Make the call, in process, and answer RAW what that service answered — or `Err` when
/// the call could not be MADE at all, which is a fact about this process rather than about
/// the run.
async fn answered(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    request: &Value,
) -> Result<Answered, String> {
    let host = format!("{SAGEMAKER_ENDPOINT_PREFIX}.{region}.amazonaws.com");
    let body = ::serde_json::to_vec(request).map_err(|error| error.to_string())?;
    let mut request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", &host)
        .header("content-type", AWS_JSON_1_1)
        .header(
            ::service_common::rpc_target::TARGET_HEADER,
            format!("{SAGEMAKER_TARGET_PREFIX}.{START_PIPELINE_EXECUTION_OPERATION}"),
        )
        .body(body)
        .map_err(|error| error.to_string())?;
    // The emulator verifies every request signature, so this call carries one too: the
    // credential the framework hands this service, signed through the tree's one
    // in-process signer. It is never reported or logged.
    ::service_common::in_process_sigv4::sign_callback_request(
        &mut request,
        SAGEMAKER_SIGNING_NAME,
        region,
        callback,
    )
    .await?;
    let (parts, body) = request.into_parts();
    let request = ::aws_smithy_runtime_api::http::Request::try_from(::http::Request::from_parts(
        parts,
        ::aws_smithy_types::body::SdkBody::from(::bytes::Bytes::from(body)),
    ))
    .map_err(|error| error.to_string())?;
    let answer = ::aws_smithy_runtime_api::client::http::HttpConnector::call(
        &callback.http_connector(),
        request,
    )
    .await
    .map_err(|error| error.to_string())?;
    let status = answer.status().as_u16();
    let error_type = answer
        .headers()
        .get(ERROR_TYPE_HEADER)
        .map(str::to_string);
    let payload: Vec<u8> = answer
        .body()
        .bytes()
        .ok_or("the in-process answer carried a streaming body")?
        .iter()
        .take(MAX_ANSWER_BYTES)
        .copied()
        .collect();
    Ok(Answered {
        status,
        error_type,
        payload,
    })
}

#[cfg(test)]
mod tests {
    //! The two readings this module owns that take no in-process call: which ARN names a
    //! pipeline, and the request one occurrence of such a target makes. The invocation
    //! itself is driven through real requests in `tests/all/sagemaker_target_invocation.rs`.

    use super::*;

    use crate::ops::types::{SageMakerPipelineParameter, SageMakerPipelineParameters};

    /// A target naming `arn`, with `parameters` as its pipeline parameter list.
    fn target(arn: &str, parameters: Option<Vec<(&str, &str)>>) -> Target {
        Target {
            arn: arn.to_string(),
            role_arn: format!(
                "arn:aws:iam::{}:role/scheduled",
                ::engine::emulator_account_id()
            ),
            sage_maker_pipeline_parameters: parameters.map(|parameters| {
                SageMakerPipelineParameters {
                    pipeline_parameter_list: Some(
                        parameters
                            .into_iter()
                            .map(|(name, value)| SageMakerPipelineParameter {
                                name: name.to_string(),
                                value: value.to_string(),
                            })
                            .collect(),
                    ),
                }
            }),
            ..Target::default()
        }
    }

    /// A pipeline's own ARN names a target this module starts a run for; an ARN of the same
    /// service naming another of its resources, or of another service, names none.
    #[test]
    fn only_a_pipelines_own_arn_names_this_target() {
        // (case, the ARN, whether it names a pipeline)
        let rows: [(&str, &str, bool); 7] = [
            (
                "a pipeline",
                "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/nightly",
                true,
            ),
            (
                "a pipeline in another partition",
                "arn:aws-cn:sagemaker:cn-north-1:000000000000:pipeline/nightly",
                true,
            ),
            (
                "a run OF a pipeline, which is another resource",
                "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/nightly/execution/abc123",
                false,
            ),
            (
                "an endpoint of the same service",
                "arn:aws:sagemaker:eu-west-2:000000000000:endpoint/nightly",
                false,
            ),
            (
                "the resource type with no name after it",
                "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/",
                false,
            ),
            (
                "a pipeline of another service's namespace",
                "arn:aws:codepipeline:eu-west-2:000000000000:pipeline/nightly",
                false,
            ),
            (
                "a queue",
                "arn:aws:sqs:eu-west-2:000000000000:nightly",
                false,
            ),
        ];

        for (case, arn, expected) in rows {
            let parsed = ::service_common::arn::parse(arn)
                .unwrap_or_else(|| panic!("case {case:?}: {arn} is a well-formed ARN"));
            let named = names_pipeline(&parsed);
            assert_eq!(
                named, expected,
                "case {case:?}: expected names_pipeline({arn}) == {expected}, got {named}"
            );
        }
    }

    /// One row of the request table: the case, the parameter list the target states, and the
    /// `PipelineParameters` the request then carries.
    type RequestRow = (&'static str, Option<Vec<(&'static str, &'static str)>>, Value);

    /// The request carries the pipeline the ARN names, the invocation's own execution id as
    /// the idempotency token, and one `Name`/`Value` pair per parameter the target states —
    /// and no parameter member at all for a target stating none.
    #[test]
    fn the_request_is_the_pipeline_the_token_and_the_parameters() {
        let arn = "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/nightly";
        let execution_id = "7ef2c0a4-17f0-4b34-9f1f-0bb9a8c2d3e4";
        // (case, the parameter list the target states, the PipelineParameters expected)
        let rows: [RequestRow; 4] = [
            ("no parameter block at all", None, Value::Null),
            (
                "an empty parameter list",
                Some(Vec::new()),
                Value::Null,
            ),
            (
                "one parameter",
                Some(vec![("RunLabel", "nightly-7")]),
                ::serde_json::json!([{ "Name": "RunLabel", "Value": "nightly-7" }]),
            ),
            (
                "two parameters, in the order the target states them",
                Some(vec![("RunLabel", "nightly-8"), ("Window", "PT1H")]),
                ::serde_json::json!([
                    { "Name": "RunLabel", "Value": "nightly-8" },
                    { "Name": "Window", "Value": "PT1H" },
                ]),
            ),
        ];

        for (case, parameters, expected) in rows {
            let request = start_pipeline_execution_request(&target(arn, parameters), execution_id);
            assert_eq!(
                request.get(PIPELINE_NAME_MEMBER),
                Some(&Value::String(arn.to_string())),
                "case {case:?}: expected the pipeline {arn} named, got {request}"
            );
            assert_eq!(
                request.get(CLIENT_REQUEST_TOKEN_MEMBER),
                Some(&Value::String(execution_id.to_string())),
                "case {case:?}: expected the execution id as the token, got {request}"
            );
            let carried = request
                .get(PIPELINE_PARAMETERS_MEMBER)
                .cloned()
                .unwrap_or(Value::Null);
            assert_eq!(
                carried, expected,
                "case {case:?}: expected {expected} as the run's parameters, got {carried}"
            );
        }
    }

    /// An answer naming the run started it; one naming none started nothing, which is a
    /// failure rather than a delivery.
    #[test]
    fn a_run_is_started_only_where_the_answer_names_it() {
        // (case, the answer's body, whether the occurrence was delivered)
        let rows: [(&str, &str, bool); 4] = [
            (
                "an answer naming the run",
                r#"{"PipelineExecutionArn":"arn:aws:sagemaker:eu-west-2:000000000000:pipeline/nightly/execution/abc123"}"#,
                true,
            ),
            ("an answer naming no run", "{}", false),
            (
                "an answer whose member is empty",
                r#"{"PipelineExecutionArn":""}"#,
                false,
            ),
            ("a body that is no document", "not-json", false),
        ];

        for (case, payload, expected) in rows {
            let delivered = matches!(started(payload.as_bytes()), Attempt::Delivered);
            assert_eq!(
                delivered, expected,
                "case {case:?}: expected delivered={expected}, got {delivered}"
            );
        }
    }
}
