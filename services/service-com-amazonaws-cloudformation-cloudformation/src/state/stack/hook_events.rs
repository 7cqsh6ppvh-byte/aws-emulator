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
