// SPDX-License-Identifier: CC0-1.0

//! The ONE property an `aws:assertAwsResourceProperty` step asserts, and the one an
//! `aws:waitForAwsResourceProperty` step waits for.
//!
//! Both actions do the same reading: the step names a service and an API in its own inputs
//! (`Service`, `Api`), carries that API's parameters beside them, and names ONE place in the
//! answer (`PropertySelector`) and the values it accepts there (`DesiredValues`). The call
//! is the one the step named, dispatched through the same in-process seam an
//! `aws:executeAwsApi` step's call goes through ([`super::aws_api_step`]) and signed as the
//! role the automation runs as, so the property read is a property of state this emulator
//! really holds.
//!
//! What the two differ in is what a value OUTSIDE `DesiredValues` means:
//!
//! * `aws:assertAwsResourceProperty` "determines whether a specific resource is in the state
//!   you specify", so one reading decides the step: the step succeeds when the value held is
//!   among the desired ones and FAILS when it is not;
//! * `aws:waitForAwsResourceProperty` "enables your automation to wait for a specific
//!   resource state or event state before continuing", so a value outside them decides
//!   nothing: the step stays parked and the next call reads the property again, until it is
//!   at a desired value or the step outlives its own `timeoutSeconds`
//!   (`super::super::AutomationExecutionRecord::time_out_step`).
//!
//! Nothing here is synthesised: a step reports what the called service answered, a refusal of
//! that call is reported as the refusal it is, and a wait that has not been satisfied reports
//! no outcome at all.

use ::serde_json::{Map, Value};

use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::aws_api::{
    Answer, AwsAccess,
};

use super::super::runbook::{listed, rendered};
use super::aws_api_step::{client_error, not_made, API_INPUT, SERVICE_INPUT};
use super::{selectors, text_input, ActionOutcome, ClaimedAction, ACTION_CEILING};

/// The step input naming the place in the API's answer the property is read from: "The
/// response object path to the property" (`aws:assertAwsResourceProperty` inputs).
pub const PROPERTY_SELECTOR_INPUT: &str = "PropertySelector";

/// The step input naming the values the property is accepted at: "The expected values of the
/// property" (same inputs).
pub const DESIRED_VALUES_INPUT: &str = "DesiredValues";

/// The step inputs that are the ACTION's own rather than the called API's, so they are not
/// sent as parameters of the call.
const ACTION_INPUTS: &[&str] = &[
    SERVICE_INPUT,
    API_INPUT,
    PROPERTY_SELECTOR_INPUT,
    DESIRED_VALUES_INPUT,
];

/// Read the property the step names and answer what the step came to.
///
/// `waiting` is the `aws:waitForAwsResourceProperty` reading: a property that is not at a
/// desired value yet leaves the step owed another read rather than failing it.
pub async fn run(
    claimed: &ClaimedAction,
    access: Option<&AwsAccess>,
    waiting: bool,
) -> ActionOutcome {
    let Some(service) = text_input(&claimed.inputs, SERVICE_INPUT) else {
        return missing(SERVICE_INPUT, claimed);
    };
    let Some(api) = text_input(&claimed.inputs, API_INPUT) else {
        return missing(API_INPUT, claimed);
    };
    let Some(selector) = text_input(&claimed.inputs, PROPERTY_SELECTOR_INPUT) else {
        return missing(PROPERTY_SELECTOR_INPUT, claimed);
    };
    let desired = claimed
        .inputs
        .get(DESIRED_VALUES_INPUT)
        .map(listed)
        .unwrap_or_default();
    if desired.is_empty() {
        return missing(DESIRED_VALUES_INPUT, claimed);
    }
    let Some(access) = access else {
        return ActionOutcome::Failed(format!(
            "The {} action of step {} could not reach {service}:{api}: this emulator has no \
             in-process seam to dispatch the call on",
            claimed.action, claimed.step_name
        ));
    };
    // Everything the step declared besides the action's own inputs IS the API's own input
    // document, exactly as it is for the step that calls one API.
    let mut parameters = Map::new();
    for (member, value) in &claimed.inputs {
        if !ACTION_INPUTS.contains(&member.as_str()) {
            parameters.insert(member.clone(), value.clone());
        }
    }
    let body = Value::Object(parameters).to_string();
    let within_span = super::within(claimed, ACTION_CEILING);
    match access
        .call_within(&service, &api, &claimed.region, &body, within_span)
        .await
    {
        Ok(answer) if (200..300).contains(&answer.status) => {
            read(claimed, &answer, &selector, &desired, waiting)
        }
        Ok(answer) => ActionOutcome::Verification(client_error(&api, &answer)),
        // A read that did not finish inside the step's own window established nothing about
        // the property: the step stays parked and the window is what ends it.
        Err(_) if super::window_closed(claimed) => ActionOutcome::NotRun(format!(
            "the {} action of step {} did not finish inside the window its timeoutSeconds gave \
             it",
            claimed.action, claimed.step_name
        )),
        Err(refusal) => ActionOutcome::Failed(format!(
            "The {} action of step {} could not call {service}:{api}: {}",
            claimed.action,
            claimed.step_name,
            not_made(&refusal, within_span)
        )),
    }
}

