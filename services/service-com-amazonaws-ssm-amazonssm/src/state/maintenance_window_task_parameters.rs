// SPDX-License-Identifier: CC0-1.0

//! Which `TaskInvocationParameters` a maintenance-window task registration may state, and why
//! one is refused: the ONE reading of "the parameters that the task should use during
//! execution. Populate only the fields that match the task type. All other fields should be
//! empty" (`RegisterTaskWithMaintenanceWindowRequest$TaskInvocationParameters`, stated again on
//! `UpdateMaintenanceWindowTaskRequest$TaskInvocationParameters`).
//!
//! Two things make a stated structure one no task could run, and both are refused before
//! anything is written, so a registration the caller was told succeeded is one a run can
//! actually dispatch ([`super::maintenance_window_task_calls`]):
//!
//! * A block for a task type OTHER than the one being registered. Each member of
//!   `MaintenanceWindowTaskInvocationParameters` is the parameters "for a `<TYPE>` task type",
//!   and one dispatch reads only the block of the task's own type, so a block of another type
//!   is a field that does not match the task type — the one the sentence above says should be
//!   empty.
//! * A member the model documents as a JSON DOCUMENT whose text is not JSON. "The inputs for
//!   the `STEP_FUNCTIONS` task" (`MaintenanceWindowStepFunctionsParameters$Input`) is handed
//!   to `StartExecution` as the execution's input and "JSON to provide to your Lambda function
//!   as input" (`MaintenanceWindowLambdaParameters$Payload`) to `Invoke` as the function's
//!   input, and each of those two surfaces takes a JSON document: text that is no document at
//!   all could never be handed over, so the registration that stated it is refused rather than
//!   stored.
//!
//! Neither refusal is a modelled error of either write, so both are stated as the service's
//! 400 `ValidationException` (`crate::scaffolded::Scaffolded::validation`), the way this
//! crate's other unmodelled refusals of a request that cannot hold together are. The JSON
//! refusal names the member and the task type it was stated for, in the PRODUCT words the
//! service states a task type in ([`task_type_words`]) rather than in the enum spelling the
//! request carries — "The Input parameter for Step Functions must be valid JSON." The
//! mismatched-block refusal states the rule in the words this service's own documentation of
//! the member states it ([`MISMATCHED_BLOCK`]), which has no variable part: it is one sentence
//! about the whole structure rather than about any one value in it.
//!
//! What is NOT refused here: a value a member's own modelled length or pattern already bounds
//! (the centralized walk has refused those before any handler runs), and a template a
//! dispatch resolves later — a pseudo parameter stands inside a JSON string
//! ([`super::maintenance_window_pseudo_parameters`]), so a template carrying one is a JSON
//! document and parses as itself.

use ::service_common::json_document::is_json_document;

use crate::ops::types::MaintenanceWindowTaskInvocationParameters;

use super::maintenance_window_dispatch::{
    TASK_TYPE_AUTOMATION, TASK_TYPE_LAMBDA, TASK_TYPE_RUN_COMMAND, TASK_TYPE_STEP_FUNCTIONS,
};

/// The member `MaintenanceWindowTaskInvocationParameters` carries a `RUN_COMMAND` task's
/// parameters in, as the model spells it.
pub const RUN_COMMAND_BLOCK: &str = "RunCommand";

/// The same for an `AUTOMATION` task.
pub const AUTOMATION_BLOCK: &str = "Automation";

/// The same for a `STEP_FUNCTIONS` task.
pub const STEP_FUNCTIONS_BLOCK: &str = "StepFunctions";

/// The same for a `LAMBDA` task.
pub const LAMBDA_BLOCK: &str = "Lambda";

/// The member of the `STEP_FUNCTIONS` block the model documents as a JSON document: "the inputs
/// for the `STEP_FUNCTIONS` task" (`MaintenanceWindowStepFunctionsParameters$Input`).
pub const STEP_FUNCTIONS_INPUT_MEMBER: &str = "Input";

/// The same member of the `LAMBDA` block: "JSON to provide to your Lambda function as input"
/// (`MaintenanceWindowLambdaParameters$Payload`).
pub const LAMBDA_PAYLOAD_MEMBER: &str = "Payload";

/// The member name of the block that MATCHES `task_type`, or `None` for a type outside the
/// modelled `MaintenanceWindowTaskType` enum (which the centralized walk has already refused).
#[must_use]
pub fn matching_block(task_type: &str) -> Option<&'static str> {
    match task_type {
        TASK_TYPE_RUN_COMMAND => Some(RUN_COMMAND_BLOCK),
        TASK_TYPE_AUTOMATION => Some(AUTOMATION_BLOCK),
        TASK_TYPE_STEP_FUNCTIONS => Some(STEP_FUNCTIONS_BLOCK),
        TASK_TYPE_LAMBDA => Some(LAMBDA_BLOCK),
        _ => None,
    }
}

