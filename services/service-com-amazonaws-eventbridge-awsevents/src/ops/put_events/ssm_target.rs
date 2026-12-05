// SPDX-License-Identifier: CC0-1.0

//! The two AWS Systems Manager targets a rule delivers to, and the call each delivery makes.
//!
//! Systems Manager is the one service EventBridge addresses TWO kinds of resource of, and the
//! two are invoked by different API calls — "to invoke a command on multiple EC2 instances
//! with one rule, you can use the `RunCommandParameters` field" (`PutTargets`), while a
//! runbook target starts an Automation execution of it — so the resource type of the target's
//! ARN is what says which call a handover makes:
//!
//! * `document/<name>` is a COMMAND document: the delivery sends that command to the nodes the
//!   target's `RunCommandParameters` describe (`ssm:SendCommand`), which is the one member
//!   `PutTargets` requires of such a target ("contains the criteria (either `InstanceIds` or a
//!   tag) used to specify which EC2 instances are to be sent the command");
//! * `automation-definition/<name>` — optionally with the `:<version>` an automation
//!   definition's ARN carries — is a RUNBOOK: the delivery starts one execution of it
//!   (`ssm:StartAutomationExecution`).
//!
//! WHAT the command or the execution runs with is what the TARGET receives: a target that
//! reshapes the event ("Input: valid JSON text passed to the target", an `InputPath` or an
//! `InputTransformer`) is how a client states the document's parameters, and both calls take
//! them in the one shape Systems Manager states a document's parameters in — a mapping of a
//! parameter's name to the list of values it runs with. A body that is not such a mapping
//! states no parameter: the event envelope is an event, not a parameter document, so such a
//! delivery runs the document with the defaults the document itself declares and the document
//! decides whether that is enough.
//!
//! Split out of the parent for length, the way the ECS task target is: it is a self-contained
//! concern, and nothing of the dispatch passes depends on how it makes its call.

use ::std::collections::HashMap;

use super::*;

/// The ARN namespace of AWS Systems Manager, whose documents a rule runs.
pub(super) const SSM_ARN_NAMESPACE: &str = "ssm";

/// The resource type a Systems Manager COMMAND document's ARN names.
pub(super) const DOCUMENT_RESOURCE_TYPE: &str = "document";

/// The resource type a Systems Manager AUTOMATION DEFINITION's ARN names.
pub(super) const AUTOMATION_DEFINITION_RESOURCE_TYPE: &str = "automation-definition";

/// The action a Run Command document target's delivery performs, which the target's role has
/// to be allowed to do ("Actions defined by AWS Systems Manager", IAM Service Authorization
/// Reference).
pub(super) const SEND_COMMAND_ACTION: &str = "ssm:SendCommand";

/// The action an automation-definition target's delivery performs.
pub(super) const START_AUTOMATION_EXECUTION_ACTION: &str = "ssm:StartAutomationExecution";

/// The name of the document the ARN `arn` names, when it names one of `resource_type` — and
/// the version named after it, for the `<name>:<version>` form an automation definition's ARN
/// carries.
///
/// `None` when the ARN names another resource type or carries no name at all: a target naming
/// no document addresses nothing this service could run.
pub(super) fn named_document<'a>(
    arn: &'a str,
    resource_type: &str,
) -> Option<(&'a str, Option<&'a str>)> {
    let named = ::service_common::arn::resource_id_of_type(arn, resource_type)?;
    // A document name carries no separator of its own, so a resource field with a further
    // `/` in it addresses something else; the `:` is the version separator.
    if named.is_empty() || named.contains('/') {
        return None;
    }
    let (name, version) = match named.split_once(':') {
        Some((name, version)) => (name, Some(version)),
        None => (named, None),
    };
    (!name.is_empty() && version.is_none_or(|version| !version.is_empty()))
        .then_some((name, version))
}

