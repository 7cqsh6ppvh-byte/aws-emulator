// SPDX-License-Identifier: CC0-1.0

//! The events one HOOK INVOCATION against a resource of this stack records.
//!
//! ## The rule this module implements
//!
//! A Hook is invoked AGAINST a resource of a stack operation, and both halves of each
//! invocation are recorded on that resource's own event stream: `HOOK_IN_PROGRESS` as the
//! Hook is invoked and `HOOK_COMPLETE_SUCCEEDED` / `HOOK_COMPLETE_FAILED` / `HOOK_FAILED`
//! when it has answered. Such an event carries the Hook members `StackEvent` models
//! (`HookType`, `HookStatus`, `HookStatusReason`, `HookInvocationPoint`, `HookInvocationId`
//! and `HookFailureMode`, which is [`crate::state::provisioning::hooks::HookInvocation`]) and
//! the `ResourceStatus` the resource's own action is IN PROGRESS under, because the invocation
//! happens while that action is in flight.
//!
//! What it does NOT report is a transition: nothing about the resource changed because a Hook
//! ran, so the event owes the account's default EventBridge bus no status change
//! ([`crate::state::stack_status_events::owed_by`]) — the resource's own transitions are what
//! report what the deployment did to it.
//!
//! The invocation itself is [`crate::state::provisioning::hooks`]'s: it records each half as a
//! planned event of the deployment's walk, and the walk's own drain
//! ([`super::StoredStack::drain_resource_timeline`]) writes it here when the clock reaches it.

use super::*;

impl StoredStack {
    /// The stack OPERATION in flight, as the Hooks that judge one are handed it
    /// ([`provisioning::hooks::StackOperation`]): the action it performs on the stack, the
    /// status its own events are recorded under, and the processed template it deploys.
    ///
    /// Read by the operations that DEPLOY a template a client submitted, under the store lock,
    /// and passed into the deployment as part of the stack's provenance
    /// ([`provisioning::StackProvenance::stack_operation`]) — which is what makes a
    /// stack-target Hook run once per operation.
    ///
    /// The action follows from the status the operation put the stack in: a stack whose create
    /// is in flight is being CREATED, and every other deployment of a submitted template
    /// changes a stack that is there.
    pub fn stack_hook_operation(&self) -> provisioning::hooks::StackOperation {
        let creating = self.status == status::CREATE_IN_PROGRESS;
        provisioning::hooks::StackOperation {
            action: match creating {
                true => crate::state::hook_results::target_action::CREATE,
                false => crate::state::hook_results::target_action::UPDATE,
            }
            .to_string(),
            in_progress: self.status.clone(),
            template: self.processed_stage_body().map(str::to_string),
        }
    }

    /// Append the events the Hook invocations against this stack's OPERATION record.
    ///
    /// Such an invocation judged the operation rather than one resource of it, so its records
    /// are the STACK's own events — `LogicalResourceId` the stack's name and
    /// `PhysicalResourceId` its id, as CloudFormation reports for the stack's own resource —
    /// carrying the status the operation is IN PROGRESS under, because the invocation happens
    /// while that operation is in flight.
    ///
    /// Written by the operation that drove the deployment when it takes the lock again
    /// ([`provisioning::Materialised::stack_hooks`] carries them out of the walk), BEFORE the
    /// resource transitions beside them: the Hook ran before anything was provisioned, which is
    /// what `PRE_PROVISION` means. The status, the operation id and the client request token
    /// are the ones the stack carries while that operation is in flight — "all events
    /// triggered by a given stack operation are assigned the same client request token" — so
    /// no caller passes them a second time.
    pub fn record_stack_hook_events(
        &mut self,
        at: SystemTime,
        invocations: &[provisioning::hooks::HookInvocation],
    ) {
        if invocations.is_empty() {
            return;
        }
        let logical_resource_id = self.stack_name.clone();
        let in_progress = self.status.clone();
        let (operation_id, client_request_token) = match self.pending.as_ref() {
            Some(pending) => (
                pending.operation_id.clone(),
                pending.client_request_token.clone(),
            ),
            None => (None, self.client_request_token.clone()),
        };
        for invocation in invocations {
            self.record_hook_event(
                at,
                &logical_resource_id,
                STACK_RESOURCE_TYPE,
                &in_progress,
                // The stack's own event reports no `ResourceProperties`: the stack is not a
                // resource the template declared properties for.
                None,
                invocation.clone(),
                operation_id.clone(),
                client_request_token.clone(),
            );
        }
    }

