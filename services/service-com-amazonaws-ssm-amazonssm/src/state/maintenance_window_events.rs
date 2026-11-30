// SPDX-License-Identifier: CC0-1.0

//! The EventBridge events a MAINTENANCE WINDOW publishes: the window's own state changing,
//! a target's registration changing, and how far a run of the window has got.
//!
//! # The rule this module implements
//!
//! Systems Manager is an event SOURCE as well as a control plane a client reads: a write
//! that changes a maintenance window, a write that changes which targets are registered with
//! one, and each status a run of a window reaches are published onto the account's default
//! event bus ([`super::parameter_events::DEFAULT_EVENT_BUS`]) under the `source` this service
//! owns ([`super::parameter_events::EVENT_SOURCE`]), each under the `detail-type` of its own
//! kind of change ([`WINDOW_STATE_CHANGE`] and its siblings), carrying the window's ARN in
//! the envelope's `resources` and, in the `detail`, the ids of the records the change was
//! about and the `status` it reached. A rule on that bus whose `EventPattern` matches then
//! delivers the envelope to that rule's targets — which is how a window being disabled, a
//! target being deregistered or a task of a run failing starts a function or a notification
//! without the client polling for it.
//!
//! The `status` is what such a rule filters on, so it is the one a READ of the same record
//! reports: `ENABLED`/`DISABLED` for the window ([`WINDOW_STATUS_ENABLED`]),
//! `REGISTERED`/`UPDATED`/`DEREGISTERED` for a target's registration
//! ([`TARGET_STATUS_REGISTERED`] and its siblings) and the
//! `MaintenanceWindowExecutionStatus` of a run, of one of its task executions and of one
//! invocation ([`super::maintenance_window_runs`]).
//!
//! # How a change becomes an event
//!
//! Nothing here decides WHAT changed. A window's own writes publish from the record the
//! operation left behind, so a refused call publishes nothing; the three levels of a RUN are
//! carried by the clock rather than by a caller, so each status a level reaches is recorded
//! as OWED where it is reached ([`super::ComAmazonawsSsmAmazonssmState::owe_window_event`])
//! and published by whichever request next reports that surface
//! ([`super::maintenance_window_dispatch::advance_maintenance_window_dispatches`]) — the same
//! seam that performs the calls a dispatch owes, and for the same reason: the walk that
//! carries a run forward is pure computation under this store's lock, and reaching
//! EventBridge is neither.
//!
//! Publication is made with NO store lock held, through the framework's in-process callback
//! ([`::service_common::eventbridge_client`]), so this crate names no other service's crate.
//! It is best effort — an emulator with no EventBridge mounted has nowhere to publish — so a
//! failure is logged and the operation's own answer stands.

use ::std::time::SystemTime;

use super::parameter_events::{DEFAULT_EVENT_BUS, EVENT_SOURCE};

/// The `detail-type` of the event published when a maintenance window is enabled or
/// disabled.
pub const WINDOW_STATE_CHANGE: &str = "Maintenance Window State-change Notification";

/// The `detail-type` of the event published when a target's registration with a window
/// changes.
pub const TARGET_REGISTRATION: &str = "Maintenance Window Target Registration Notification";

/// The `detail-type` of the event published when a RUN of a window reaches a status.
pub const EXECUTION_STATE_CHANGE: &str = "Maintenance Window Execution State-change Notification";

/// The `detail-type` of the event published when one TASK EXECUTION of a run reaches a
/// status.
pub const TASK_EXECUTION_STATE_CHANGE: &str =
    "Maintenance Window Task Execution State-change Notification";

/// The `detail-type` of the event published when one INVOCATION of a task execution — the
/// task run against one target — reaches a status.
pub const INVOCATION_STATE_CHANGE: &str =
    "Maintenance Window Task Target Invocation State-change Notification";

/// The `status` a state-change event of an ENABLED window carries: "indicates whether the
/// maintenance window is enabled" (`UpdateMaintenanceWindowRequest$Enabled`), stated the way
/// a status is.
pub const WINDOW_STATUS_ENABLED: &str = "ENABLED";

/// The same for a window that is not enabled.
pub const WINDOW_STATUS_DISABLED: &str = "DISABLED";

/// The `status` a registration event carries for a target a register MINTED.
pub const TARGET_STATUS_REGISTERED: &str = "REGISTERED";

/// The same for a target an update rewrote.
pub const TARGET_STATUS_UPDATED: &str = "UPDATED";

/// The same for a target a deregister removed.
pub const TARGET_STATUS_DEREGISTERED: &str = "DEREGISTERED";

/// The resource portion of a maintenance window's ARN, before the window's id.
const WINDOW_ARN_RESOURCE_PREFIX: &str = "maintenancewindow/";