/// What a refusal CALLS one of the four task types: the words the service states a task type
/// in, which are the product names its documentation uses ("the parameters for a
/// `STEP_FUNCTIONS` task type" is the Step Functions block) rather than the enum spelling the
/// request carries.
#[must_use]
pub fn task_type_words(task_type: &str) -> &str {
    match task_type {
        TASK_TYPE_RUN_COMMAND => "Run Command",
        TASK_TYPE_AUTOMATION => "Automation",
        TASK_TYPE_STEP_FUNCTIONS => "Step Functions",
        TASK_TYPE_LAMBDA => "Lambda",
        other => other,
    }
}

/// The blocks `parameters` STATES, in the order the model declares them.
#[must_use]
fn stated_blocks(parameters: &MaintenanceWindowTaskInvocationParameters) -> Vec<&'static str> {
    [
        (RUN_COMMAND_BLOCK, parameters.run_command.is_some()),
        (AUTOMATION_BLOCK, parameters.automation.is_some()),
        (STEP_FUNCTIONS_BLOCK, parameters.step_functions.is_some()),
        (LAMBDA_BLOCK, parameters.lambda.is_some()),
    ]
    .into_iter()
    .filter_map(|(block, stated)| stated.then_some(block))
    .collect()
}

/// How a write reports a stated block that is no block of the task's own type: the rule itself,
/// in the words this service's documentation of the member states it — "populate only the
/// fields that match the task type. All other fields should be empty"
/// (`RegisterTaskWithMaintenanceWindowRequest$TaskInvocationParameters`, stated again on
/// `UpdateMaintenanceWindowTaskRequest$TaskInvocationParameters`).
///
/// Fixed text with no variable part: the sentence is about the structure as a whole, so nothing
/// of the request is interpolated into it.
pub const MISMATCHED_BLOCK: &str =
    "Populate only the fields that match the task type. All other fields should be empty.";

/// How a write reports a member the model documents as a JSON document whose text is not one:
/// the member the caller stated it on, and the task type whose block that member belongs to.
#[must_use]
pub fn not_a_json_document_message(member: &str, task_type: &str) -> String {
    format!(
        "The {member} parameter for {} must be valid JSON.",
        task_type_words(task_type)
    )
}