/// Send the command this handover's target names to the nodes its `RunCommandParameters`
/// describe, and answer what came of it.
pub(super) async fn send_command(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    region: &str,
    handover: &Handover<'_>,
    body: &str,
) -> crate::state::InvocationOutcome {
    let target = handover.target;
    let Some((_, version)) = named_document(&target.arn, DOCUMENT_RESOURCE_TYPE) else {
        return crate::state::InvocationOutcome::NotAttempted(
            "the target ARN names no command document".to_string(),
        );
    };
    // `RunCommandParameters` is what `PutTargets` requires of such a target, so a target
    // reaching this without one names no node to send to.
    let Some(criteria) = target.run_command_targets.as_ref() else {
        return crate::state::InvocationOutcome::NotAttempted(
            "the target carries no RunCommandParameters, so it names no node to send the \
             command to"
                .to_string(),
        );
    };
    // The document is named by the ARN the TARGET carries, which is the spelling
    // `SendCommandRequest$DocumentName` takes for a document named by its ARN — so the
    // command a client reads back names the document the target does. The one exception is a
    // target whose ARN pins a VERSION after the document: the version travels in its own
    // member, so the ARN is split for that form.
    let (document, version) = match version {
        None => (target.arn.clone(), None),
        Some(version) => (
            target.arn.trim_end_matches(&format!(":{version}")).to_string(),
            Some(version.to_string()),
        ),
    };
    let mut request = clients
        .ssm(callback, region)
        .send_command()
        .document_name(document)
        .set_document_version(version)
        // "A user-defined string. Any string is interpreted as a comment"
        // (`SendCommandRequest$Comment`): the rule that sent the command, which is what tells
        // a client reading the command history which rule's firing sent it.
        .comment(sent_by(handover.rule))
        .set_parameters(document_parameters(target, body));
    for criterion in criteria {
        let built = ::aws_sdk_ssm::types::Target::builder()
            .key(&criterion.key)
            .set_values(Some(criterion.values.clone()))
            .build();
        request = request.targets(built);
    }
    outcome(request.send().await)
}

/// Start one execution of the runbook this handover's target names, and answer what came of
/// it.
pub(super) async fn start_automation_execution(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    region: &str,
    handover: &Handover<'_>,
    body: &str,
) -> crate::state::InvocationOutcome {
    let target = handover.target;
    let named = named_document(&target.arn, AUTOMATION_DEFINITION_RESOURCE_TYPE);
    let Some((name, version)) = named else {
        return crate::state::InvocationOutcome::NotAttempted(
            "the target ARN names no automation definition".to_string(),
        );
    };
    outcome(
        clients
            .ssm(callback, region)
            .start_automation_execution()
            .document_name(name)
            .set_document_version(version.map(str::to_string))
            .set_parameters(document_parameters(target, body))
            // "A unique identifier you provide to ensure idempotency of the request"
            // (`StartAutomationExecutionRequest$ClientToken`): the id of the EVENT this
            // execution was started for, so one event delivered twice starts one execution
            // rather than two — the rule the pipeline target's delivery follows, in the
            // member this service takes it in.
            .client_token(handover.event_id)
            .send()
            .await,
    )
}

/// The document parameters this delivery runs with: what the TARGET receives, when that is a
/// mapping of a parameter's name to the list of values it runs with, and `None` otherwise.
///
/// A target that reshapes the event is how a client states those parameters ("Input: valid
/// JSON text passed to the target. In this case, nothing from the event itself is passed to
/// the target"), and `Parameters` is modelled as a map of a name to a list of values in both
/// calls — so a body of that shape IS the parameter document and anything else states no
/// parameter. The event envelope is of the second kind: it is an event rather than a parameter
/// document, so such a delivery runs the document with the defaults the document declares
/// rather than with members the document never named.
fn document_parameters(
    target: &CompiledTarget,
    body: &str,
) -> Option<HashMap<String, Vec<String>>> {
    // Read only for a target that asked for something other than the event as published: the
    // envelope is never a parameter document, so nothing is parsed for one that did not.
    if !target.reshapes() {
        return None;
    }
    let document = crate::state::parse_delivered_event(body)?;
    let stated = document.as_object()?;
    let mut parameters: HashMap<String, Vec<String>> = HashMap::new();
    for (name, values) in stated {
        let values = values.as_array()?;
        let mut stated_values: Vec<String> = Vec::with_capacity(values.len());
        for value in values {
            stated_values.push(value.as_str()?.to_string());
        }
        parameters.insert(name.clone(), stated_values);
    }
    (!parameters.is_empty()).then_some(parameters)
}

/// What the comment of a command one rule's firing sent carries: the rule that sent it.
fn sent_by(rule: &str) -> String {
    format!("Sent by the EventBridge rule {rule}")
}