    /// Append one event reporting a Hook invocation against the resource `logical_resource_id`
    /// names.
    ///
    /// `resource_status` is the status that resource's own action is in progress under, and
    /// `resource_properties` the declaration the Hook was asked about — the two members such
    /// an event shares with the transitions of the resource it is about. It names no physical
    /// instance: a Hook that runs before the resource is provisioned runs before anything
    /// exists under one.
    ///
    /// [`Self::record_resource_event`] is the TRANSITION writer beside this one; both go
    /// through [`Self::push_event`], so the bounds on a stack's event log live there once.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_hook_event(
        &mut self,
        at: SystemTime,
        logical_resource_id: &str,
        resource_type: &str,
        resource_status: &str,
        resource_properties: Option<String>,
        invocation: provisioning::hooks::HookInvocation,
        operation_id: Option<String>,
        client_request_token: Option<String>,
    ) {
        self.push_event(
            StoredEvent {
                event_id: new_identifier(&self.stack_id),
                stack_id: self.stack_id.clone(),
                stack_name: self.stack_name.clone(),
                operation_id,
                logical_resource_id: logical_resource_id.to_string(),
                // The Hook ran before the resource was provisioned, so there is no instance
                // to name: the member is reported, and what it reports is that nothing has
                // been created under it.
                physical_resource_id: Some(String::new()),
                resource_type: resource_type.to_string(),
                timestamp: at,
                resource_status: resource_status.to_string(),
                // The reason an event of an invocation carries is the HOOK's
                // ([`provisioning::hooks::HookInvocation::status_reason`]): what the
                // resource's own action reports is on the resource's own transitions.
                resource_status_reason: None,
                detailed_status: None,
                resource_properties,
                client_request_token,
                hook: Some(invocation),
                // An invocation, not a pre-deployment validation result
                // ([`Self::record_validation_failure`]).
                validation: None,
                failed_validation: false,
                // Filled by [`Self::push_event`], from the topics the stack carries now.
                owed_notification: None,
                // ...and nothing is owed the account's default EventBridge bus: this event
                // reports no status change ([`crate::state::stack_status_events::owed_by`]).
                owed_bus_event: false,
            },
            RecordedAt::After(at),
        );
    }
}

impl crate::state::ComAmazonawsCloudformationCloudformationState {
    /// Record the INVOCATION RESULTS of the Hooks one deployment invoked, which is what
    /// `ListHookResults` reports summaries of and `GetHookResult` answers in detail.
    ///
    /// A Hook invocation produces a record of its own beside the events it writes on the
    /// target's stream ([`crate::state::hook_results`] is what such a record carries), and it
    /// belongs to the account and Region rather than to the stack: an invocation result outlives
    /// the operation that made it. The walk that made them holds no lock, so the operation that
    /// drove it writes them here ([`provisioning::Materialised::invoked_hooks`] carries them out
    /// of the walk) through the one writer a record enters the store by
    /// ([`Self::record_hook_result`]).
    ///
    /// `stack_id` is the stack the operation deployed, which is the `HookExecutionTarget` of
    /// every one of these invocations: "the ARN of the target stack".
    pub fn record_hook_invocations(
        &mut self,
        region: &str,
        stack_id: &str,
        at: SystemTime,
        invoked: &[provisioning::hooks::HookInvocationRecord],
    ) {
        for record in invoked {
            let mut result = crate::state::hook_results::StoredHookResult::new(
                record.invocation_id.clone(),
                region,
                record.type_name.clone(),
                record.type_arn.clone(),
                crate::state::registry::AWS_PUBLISHED_VERSION_ID,
                // "CUSTOM: results from all other Hooks, including Amazon Web Services
                // published Hooks that you activate": a Hook this account activated is one of
                // those, not a Hook Amazon Web Services manages.
                crate::state::hook_results::hook_category::CUSTOM,
                record.status.clone(),
                record.target_type.clone(),
                record.target_id.clone(),
                at,
            );
            result.failure_mode = record.failure_mode.clone();
            result.hook_status_reason = record.status_reason.clone();
            result.hook_execution_target = Some(stack_id.to_string());
            result.target = Some(crate::state::hook_results::StoredHookTarget {
                target_type: record.target_type.clone(),
                target_type_name: record.target_type_name.clone(),
                target_id: record.target_id.clone(),
                action: record.action.clone(),
            });
            self.record_hook_result(result);
        }
    }
}
