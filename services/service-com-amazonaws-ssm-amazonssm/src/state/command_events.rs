// SPDX-License-Identifier: CC0-1.0

//! The EventBridge events RUN COMMAND publishes when a command, or one node's invocation of
//! it, reaches a new status.
//!
//! # The rule this module implements
//!
//! Systems Manager is an event SOURCE as well as a control plane a client reads: every
//! status a sent command and each of its invocations REACHES is published onto the account's
//! default event bus ([`super::parameter_events::DEFAULT_EVENT_BUS`]) under the `source` this
//! service owns ([`super::parameter_events::EVENT_SOURCE`]), the command's own change under
//! [`COMMAND_STATUS_CHANGE`] and one node's under [`COMMAND_INVOCATION_STATUS_CHANGE`],
//! carrying the nodes the command was sent to in the envelope's `resources` and, in the
//! `detail`, the command the change is about and the `status` it reached. A rule on that bus
//! whose `EventPattern` matches then delivers the envelope to that rule's targets — which is
//! how a command finishing starts a function or a notification without the client polling for
//! it.
//!
//! What is published is a CHANGE: the status a record was minted with is what it already
//! reported to the caller that minted it, so the first event about a command is the first
//! status it MOVED to ([`super::commands::CommandRecord::published_status`] is what each
//! record last published). Every later move publishes one more, so a client reading the
//! events sees the same sequence of statuses a client polling the command would.
//!
//! # How a transition becomes an event
//!
//! Nothing here decides what a command reached. The moves are carried by the CLOCK rather
//! than by a caller — an invocation finishes at the instant the send fixed, whether or not
//! anybody calls ([`super::commands::CommandRecord::materialize_due`]) — so the status each
//! record stands at is compared with the one it last published
//! ([`take_command_status_changes`]) and the difference is what is published. A record whose
//! status has not moved publishes nothing, so no caller can make one transition reach a
//! rule's targets twice.
//!
//! Publication is made with NO store lock held, through the framework's in-process callback
//! ([`::service_common::eventbridge_client`]), so this crate names no other service's crate.
//! It is best effort — an emulator with no EventBridge mounted has nowhere to publish — so a
//! failure is logged and the operation's own answer stands.

use ::std::collections::BTreeMap;
use ::std::sync::Arc;
use ::std::time::SystemTime;

use super::parameter_events::{DEFAULT_EVENT_BUS, EVENT_SOURCE};
use super::ComAmazonawsSsmAmazonssmState;

/// The `detail-type` of the event published when a COMMAND reaches a new status.
pub const COMMAND_STATUS_CHANGE: &str = "EC2 Command Status-change Notification";

/// The `detail-type` of the event published when ONE NODE's invocation of a command reaches
/// a new status.
pub const COMMAND_INVOCATION_STATUS_CHANGE: &str =
    "EC2 Command Invocation Status-change Notification";

/// How many entries one `PutEvents` request carries (the bound the serving service's
/// `PutEventsRequestEntryList` declares, `@length(min: 1, max: 10)`).
const MAX_PUT_EVENTS_ENTRIES: usize = 10;

/// ONE status a command or an invocation of it really reached, waiting to be published.
///
/// Every field is read off the record the clock carried, so the event reports what a read of
/// the same instant reports and never a second, invented copy of it.
#[derive(Debug, Clone)]
pub struct CommandEvent {
    /// The Region the command was sent to, which is the Region the event is published in.
    pub region: String,
    /// Which kind of change this is — [`COMMAND_STATUS_CHANGE`] or
    /// [`COMMAND_INVOCATION_STATUS_CHANGE`].
    pub detail_type: &'static str,
    /// The command the change is about (`Command$CommandId`).
    pub command_id: String,
    /// The document that command runs, by the name it is held under
    /// (`Command$DocumentName`).
    pub document_name: String,
    /// The node whose invocation reached the status, for an invocation event; `None` for the
    /// command's own change, which is about every node it was sent to.
    pub instance_id: Option<String>,
    /// The nodes the envelope's `resources` names: the one node of an invocation event, and
    /// every node the command created an invocation for otherwise.
    pub instance_ids: Vec<String>,
    /// When the command was requested (`Command$RequestedDateTime`).
    pub requested_at: SystemTime,
    /// When the command expires (`Command$ExpiresAfter`), which the command's own event
    /// carries and an invocation's does not.
    pub expires_after: Option<SystemTime>,
    /// The parameter values the send supplied, which the command's own event carries.
    pub parameters: BTreeMap<String, Vec<String>>,
    /// The status the record reached, which is what a rule's `EventPattern` filters on.
    pub status: String,
    /// WHEN the record reached it — the instant the change was made, not the instant the
    /// event happened to be published.
    pub at: SystemTime,
}

