// SPDX-License-Identifier: CC0-1.0

//! The task contacts `StartTaskContact` starts, and the one reader of a contact of an
//! instance whatever started it.
//!
//! A task has no data plane of its own: everything a started task reports is control-plane
//! state of the instance that holds it — the name and description an agent is shown, the
//! references and attachments the request carried, the attributes it was started with, the
//! chain it is linked into and the instant it is scheduled to run. It therefore lives in
//! [`super::InstanceRecord::task_contacts`] beside the instance's other resources, so
//! deleting the instance drops its tasks with it, and a contact read reports it from that
//! record ([`TaskContactRecord::to_contact`]).
//!
//! A contact read addresses a contact of the instance without saying which kind of start
//! recorded it, so [`super::InstanceRecord::contact_detail`] is the ONE lookup over every
//! contact the instance holds; a reader that went to one map would answer "no such contact"
//! for a contact the instance does hold.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use super::{ContactStop, InstanceRecord};
use crate::ops::types::{Contact, Reference, SegmentAttributeValue, TaskAttachment};

/// `Channel$TASK`, from the model's own enum (`VOICE`, `CHAT`, `TASK`, `EMAIL`): how a task
/// contact reached the contact center, which is what a contact read reports for every task
/// this service records.
pub const TASK_CHANNEL: &str = "TASK";

/// `ContactInitiationMethod$API`, the method every task recorded here carries: the contact
/// was initiated by a call to `StartTaskContact`, and `API` is the member of that enum the
/// model's own `Contact$InitiationTimestamp` documentation describes a contact that arrived
/// as a request under — "For `API`, this is when the request arrived".
pub const TASK_CONTACT_INITIATION_METHOD: &str = "API";

/// How many task contacts may share one `PreviousContactId`, from
/// `StartTaskContactRequest$PreviousContactId`: "There can be a maximum of 12 linked task
/// contacts in a chain."
///
/// The operation's own documentation states the refusal too — "A
/// ServiceQuotaExceededException occurs when … there are already 12 tasks referencing the
/// same PreviousContactId."
pub const MAX_LINKED_TASK_CONTACTS: usize = 12;

/// How far ahead a task may be scheduled, from `StartTaskContactRequest$ScheduledTime`:
/// "The scheduled time cannot be in the past. It must be within up to 6 days in future."
pub const TASK_SCHEDULE_HORIZON: Duration = Duration::from_secs(6 * 24 * 60 * 60);

/// The `ReferenceType` members a task may carry at creation, from
/// `StartTaskContactRequest$References`: "Tasks can have the following reference types at
/// the time of creation: URL | NUMBER | STRING | DATE | EMAIL. ATTACHMENT is not a
/// supported reference type during task creation."
pub const TASK_REFERENCE_TYPES: &[&str] = &["URL", "NUMBER", "STRING", "DATE", "EMAIL"];

/// How many task contacts one instance holds before `StartTaskContact` refuses with the
/// modelled `ServiceQuotaExceededException` — the error that operation documents for "the
/// number of open tasks exceeds the active tasks quota".
///
/// The EMULATOR's own bound on its store, for the reason [`super::INSTANCE_QUOTA`] gives:
/// the records live for the life of the process, so the count a caller can drive has to be
/// capped. A task a `StopContact` has ended is dropped to make room before the refusal
/// (see [`InstanceRecord::reserve_task_contact_slot`]), so only OPEN tasks can exhaust it,
/// which is the quota the operation names.
pub const TASK_CONTACTS_PER_INSTANCE_QUOTA: usize = 1_000;

