// SPDX-License-Identifier: CC0-1.0

//! The event log of one system: what `ListSystemEvents` reports.
//!
//! A `SystemEvent` is an entry of the system event log, so the log is a RECORD of what has
//! been done to a system rather than anything a caller writes: every operation of this crate
//! that CHANGES a system, or one of the resources that live inside it (its user journeys),
//! or which services reference it, appends exactly one entry here, typed by what it changed.
//! Nothing else writes to it — a read of the log, or of the system, never does. It is the
//! same rule the service event log follows ([`super::service_events`]), applied to the other
//! resource whose events this model publishes a listing for.
//!
//! The entries are held inside the parent [`SystemRecord`] ([`SystemRecord::events`]), the
//! way its user journeys are: the log is the log OF that system, so deleting the system takes
//! it with the rest of the record and no read can reach the log of a system that is gone.
//! That is also why no entry is appended for the delete itself: the record the entry would
//! live in is the one being removed.
//!
//! Two `SystemEventType` values therefore stay unproduced, and are deliberately not named
//! here: `SYSTEM_DELETED`, for the reason above, and nothing else — every other value this
//! model publishes is caused by one of the mutations below.
//!
//! Every `SystemEvent` body this crate returns is projected from a record here through
//! [`SystemEventRecord::to_system_event`], so what an appender stored and what the listing
//! reports cannot drift.

use std::time::SystemTime;

use crate::ops::types::{
    EventActor, ServiceReference, StringChange, SystemCreatedMetadata, SystemEvent,
    SystemEventDetails, SystemEventMetadata, SystemPolicyAssociatedMetadata,
    SystemPolicyDisassociatedMetadata, SystemServiceAssociatedMetadata,
    SystemServiceDisassociatedMetadata, SystemUserJourneyCreatedMetadata,
    SystemUserJourneyDeletedMetadata, SystemUserJourneyUpdatedMetadata, UserJourneyChanges,
};

use super::{
    caller_actor, to_date_time, ComAmazonawsResiliencehubv2NgrhservicecoreState, ServiceRecord,
    SystemRecord, SERVICE_RESOURCE,
};

/// The ceiling on how many events one system's log keeps, so a caller repeating a mutation
/// cannot grow the process's memory without limit.
///
/// CHOSEN, not documented: the model publishes no retention for the log, so this mirrors the
/// ceiling the service log is bounded by ([`super::MAX_EVENTS_PER_SERVICE`]). Past it the log
/// keeps its most recent entries and drops the oldest, because a log is a history whose
/// newest end is the part a reader is looking for — an append always succeeds, since refusing
/// a mutation because its own log is full would refuse a call the model has no error for.
pub const MAX_EVENTS_PER_SYSTEM: usize = super::MAX_EVENTS_PER_SERVICE;

/// The `SystemEventType` values this crate records, one per kind of change its implemented
/// mutations can make. Each is a value the modelled `SystemEventType` enum publishes, so a
/// caller can filter on it with `ListSystemEvents`' `eventTypes`.
pub const SYSTEM_EVENT_CREATED: &str = "SYSTEM_CREATED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_USER_JOURNEY_CREATED: &str = "SYSTEM_USER_JOURNEY_CREATED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_USER_JOURNEY_UPDATED: &str = "SYSTEM_USER_JOURNEY_UPDATED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_USER_JOURNEY_DELETED: &str = "SYSTEM_USER_JOURNEY_DELETED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_SERVICE_ASSOCIATED: &str = "SYSTEM_SERVICE_ASSOCIATED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_SERVICE_DISASSOCIATED: &str = "SYSTEM_SERVICE_DISASSOCIATED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_POLICY_ASSOCIATED: &str = "SYSTEM_POLICY_ASSOCIATED";
/// See [`SYSTEM_EVENT_CREATED`].
pub const SYSTEM_EVENT_POLICY_DISASSOCIATED: &str = "SYSTEM_POLICY_DISASSOCIATED";