impl CommandEvent {
    /// The event `detail` this change is reported in.
    ///
    /// Public because it IS the contract: the members a rule's `EventPattern` filters on,
    /// which is what a suite holds the published event to. The command's own change reports
    /// the whole request — when it expires and the parameter values it ran with — while an
    /// invocation's reports the node it ran on instead, because that is the one thing about
    /// it that the command's event cannot say.
    #[must_use]
    pub fn detail(&self) -> ::serde_json::Value {
        let mut detail = ::serde_json::Map::new();
        detail.insert(
            "command-id".to_string(),
            ::serde_json::Value::String(self.command_id.clone()),
        );
        detail.insert(
            "document-name".to_string(),
            ::serde_json::Value::String(self.document_name.clone()),
        );
        if let Some(instance_id) = &self.instance_id {
            detail.insert(
                "instance-id".to_string(),
                ::serde_json::Value::String(instance_id.clone()),
            );
        }
        if let Some(expires_after) = self.expires_after {
            detail.insert(
                "expire-after".to_string(),
                ::serde_json::Value::String(super::commands::iso8601(expires_after)),
            );
            // The parameter values travel with the rest of the request as the JSON TEXT of
            // the document the send ran with — each name against the list of values it
            // carried, the shape `Command$Parameters` holds them in — rather than as a
            // nested object of the detail: a consumer reads the member as the one string it
            // is and parses it where it needs the values.
            detail.insert(
                "parameters".to_string(),
                ::serde_json::Value::String(
                    ::serde_json::Value::Object(
                        self.parameters
                            .iter()
                            .map(|(name, values)| {
                                (
                                    name.clone(),
                                    ::serde_json::Value::Array(
                                        values
                                            .iter()
                                            .map(|value| {
                                                ::serde_json::Value::String(value.clone())
                                            })
                                            .collect(),
                                    ),
                                )
                            })
                            .collect(),
                    )
                    .to_string(),
                ),
            );
        }
        detail.insert(
            "requested-date-time".to_string(),
            ::serde_json::Value::String(super::commands::iso8601(self.requested_at)),
        );
        detail.insert(
            "status".to_string(),
            ::serde_json::Value::String(self.status.clone()),
        );
        ::serde_json::Value::Object(detail)
    }
}

/// Publish `events` onto the account's default EventBridge bus.
///
/// Called with NO store lock held, after the transition each event reports was recorded: a
/// publication reaches EventBridge's own handler, which matches the event against the
/// account's rules and delivers it to their targets — and a target may call back into this
/// service, so holding this store's lock across it would deadlock the very call the event set
/// off.
pub async fn publish(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    events: &[CommandEvent],
) {
    if events.is_empty() {
        return;
    }
    let client = ::service_common::eventbridge_client::eventbridge_client(callback, region);
    for window in events.chunks(MAX_PUT_EVENTS_ENTRIES) {
        let mut request = client.put_events();
        for event in window {
            let mut entry = ::aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                .event_bus_name(DEFAULT_EVENT_BUS)
                .source(EVENT_SOURCE)
                .detail_type(event.detail_type)
                // "The time stamp of the event, per RFC3339. If no time stamp is provided,
                // the time stamp of the PutEvents call is used"
                // (`PutEventsRequestEntry$Time`): the instant the change was made.
                .time(::aws_sdk_eventbridge::primitives::DateTime::from(event.at))
                .detail(event.detail().to_string());
            // "The Amazon Resource Names (ARNs) that identify the resources that are involved
            // in the event" — the managed nodes the command was sent to, each named by the
            // EC2 instance ARN every resource-level decision about that node is made against
            // ([`super::identity_authorization::instance_resource`]).
            for instance_id in &event.instance_ids {
                entry = entry.resources(super::identity_authorization::instance_resource(
                    region,
                    instance_id,
                ));
            }
            request = request.entries(entry.build());
        }
        if let Err(error) = request.send().await {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a Run Command status change could not be published to EventBridge"
            );
        }
    }
}

/// Materialise what the clock owes `region`'s commands and publish every status change that
/// materialisation — or an earlier one nothing has published yet — left behind.
///
/// The seam every operation that REPORTS a command reaches: the moves are owed to the clock,
/// so the request that next reports the surface is what carries them, and the events they
/// produce leave from the same call. Takes the store's guard only to read and write this
/// store, and publishes with none held.
pub async fn publish_due_command_events<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    let changes = {
        let mut store = state.lock();
        store.materialize_due(SystemTime::now());
        store.take_command_status_changes(region)
    };
    publish(callback, region, &changes).await;
}

impl ComAmazonawsSsmAmazonssmState {
    /// Every status change `region`'s commands and their invocations have reached since this
    /// was last asked, with each record's published status brought up to what it now stands
    /// at.
    ///
    /// Taken rather than copied: an event this hands back is published by the caller, and one
    /// published twice would reach a rule's targets twice. The invocation's change is reported
    /// BEFORE the command's own, because a command reaches a status by its invocations
    /// reaching theirs.
    pub fn take_command_status_changes(&mut self, region: &str) -> Vec<CommandEvent> {
        let at = SystemTime::now();
        let mut changes: Vec<CommandEvent> = Vec::new();
        for ((held_region, command_id), command) in &mut self.commands {
            if held_region != region {
                continue;
            }
            let nodes: Vec<String> = command.invocations.keys().cloned().collect();
            for (instance_id, invocation) in &mut command.invocations {
                if invocation.published_status == invocation.status {
                    continue;
                }
                invocation.published_status = invocation.status.clone();
                changes.push(CommandEvent {
                    region: region.to_string(),
                    detail_type: COMMAND_INVOCATION_STATUS_CHANGE,
                    command_id: command_id.clone(),
                    document_name: command.document_name.clone(),
                    instance_id: Some(instance_id.clone()),
                    instance_ids: vec![instance_id.clone()],
                    requested_at: command.requested_at,
                    expires_after: None,
                    parameters: BTreeMap::new(),
                    status: invocation.status.clone(),
                    at,
                });
            }
            if command.published_status == command.status {
                continue;
            }
            command.published_status = command.status.clone();
            changes.push(CommandEvent {
                region: region.to_string(),
                detail_type: COMMAND_STATUS_CHANGE,
                command_id: command_id.clone(),
                document_name: command.document_name.clone(),
                instance_id: None,
                instance_ids: nodes,
                requested_at: command.requested_at,
                expires_after: Some(command.expires_after()),
                parameters: command.parameters.clone(),
                status: command.status.clone(),
                at,
            });
        }
        changes
    }
}