/// One task contact `StartTaskContact` started, as this service records it.
///
/// It holds what the task was STARTED with, whether or not an operation reports it back
/// yet: a contact read projects the members that describe the contact
/// ([`TaskContactRecord::to_contact`]), while the references and attachments the request
/// carried are recorded as the links they are — a reference's value is shown to an agent
/// and an attachment names an object in the caller's own bucket, neither of which this
/// service resolves.
#[derive(Debug, Clone)]
pub struct TaskContactRecord {
    /// `ContactId`: this contact's identifier, and this record's key in the instance.
    pub id: String,
    /// The first contact of the chain this task belongs to — itself, unless it was linked
    /// to a previous contact, in which case the chain keeps its first contact.
    pub initial_contact_id: String,
    /// `PreviousContactId`: the chat, voice or task contact this task was linked to. A
    /// previous contact is any contact of this account, most of which this service does not
    /// hold, so the value is recorded as the link it is and is not read as a claim that the
    /// contact exists.
    pub previous_contact_id: Option<String>,
    /// `RelatedContactId` as the request sent it, recorded as the same kind of link.
    pub related_contact_id: Option<String>,
    /// `Name`: "The name of a task that is shown to an agent in the Contact Control Panel".
    pub name: String,
    /// `Description`: what that panel shows beside the name.
    pub description: Option<String>,
    /// The contact's `Attributes`, in deterministic order — the related contact's own where
    /// the start copied them, under the ones the request itself carried.
    pub attributes: BTreeMap<String, String>,
    /// The contact's `SegmentAttributes`, in deterministic order.
    pub segment_attributes: BTreeMap<String, SegmentAttributeValue>,
    /// The `References` the task was started with, keyed by reference key.
    pub references: BTreeMap<String, Reference>,
    /// The `Attachments` the task was started with.
    pub attachments: Vec<TaskAttachment>,
    /// `ScheduledTime`: when the inbound flow is to start running, for a task that named
    /// one.
    pub scheduled_at: Option<SystemTime>,
    /// The flow the task routes to: `ContactFlowId` as the instance resolved it.
    pub contact_flow_id: String,
    /// The `ClientToken` this task was started with, so a repeat of that request reports
    /// this contact instead of starting a second one.
    pub client_token: Option<String>,
    /// When the task was started.
    pub started_at: SystemTime,
    /// When this record was last written: the start itself, and then every later change to
    /// the contact, which is what a contact read reports as `LastUpdateTimestamp`.
    pub last_updated_at: SystemTime,
    /// How a call ENDED this contact, if one did: what `StopContact` recorded when it
    /// stopped it. A task has no window of its own — nothing but a call ends it — so a task
    /// with no stop recorded is still open however long ago it was started.
    pub stopped: Option<ContactStop>,
}

impl TaskContactRecord {
    /// The record a started task begins as: task `id` of `name`, started at `now` against
    /// the flow `contact_flow_id`, with no link, nothing recorded on it and no end.
    ///
    /// Every other member is assigned by the caller on the record this hands back, so a
    /// member added here is given its value for every task in one place.
    pub fn started(id: String, name: String, contact_flow_id: String, now: SystemTime) -> Self {
        Self {
            initial_contact_id: id.clone(),
            id,
            previous_contact_id: None,
            related_contact_id: None,
            name,
            description: None,
            attributes: BTreeMap::new(),
            segment_attributes: BTreeMap::new(),
            references: BTreeMap::new(),
            attachments: Vec::new(),
            scheduled_at: None,
            contact_flow_id,
            client_token: None,
            started_at: now,
            last_updated_at: now,
            stopped: None,
        }
    }

    /// Whether the task is still open: whether no call has ended it. Derived from the stored
    /// record, so reading it changes nothing a later caller sees.
    pub fn is_open(&self) -> bool {
        self.stopped.is_none()
    }

    /// End this contact at `now`, recording `reason` as the code the call that ended it
    /// carried, and moving its last-update instant with it.
    ///
    /// A task a call has already ended is left exactly as it ended: the instant it
    /// disconnected at cannot move, which is what makes a repeated end of one task the same
    /// state as the first.
    pub fn stop(&mut self, reason: Option<String>, now: SystemTime) {
        if !self.is_open() {
            return;
        }
        self.stopped = Some(ContactStop { at: now, reason });
        self.last_updated_at = now;
    }

    /// This task as the modelled `Contact` a contact read reports, for the instance
    /// `instance_id` of `region` that holds it.
    ///
    /// Every member is projected from this record; a member describing something this
    /// service does not record for a task — a queue, an agent, a recording, an evaluation —
    /// is reported by no member at all rather than with a value nothing stands behind.
    ///
    /// * `Channel` is `TASK` and `InitiationMethod` is `API`, because a task recorded here
    ///   was started by the `StartTaskContact` API ([`TASK_CHANNEL`],
    ///   [`TASK_CONTACT_INITIATION_METHOD`]).
    /// * `InitiationTimestamp` is when that request arrived, which is what the member
    ///   documents for a contact initiated by `API`; `ScheduledTimestamp` is the instant the
    ///   request asked the flow to start running at, reported only for a task that named
    ///   one.
    /// * `DisconnectTimestamp` is the instant a call ended the task, and `DisconnectReason`
    ///   the code that call carried: a task nothing has ended has not disconnected, so it
    ///   reports neither.
    /// * `InitialContactId` is the chain's first contact, reported only when that is another
    ///   contact — the member documents it for a contact "related to other contacts", and a
    ///   task linked to none is the first contact of its own chain.
    ///   `PreviousContactId` is the contact it was linked to, and `ContactAssociationId` the
    ///   root of the contact tree, which is that same chain's first contact.
    pub fn to_contact(&self, region: &str, instance_id: &str, _now: SystemTime) -> Contact {
        Contact {
            arn: Some(super::contact_arn(region, instance_id, &self.id)),
            id: Some(self.id.clone()),
            initial_contact_id: (self.initial_contact_id != self.id)
                .then(|| self.initial_contact_id.clone()),
            previous_contact_id: self.previous_contact_id.clone(),
            contact_association_id: Some(self.initial_contact_id.clone()),
            initiation_method: Some(TASK_CONTACT_INITIATION_METHOD.to_string()),
            channel: Some(TASK_CHANNEL.to_string()),
            name: Some(self.name.clone()),
            description: self.description.clone(),
            initiation_timestamp: Some(super::to_date_time(self.started_at)),
            scheduled_timestamp: self.scheduled_at.map(super::to_date_time),
            disconnect_timestamp: self
                .stopped
                .as_ref()
                .map(|stopped| super::to_date_time(stopped.at)),
            disconnect_reason: self
                .stopped
                .as_ref()
                .and_then(|stopped| stopped.reason.clone()),
            last_update_timestamp: Some(super::to_date_time(self.last_updated_at)),
            related_contact_id: self.related_contact_id.clone(),
            attributes: super::map_out(&self.attributes),
            segment_attributes: super::map_out(&self.segment_attributes),
            ..Contact::default()
        }
    }
}