/// One entry of a system's event log, and the sole source of every `SystemEvent` body this
/// crate returns.
#[derive(Debug, Clone)]
pub struct SystemEventRecord {
    /// The minted `eventId`; unique for the life of the process.
    pub event_id: String,
    /// When the change this event records was made.
    pub timestamp: SystemTime,
    /// One of the `SystemEventType` values above.
    pub event_type: String,
    /// Who caused it — see [`caller_actor`].
    pub actor: EventActor,
    /// The event's title, description and type-specific metadata.
    pub details: SystemEventDetails,
    /// Position in the store's monotonic counter, so the log has a total order even for two
    /// events recorded in the same millisecond, and a `nextToken` can name a position in it
    /// the way every other listing in this crate does.
    pub sequence: u64,
}

impl SystemEventRecord {
    /// This record as the `SystemEvent` shape `ListSystemEvents` reports.
    ///
    /// `systemArn` is the ARN of the system whose log this entry sits in — the log is nested
    /// in that system's record, so it is passed in rather than duplicated in every entry.
    pub fn to_system_event(&self, system_arn: &str) -> SystemEvent {
        SystemEvent {
            event_id: self.event_id.clone(),
            timestamp: to_date_time(self.timestamp),
            event_type: self.event_type.clone(),
            system_arn: system_arn.to_string(),
            actor: self.actor.clone(),
            event_details: self.details.clone(),
        }
    }
}

/// One association between a service and a system, as the event recording it states the
/// change: which service, and which of the system's journeys the association names.
///
/// The service is carried rather than looked up, because a disassociation is also what a
/// DELETE of the service is — and by then the service's own record is gone, so there is
/// nothing left to resolve it from.
#[derive(Debug, Clone)]
pub struct ServiceAssociationChange {
    pub service_arn: String,
    pub service_name: String,
    /// The `userJourneyIds` of the association, which are identifiers of journeys OF this
    /// system.
    pub user_journey_ids: Vec<String>,
}

impl ServiceAssociationChange {
    /// The association a service record holds with the system `system_arn`, or `None` when
    /// that service references no such system.
    pub fn of(record: &ServiceRecord, system_arn: &str) -> Option<Self> {
        let entry = record
            .associated_systems
            .iter()
            .find(|entry| entry.system_arn == system_arn)?;
        Some(Self {
            service_arn: record.service_arn.clone(),
            service_name: record.name.clone(),
            user_journey_ids: entry.user_journey_ids.clone().unwrap_or_default(),
        })
    }

    /// EVERY association `record` holds, each paired with the ARN of the system it is with —
    /// what a merge compares against the associations it leaves behind, so the references it
    /// established and the ones it dropped can each be recorded in the right system's log.
    pub fn all_of(record: &ServiceRecord) -> Vec<(String, Self)> {
        record
            .associated_systems
            .iter()
            .filter_map(|entry| {
                Self::of(record, &entry.system_arn)
                    .map(|association| (entry.system_arn.clone(), association))
            })
            .collect()
    }
}

/// What a mutation DID to a system: one variant per `SystemEventType` the implemented
/// mutations of this crate can cause.
///
/// An appender states the change in these terms and nothing more; which event type it is, how
/// it is worded and which metadata it carries are decided HERE, so the operations that cause
/// the same kind of change cannot describe it differently. Everything a variant does not
/// carry is resolved from the store at the moment the event is recorded (a journey's name and
/// description, the services a journey is referenced by), so no appender has to look it up.
#[derive(Debug, Clone)]
pub enum SystemChange {
    /// The system was created, under `name`.
    Created { name: String },
    /// A user journey was created on the system.
    UserJourneyCreated { user_journey_id: String },
    /// A user journey of the system was updated.
    UserJourneyUpdated {
        user_journey_id: String,
        /// The journey's description as it stood BEFORE the update, which is the only part of
        /// the change the store can no longer tell: the record now holds the new value. The
        /// modelled `UserJourneyChanges` reports the description's old and new value, so the
        /// old one is read off the record by the operation that replaced it.
        description_before: Option<String>,
    },
    /// A user journey of the system was deleted.
    UserJourneyDeleted {
        user_journey_id: String,
        /// The removed journey's name: the record it would be read from is the one the delete
        /// removed.
        name: String,
    },
    /// A service became associated with the system.
    ServiceAssociated { service: ServiceAssociationChange },
    /// A service is no longer associated with the system.
    ServiceDisassociated { service: ServiceAssociationChange },
    /// A resilience policy became associated with the system, because a user journey of it
    /// now names that policy. A journey's `policyArn` is the only policy reference anything
    /// inside a system holds — the modelled `System` carries none of its own — so it is what
    /// puts a policy in reach of the system and what these two events record.
    PolicyAssociated { policy_arn: String },
    /// A resilience policy a user journey of the system named is no longer named by it.
    PolicyDisassociated { policy_arn: String },
}