/// How many owed run events this store holds before the oldest are dropped.
///
/// The EMULATOR's own ceiling: a window on a short schedule reaches a status per run per
/// level, and an emulator with no EventBridge mounted drains none of them, so without a
/// ceiling the queue would grow for as long as the process runs. Past it the OLDEST owed
/// event is dropped, because what a rule has not been told yet is the most recent change.
pub const MAX_OWED_WINDOW_EVENTS: usize = 256;

/// How many entries one `PutEvents` request carries (the bound the serving service's
/// `PutEventsRequestEntryList` declares, `@length(min: 1, max: 10)`).
const MAX_PUT_EVENTS_ENTRIES: usize = 10;

/// The ARN of the maintenance window `window_id` names in `region` — what every event about
/// that window carries in the envelope's `resources`.
#[must_use]
pub fn maintenance_window_arn(region: &str, window_id: &str) -> String {
    ::engine::emulator_arn(
        super::ARN_SERVICE,
        region,
        &format!("{WINDOW_ARN_RESOURCE_PREFIX}{window_id}"),
    )
}

/// ONE change to one maintenance-window record that really happened, waiting to be
/// published.
///
/// Every field is read off the record the write left behind or the level the clock carried,
/// so the event reports what a read of the same instant reports and never a second, invented
/// copy of it.
#[derive(Debug, Clone)]
pub struct WindowEvent {
    /// The Region the window lives in, which is the Region the event is published in.
    pub region: String,
    /// Which kind of change this is — one of the `detail-type` constants above.
    pub detail_type: &'static str,
    /// The window the change was about, which the `detail` names and the envelope's
    /// `resources` carries the ARN of.
    pub window_id: String,
    /// The run of the window, for an event about a run or something it holds.
    pub window_execution_id: Option<String>,
    /// The task execution, for an event about one or about one of its invocations.
    pub task_execution_id: Option<String>,
    /// The registered target the change was about: the target a registration event is about,
    /// and the target an invocation ran against.
    pub window_target_id: Option<String>,
    /// The version the window stood at when the change was made, for an event about the
    /// WINDOW itself ([`super::maintenance_windows::MaintenanceWindowRecord::version`]).
    pub window_version: Option<i64>,
    /// The status the record reached, which is what a rule's `EventPattern` filters on.
    pub status: String,
    /// When the record this event is about STARTED, for the levels of a run that have a
    /// start instant.
    pub start_time: Option<SystemTime>,
    /// When it ENDED, for a level that has reached an outcome.
    pub end_time: Option<SystemTime>,
    /// "A user-provided value that will be included in any Amazon CloudWatch Events events
    /// that are raised while running tasks for these targets in this maintenance window"
    /// (`MaintenanceWindowTarget$OwnerInformation`) — read off the REGISTERED target, for the
    /// events raised while running a task against it.
    pub owner_information: Option<String>,
    /// WHEN the change was made — the instant the record carries, not the instant the event
    /// happened to be published.
    pub at: SystemTime,
}

impl WindowEvent {
    /// A state-change event of the window `window_id` in `region`, which now stands at
    /// `status`.
    #[must_use]
    pub fn window_state(
        region: &str,
        window_id: &str,
        version: i64,
        enabled: bool,
        at: SystemTime,
    ) -> Self {
        Self {
            region: region.to_string(),
            detail_type: WINDOW_STATE_CHANGE,
            window_id: window_id.to_string(),
            window_execution_id: None,
            task_execution_id: None,
            window_target_id: None,
            window_version: Some(version),
            status: if enabled {
                WINDOW_STATUS_ENABLED.to_string()
            } else {
                WINDOW_STATUS_DISABLED.to_string()
            },
            start_time: None,
            end_time: None,
            owner_information: None,
            at,
        }
    }

    /// A registration event of the target `window_target_id` of `window_id`, whose
    /// registration now stands at `status` ([`TARGET_STATUS_REGISTERED`] and its siblings).
    #[must_use]
    pub fn target_registration(
        region: &str,
        window_id: &str,
        window_target_id: &str,
        status: &str,
        owner_information: Option<String>,
        at: SystemTime,
    ) -> Self {
        Self {
            region: region.to_string(),
            detail_type: TARGET_REGISTRATION,
            window_id: window_id.to_string(),
            window_execution_id: None,
            task_execution_id: None,
            window_target_id: Some(window_target_id.to_string()),
            window_version: None,
            status: status.to_string(),
            start_time: None,
            end_time: None,
            owner_information,
            at,
        }
    }