/// Why `parameters` are parameters no `task_type` task could be registered with, or `None`
/// where they are parameters it can.
///
/// Read by every write that takes the structure — the register, whose request states the task
/// type, and the update, whose task holds it — so the two cannot disagree about what a task of
/// one type may carry.
#[must_use]
pub fn invocation_parameters_violation(
    task_type: &str,
    parameters: &MaintenanceWindowTaskInvocationParameters,
) -> Option<String> {
    let matching = matching_block(task_type)?;
    if stated_blocks(parameters)
        .into_iter()
        .any(|block| block != matching)
    {
        return Some(MISMATCHED_BLOCK.to_string());
    }

    // "The inputs for the STEP_FUNCTIONS task": the text a `StartExecution` of the state
    // machine carries as its input document. The modelled length admits a zero-length one
    // (`length 0..4096`), which states no document rather than a broken one.
    if let Some(input) = parameters
        .step_functions
        .as_ref()
        .and_then(|block| block.input.as_deref())
        .filter(|input| !input.is_empty())
    {
        if !is_json_document(input.as_bytes()) {
            return Some(not_a_json_document_message(
                STEP_FUNCTIONS_INPUT_MEMBER,
                TASK_TYPE_STEP_FUNCTIONS,
            ));
        }
    }

    // "JSON to provide to your Lambda function as input": the bytes an `Invoke` of the
    // function carries as its payload, under the same reading — the modelled length admits a
    // zero-length payload (`length 0..4096`).
    if let Some(payload) = parameters
        .lambda
        .as_ref()
        .and_then(|block| block.payload.as_deref())
        .filter(|payload| !payload.is_empty())
    {
        if !is_json_document(payload) {
            return Some(not_a_json_document_message(
                LAMBDA_PAYLOAD_MEMBER,
                TASK_TYPE_LAMBDA,
            ));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        MaintenanceWindowAutomationParameters, MaintenanceWindowLambdaParameters,
        MaintenanceWindowStepFunctionsParameters,
    };

    fn step_functions(input: Option<&str>) -> MaintenanceWindowTaskInvocationParameters {
        MaintenanceWindowTaskInvocationParameters {
            step_functions: Some(MaintenanceWindowStepFunctionsParameters {
                input: input.map(str::to_string),
                name: None,
            }),
            ..MaintenanceWindowTaskInvocationParameters::default()
        }
    }

    #[test]
    fn a_block_of_another_task_type_is_refused_whichever_type_reads_it() {
        let mut parameters = step_functions(None);
        parameters.lambda = Some(MaintenanceWindowLambdaParameters::default());
        assert_eq!(
            invocation_parameters_violation(TASK_TYPE_STEP_FUNCTIONS, &parameters),
            Some(MISMATCHED_BLOCK.to_string()),
            "a STEP_FUNCTIONS task carrying a Lambda block is refused"
        );
        assert_eq!(
            invocation_parameters_violation(TASK_TYPE_LAMBDA, &parameters),
            Some(MISMATCHED_BLOCK.to_string()),
            "the same structure read for a LAMBDA task is refused for the other block"
        );
    }

    #[test]
    fn the_block_that_matches_the_task_type_is_admitted() {
        let automation = MaintenanceWindowTaskInvocationParameters {
            automation: Some(MaintenanceWindowAutomationParameters::default()),
            ..MaintenanceWindowTaskInvocationParameters::default()
        };
        assert_eq!(
            invocation_parameters_violation(TASK_TYPE_AUTOMATION, &automation),
            None,
            "an AUTOMATION task's own block is what it may carry"
        );
        assert_eq!(
            invocation_parameters_violation(
                TASK_TYPE_RUN_COMMAND,
                &MaintenanceWindowTaskInvocationParameters::default()
            ),
            None,
            "a structure stating no block at all matches every task type"
        );
    }

    #[test]
    fn a_step_functions_input_is_held_to_being_a_json_document() {
        for document in ["{}", "{\"window\":\"{{WINDOW_ID}}\"}", "[1,2]", "null", ""] {
            assert_eq!(
                invocation_parameters_violation(TASK_TYPE_STEP_FUNCTIONS, &step_functions(Some(document))),
                None,
                "case {document:?}: a JSON document (or none at all) is admitted"
            );
        }
        for text in ["not json", "{\"open\":", "{} trailing", "'single'"] {
            assert_eq!(
                invocation_parameters_violation(TASK_TYPE_STEP_FUNCTIONS, &step_functions(Some(text))),
                Some(not_a_json_document_message(
                    STEP_FUNCTIONS_INPUT_MEMBER,
                    TASK_TYPE_STEP_FUNCTIONS
                )),
                "case {text:?}: text that is no JSON document is refused"
            );
        }
    }

    #[test]
    fn a_lambda_payload_is_held_to_the_same_reading() {
        let payload = |bytes: &str| MaintenanceWindowTaskInvocationParameters {
            lambda: Some(MaintenanceWindowLambdaParameters {
                payload: Some(bytes.as_bytes().to_vec()),
                ..MaintenanceWindowLambdaParameters::default()
            }),
            ..MaintenanceWindowTaskInvocationParameters::default()
        };
        assert_eq!(
            invocation_parameters_violation(TASK_TYPE_LAMBDA, &payload("{\"probe\":1}")),
            None,
            "a JSON payload is admitted"
        );
        assert_eq!(
            invocation_parameters_violation(TASK_TYPE_LAMBDA, &payload("probe")),
            Some(not_a_json_document_message(
                LAMBDA_PAYLOAD_MEMBER,
                TASK_TYPE_LAMBDA
            )),
            "a payload that is no JSON document is refused"
        );
    }

    #[test]
    fn each_refusal_states_the_rule_in_the_words_the_service_uses() {
        assert_eq!(
            not_a_json_document_message(STEP_FUNCTIONS_INPUT_MEMBER, TASK_TYPE_STEP_FUNCTIONS),
            "The Input parameter for Step Functions must be valid JSON.",
            "the JSON refusal names the member and the task type's product name"
        );
        assert_eq!(
            not_a_json_document_message(LAMBDA_PAYLOAD_MEMBER, TASK_TYPE_LAMBDA),
            "The Payload parameter for Lambda must be valid JSON.",
            "the same sentence for the other member the model documents as JSON"
        );
        assert_eq!(
            MISMATCHED_BLOCK,
            "Populate only the fields that match the task type. All other fields should be \
             empty.",
            "the mismatch refusal states the member's own documented rule, with no value of the \
             request in it"
        );
    }
}