impl SystemChange {
    /// The `SystemEventType` this change is recorded under.
    pub fn event_type(&self) -> &'static str {
        match self {
            Self::Created { .. } => SYSTEM_EVENT_CREATED,
            Self::UserJourneyCreated { .. } => SYSTEM_EVENT_USER_JOURNEY_CREATED,
            Self::UserJourneyUpdated { .. } => SYSTEM_EVENT_USER_JOURNEY_UPDATED,
            Self::UserJourneyDeleted { .. } => SYSTEM_EVENT_USER_JOURNEY_DELETED,
            Self::ServiceAssociated { .. } => SYSTEM_EVENT_SERVICE_ASSOCIATED,
            Self::ServiceDisassociated { .. } => SYSTEM_EVENT_SERVICE_DISASSOCIATED,
            Self::PolicyAssociated { .. } => SYSTEM_EVENT_POLICY_ASSOCIATED,
            Self::PolicyDisassociated { .. } => SYSTEM_EVENT_POLICY_DISASSOCIATED,
        }
    }
}

impl SystemRecord {
    /// This system's event log, in the order the events were recorded.
    ///
    /// Appends go on the end and nothing reorders them, so the slice is already in recording
    /// order — which is also ascending `sequence` order, the order every listing in this
    /// crate scans in and the one its page tokens name a position in.
    pub fn events_in_log_order(&self) -> &[SystemEventRecord] {
        &self.events
    }
}

impl ComAmazonawsResiliencehubv2NgrhservicecoreState {
    /// Record `change` against the system stored under `system_arn`, as of `now`.
    ///
    /// Called by every mutation AFTER it has committed its change, so the log holds an entry
    /// only for a change the store really took. An ARN naming no stored system records
    /// nothing: there is no log to append to, which is the case a mutation that REMOVED the
    /// system itself is in.
    pub fn record_system_event(
        &mut self,
        system_arn: &str,
        change: &SystemChange,
        now: SystemTime,
    ) {
        if !self.systems.contains_key(system_arn) {
            return;
        }
        let details = self.system_event_details(system_arn, change);
        let sequence = self.next_sequence();
        let Some(record) = self.systems.get_mut(system_arn) else {
            return;
        };
        record.events.push(SystemEventRecord {
            event_id: super::mint_uuid(system_arn),
            timestamp: now,
            event_type: change.event_type().to_string(),
            // A system belongs to the emulator's one account, the way every other resource
            // this crate mints does, and the emulator speaks for exactly one principal — so
            // the actor is that user, in that account.
            actor: caller_actor(::engine::emulator_account_id()),
            details,
            sequence,
        });
        // The log is bounded (see [`MAX_EVENTS_PER_SYSTEM`]): past the ceiling the oldest
        // entries go, so the log keeps the newest ones.
        if record.events.len() > MAX_EVENTS_PER_SYSTEM {
            let beyond_the_bound = record.events.len() - MAX_EVENTS_PER_SYSTEM;
            record.events.drain(..beyond_the_bound);
        }
    }