    /// The event `detail` this change is reported in.
    ///
    /// Public because it IS the contract: the members a rule's `EventPattern` filters on,
    /// which is what a suite holds the published event to. A member the change carries
    /// nothing for is left OUT rather than stated empty — an event about the window itself
    /// names no run, and one about a run names no registered target unless the invocation ran
    /// against one.
    #[must_use]
    pub fn detail(&self) -> ::serde_json::Value {
        let mut detail = ::serde_json::Map::new();
        if let Some(start_time) = self.start_time {
            detail.insert(
                "start-time".to_string(),
                ::serde_json::Value::String(super::commands::iso8601(start_time)),
            );
        }
        if let Some(end_time) = self.end_time {
            detail.insert(
                "end-time".to_string(),
                ::serde_json::Value::String(super::commands::iso8601(end_time)),
            );
        }
        detail.insert(
            "window-id".to_string(),
            ::serde_json::Value::String(self.window_id.clone()),
        );
        if let Some(version) = self.window_version {
            detail.insert(
                "window-version".to_string(),
                ::serde_json::Value::String(version.to_string()),
            );
        }
        if let Some(window_execution_id) = &self.window_execution_id {
            detail.insert(
                "window-execution-id".to_string(),
                ::serde_json::Value::String(window_execution_id.clone()),
            );
        }
        if let Some(task_execution_id) = &self.task_execution_id {
            detail.insert(
                "task-execution-id".to_string(),
                ::serde_json::Value::String(task_execution_id.clone()),
            );
        }
        if let Some(window_target_id) = &self.window_target_id {
            detail.insert(
                "window-target-id".to_string(),
                ::serde_json::Value::String(window_target_id.clone()),
            );
        }
        if let Some(owner_information) = &self.owner_information {
            detail.insert(
                "owner-information".to_string(),
                ::serde_json::Value::String(owner_information.clone()),
            );
        }
        detail.insert(
            "status".to_string(),
            ::serde_json::Value::String(self.status.clone()),
        );
        ::serde_json::Value::Object(detail)
    }
}

/// Publish `events` onto the account's default EventBridge bus.
///
/// Called with NO store lock held, after the change each event reports was recorded: a
/// publication reaches EventBridge's own handler, which matches the event against the
/// account's rules and delivers it to their targets — and a target may call back into this
/// service, so holding this store's lock across it would deadlock the very call the event set
/// off.
pub async fn publish(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    events: &[WindowEvent],
) {
    if events.is_empty() {
        return;
    }
    let client = ::service_common::eventbridge_client::eventbridge_client(callback, region);
    for window in events.chunks(MAX_PUT_EVENTS_ENTRIES) {
        let mut request = client.put_events();
        for event in window {
            let entry = ::aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                .event_bus_name(DEFAULT_EVENT_BUS)
                .source(EVENT_SOURCE)
                .detail_type(event.detail_type)
                // "The time stamp of the event, per RFC3339. If no time stamp is provided,
                // the time stamp of the PutEvents call is used"
                // (`PutEventsRequestEntry$Time`): the instant the change was made.
                .time(::aws_sdk_eventbridge::primitives::DateTime::from(event.at))
                // "The Amazon Resource Names (ARNs) that identify the resources that are
                // involved in the event" — the window every one of these changes was made to.
                .resources(maintenance_window_arn(region, &event.window_id))
                .detail(event.detail().to_string())
                .build();
            request = request.entries(entry);
        }
        if let Err(error) = request.send().await {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a maintenance window change could not be published to EventBridge"
            );
        }
    }
}

impl super::ComAmazonawsSsmAmazonssmState {
    /// Record that `event` is OWED: a status one level of a run reached, to be published by
    /// whichever request next reports that surface.
    ///
    /// Bounded by [`MAX_OWED_WINDOW_EVENTS`]: past it the oldest owed event is dropped, so
    /// this store is bounded however long a window keeps opening runs with nothing draining
    /// the queue.
    pub fn owe_window_event(&mut self, event: WindowEvent) {
        self.owed_window_events.push(event);
        while self.owed_window_events.len() > MAX_OWED_WINDOW_EVENTS {
            self.owed_window_events.remove(0);
        }
    }

    /// Take every owed event of `region`, leaving the others owed.
    ///
    /// Taken rather than copied: an event this hands back is published by the caller, and one
    /// published twice would reach a rule's targets twice.
    pub fn take_owed_window_events(&mut self, region: &str) -> Vec<WindowEvent> {
        let mut taken = Vec::new();
        let mut kept = Vec::new();
        for event in self.owed_window_events.drain(..) {
            if event.region == region {
                taken.push(event);
            } else {
                kept.push(event);
            }
        }
        self.owed_window_events = kept;
        taken
    }
}