impl InstanceRecord {
    /// The modelled `Contact` this instance holds for `contact_id`, whichever start
    /// recorded it, or `None` for an identifier this instance holds no contact under.
    ///
    /// The ONE lookup every contact read goes through: the operations that address a
    /// contact of an instance (`DescribeContact` and the rest) name a contact without
    /// saying which kind of start made it, so a reader that went to one of the maps would
    /// report "no such contact" for a contact the instance does hold.
    pub fn contact_detail(&self, contact_id: &str, now: SystemTime) -> Option<Contact> {
        if let Some(chat) = self.chat_contacts.get(contact_id) {
            return Some(chat.to_contact(&self.region, &self.id, now));
        }
        self.task_contacts
            .get(contact_id)
            .map(|task| task.to_contact(&self.region, &self.id, now))
    }

    /// The first contact of the chain a task linked to `previous_contact_id` belongs to.
    ///
    /// A link to a contact this instance holds joins that contact's chain, so every task of
    /// one chain reports the same root; a link to a contact this service does not hold
    /// begins the chain at the contact the request named, which is the earliest contact of
    /// it anything here knows.
    pub fn chain_root_of(&self, previous_contact_id: &str) -> String {
        if let Some(task) = self.task_contacts.get(previous_contact_id) {
            return task.initial_contact_id.clone();
        }
        if let Some(chat) = self.chat_contacts.get(previous_contact_id) {
            return chat.initial_contact_id.clone();
        }
        previous_contact_id.to_string()
    }

    /// How many task contacts of this instance already name `previous_contact_id` as the
    /// contact they were linked to — the count [`MAX_LINKED_TASK_CONTACTS`] bounds.
    pub fn linked_task_contact_count(&self, previous_contact_id: &str) -> usize {
        self.task_contacts
            .values()
            .filter(|record| record.previous_contact_id.as_deref() == Some(previous_contact_id))
            .count()
    }

    /// The task this instance started for `client_token`, if that token already started
    /// one. A repeat of a request reports the contact it made rather than making a second
    /// one.
    pub fn task_contact_started_with_token(&self, client_token: &str) -> Option<&TaskContactRecord> {
        self.task_contacts
            .values()
            .find(|record| record.client_token.as_deref() == Some(client_token))
    }

    /// Make room for one more task contact, dropping the tasks a call has already ended —
    /// longest-ago first — and answering whether there is room now.
    ///
    /// Ending a task is what releases its slot, so
    /// [`TASK_CONTACTS_PER_INSTANCE_QUOTA`] stays a bound on OPEN tasks: the quota the
    /// operation documents is the active-tasks one.
    pub fn reserve_task_contact_slot(&mut self) -> bool {
        if self.task_contacts.len() < TASK_CONTACTS_PER_INSTANCE_QUOTA {
            return true;
        }
        let mut ended: Vec<(SystemTime, String)> = self
            .task_contacts
            .values()
            .filter(|record| !record.is_open())
            .map(|record| (record.started_at, record.id.clone()))
            .collect();
        ended.sort();
        for (_, id) in ended {
            self.task_contacts.remove(&id);
            if self.task_contacts.len() < TASK_CONTACTS_PER_INSTANCE_QUOTA {
                return true;
            }
        }
        false
    }
}

/// The instant `at` names, or `None` for one the clock cannot represent — an instant before
/// the epoch included. The value comes off the request, so the arithmetic on it is checked.
pub fn scheduled_instant(at: &::aws_smithy_types::DateTime) -> Option<SystemTime> {
    let seconds = u64::try_from(at.secs()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}