    /// The `eventDetails` of `change`: its title, its description, and the one
    /// `SystemEventMetadata` member the modelled union holds for its event type.
    ///
    /// The description is the service's own one-line statement of the change: the RESOURCE the
    /// change was made to, then the kind of resource it is, then what happened to it
    /// (`<name> system created`), with no trailing stop. The title is the same statement as a
    /// label. Every value inside them, and every member of the metadata, is read from the
    /// request that caused the change or from the store, never invented. A member the store has
    /// nothing to fill is left absent rather than filled with something nothing backs.
    fn system_event_details(&self, system_arn: &str, change: &SystemChange) -> SystemEventDetails {
        match change {
            SystemChange::Created { name } => details(
                "System created",
                format!("{name} system created"),
                SystemEventMetadata::systemCreated(SystemCreatedMetadata {}),
            ),
            SystemChange::UserJourneyCreated { user_journey_id } => {
                let name = self.user_journey_label(system_arn, user_journey_id);
                details(
                    "User journey created",
                    format!("{name} user journey created"),
                    SystemEventMetadata::systemUserJourneyCreated(
                        SystemUserJourneyCreatedMetadata {
                            user_journey_name: self
                                .user_journey_name(system_arn, user_journey_id),
                            associated_services: self
                                .services_referencing_journey(system_arn, user_journey_id),
                        },
                    ),
                )
            }
            SystemChange::UserJourneyUpdated {
                user_journey_id,
                description_before,
            } => {
                let name = self.user_journey_label(system_arn, user_journey_id);
                let description_after = self
                    .systems
                    .get(system_arn)
                    .and_then(|system| system.user_journeys.get(user_journey_id))
                    .and_then(|journey| journey.description.clone());
                details(
                    "User journey updated",
                    format!("{name} user journey updated"),
                    SystemEventMetadata::systemUserJourneyUpdated(
                        SystemUserJourneyUpdatedMetadata {
                            user_journey_name: self
                                .user_journey_name(system_arn, user_journey_id),
                            changes: Some(UserJourneyChanges {
                                // Reported only when this update really replaced the
                                // description: a member the request left alone, or restated
                                // unchanged, is not a change to report.
                                journey_description: (&description_after != description_before)
                                    .then(|| StringChange {
                                        old_value: description_before.clone(),
                                        new_value: description_after,
                                    }),
                                // Which services reference a journey is settled by those
                                // services' own `associatedSystems`, not by this request, so
                                // an update of the journey changes none of them.
                                associated_services: None,
                            }),
                        },
                    ),
                )
            }
            SystemChange::UserJourneyDeleted {
                user_journey_id,
                name,
            } => details(
                "User journey deleted",
                format!("{name} user journey deleted"),
                SystemEventMetadata::systemUserJourneyDeleted(SystemUserJourneyDeletedMetadata {
                    user_journey_name: Some(name.clone()),
                    // The services that referenced the journey as it went: their own records
                    // still name it, so this is read from the store rather than from the
                    // journey the delete removed.
                    associated_services_at_deletion: self
                        .services_referencing_journey(system_arn, user_journey_id),
                }),
            ),
            SystemChange::ServiceAssociated { service } => details(
                "Service associated",
                format!("{} service associated", service.service_name),
                SystemEventMetadata::systemServiceAssociated(SystemServiceAssociatedMetadata {
                    service_name: Some(service.service_name.clone()),
                    service_arn: Some(service.service_arn.clone()),
                    user_journeys: self.journey_names(system_arn, &service.user_journey_ids),
                }),
            ),
            SystemChange::ServiceDisassociated { service } => details(
                "Service disassociated",
                format!("{} service disassociated", service.service_name),
                SystemEventMetadata::systemServiceDisassociated(
                    SystemServiceDisassociatedMetadata {
                        service_name: Some(service.service_name.clone()),
                        service_arn: Some(service.service_arn.clone()),
                        user_journeys_affected: self
                            .journey_names(system_arn, &service.user_journey_ids),
                        // `comment` is "a comment about the disassociation"; no request
                        // carries one, so there is none to report.
                        comment: None,
                    },
                ),
            ),
            SystemChange::PolicyAssociated { policy_arn } => details(
                "Policy associated",
                format!("{} policy associated", self.policy_label(policy_arn)),
                SystemEventMetadata::systemPolicyAssociated(SystemPolicyAssociatedMetadata {
                    policy_name: self.policies.get(policy_arn).map(|p| p.name.clone()),
                    policy_arn: Some(policy_arn.clone()),
                }),
            ),
            SystemChange::PolicyDisassociated { policy_arn } => details(
                "Policy disassociated",
                format!("{} policy disassociated", self.policy_label(policy_arn)),
                SystemEventMetadata::systemPolicyDisassociated(
                    SystemPolicyDisassociatedMetadata {
                        policy_name: self.policies.get(policy_arn).map(|p| p.name.clone()),
                        policy_arn: Some(policy_arn.clone()),
                    },
                ),
            ),
        }
    }