/// What the property the step named reads as in the document the service answered.
fn read(
    claimed: &ClaimedAction,
    answer: &Answer,
    selector: &str,
    desired: &[String],
    waiting: bool,
) -> ActionOutcome {
    let document: Value = ::serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    let held = ::service_common::json_reference_path::select(selector, &document);
    let Some(held) = held else {
        // The answer holds no value at the selector at all. A wait is waiting for one, so it
        // is owed another read; an assertion has read the resource and the property it
        // asserts is not there.
        let why = format!(
            "The {PROPERTY_SELECTOR_INPUT} {selector} of step {} names no value in the answer \
             of the API it called",
            claimed.step_name
        );
        return if waiting {
            ActionOutcome::NotRun(why)
        } else {
            ActionOutcome::Failed(why)
        };
    };
    let values = values_held(held);
    if values
        .iter()
        .any(|value| desired.iter().any(|wanted| wanted == value))
    {
        return selected(claimed, &document);
    }
    let why = property_mismatch_message(&values, desired);
    if waiting {
        ActionOutcome::NotRun(why)
    } else {
        ActionOutcome::Verification(why)
    }
}

/// The step's own declared outputs, selected out of the document the service answered: a
/// property step reads one property, and a step that also DECLARES outputs reports them from
/// the same answer, exactly as the step that calls one API does.
fn selected(claimed: &ClaimedAction, document: &Value) -> ActionOutcome {
    if claimed.outputs.is_empty() {
        return ActionOutcome::Succeeded(::std::collections::BTreeMap::new());
    }
    match selectors::selected(document, &claimed.outputs) {
        Ok(selected) => ActionOutcome::Succeeded(selected),
        Err(why) => ActionOutcome::Failed(why),
    }
}

/// The values the property HOLDS, as the desired ones are compared against: one value for a
/// property that is one, and every element of a property that is a list, so a step asserting
/// a list-valued property is satisfied by a desired value the list carries.
///
/// Each is read the way the walk reads a value ([`rendered`]), so a property and a desired
/// value the runbook declares are compared as the same text.
fn values_held(held: &Value) -> Vec<String> {
    match held {
        Value::Array(items) => items.iter().map(rendered).collect(),
        other => vec![rendered(other)],
    }
}

/// How Systems Manager states that the property a step read is not at a value the step
/// accepts.
///
/// The value the property HOLDS and the values the step DECLARED are the variable parts —
/// the first from the called service's answer, the second from the runbook — and each is
/// quoted; the desired ones are listed in brackets, the way the service lists them. The rest
/// is fixed text, and the sentence this produces is what a step's own failure message wraps
/// (`super::super::step_action_failure_message`).
fn property_mismatch_message(held: &[String], desired: &[String]) -> String {
    format!(
        "Property value '{}' from the API output is not in the desired values. Desired values: \
         [{}].",
        held.join(", "),
        desired
            .iter()
            .map(|wanted| format!("'{wanted}'"))
            .collect::<Vec<String>>()
            .join(", ")
    )
}

/// The step's failure for a step that named none of the inputs the action needs.
fn missing(member: &str, claimed: &ClaimedAction) -> ActionOutcome {
    ActionOutcome::Failed(format!(
        "The {} action of step {} declares no {member}",
        claimed.action, claimed.step_name
    ))
}