    /// The NAME of the journey `user_journey_id` of the system `system_arn`, or `None` when
    /// the system holds no such journey.
    fn user_journey_name(&self, system_arn: &str, user_journey_id: &str) -> Option<String> {
        self.systems
            .get(system_arn)?
            .user_journeys
            .get(user_journey_id)
            .map(|journey| journey.name.clone())
    }

    /// How a description names that journey: by the name the store holds for it, falling back
    /// to its identifier when the system holds no such journey — the same reading the service
    /// log takes of a system or a policy it names.
    fn user_journey_label(&self, system_arn: &str, user_journey_id: &str) -> String {
        self.user_journey_name(system_arn, user_journey_id)
            .unwrap_or_else(|| user_journey_id.to_string())
    }

    /// The NAMES of the journeys `user_journey_ids` name, as `UserJourneyNameList` holds them
    /// ("the user journeys linking the service to the system"), or `None` when they name none
    /// the system holds.
    ///
    /// An id the system does not hold is left out rather than reported as a name it is not.
    fn journey_names(&self, system_arn: &str, user_journey_ids: &[String]) -> Option<Vec<String>> {
        let names: Vec<String> = user_journey_ids
            .iter()
            .filter_map(|id| self.user_journey_name(system_arn, id))
            .collect();
        (!names.is_empty()).then_some(names)
    }

    /// The services whose `associatedSystems` associate the system `system_arn` through the
    /// journey `user_journey_id` — what "the services associated with the user journey"
    /// reports — in creation order, or `None` when no service references it.
    ///
    /// Derived from those services' own records at the moment the event is recorded, so the
    /// list reports the associations that really stood then.
    fn services_referencing_journey(
        &self,
        system_arn: &str,
        user_journey_id: &str,
    ) -> Option<Vec<ServiceReference>> {
        let mut referencing: Vec<&ServiceRecord> = self
            .services
            .values()
            .filter(|service| {
                service.associated_systems.iter().any(|entry| {
                    entry.system_arn == system_arn
                        && entry
                            .user_journey_ids
                            .as_deref()
                            .unwrap_or_default()
                            .iter()
                            .any(|id| id == user_journey_id)
                })
            })
            .collect();
        referencing.sort_by_key(|service| service.sequence);
        let references: Vec<ServiceReference> =
            referencing.into_iter().map(service_reference).collect();
        (!references.is_empty()).then_some(references)
    }
}

/// A service as the modelled `ServiceReference` names it: "the identifier of the referenced
/// service" and its name.
///
/// The identifier is the one the service is known by — the resource segment of its ARN past
/// the `service/` qualifier, which is what [`super::mint_named_resource_id`] mints: the
/// caller's name and the minted suffix. A record whose ARN carries no such segment reports no
/// identifier rather than one pulled out of a value that does not hold it.
fn service_reference(record: &ServiceRecord) -> ServiceReference {
    ServiceReference {
        service_id: ::service_common::arn::resource_id_of_type(
            &record.service_arn,
            SERVICE_RESOURCE,
        )
        .map(str::to_string),
        service_name: Some(record.name.clone()),
    }
}

/// A `SystemEventDetails` from its three parts, so every event is assembled one way.
fn details(title: &str, description: String, metadata: SystemEventMetadata) -> SystemEventDetails {
    SystemEventDetails {
        title: title.to_string(),
        description,
        event_metadata: Some(metadata),
    }
}
