// SPDX-License-Identifier: CC0-1.0

//! The segment membership event stream a domain publishes to: the destination
//! `AssociateStreamForSegments` persisted, the instants the association and the
//! disassociation happened at, and the sentence every operation of that surface words its
//! refusal with.
//!
//! The stream is a DOMAIN-LEVEL configuration — `AssociateStreamForSegments` is documented
//! "This is a domain-level configuration that applies to all segment subscriptions within
//! the domain. A domain can have only one associated stream at a time." — and every
//! operation addressing it is bound to `/domains/{DomainName}/segment-streams`, the
//! `{DomainName}` label alone. So ONE record lives on [`super::Domain`], is replaced by the
//! next association and is dropped with the domain.
//!
//! `UNHEALTHY` and `FailureReason` are NOT stored. `EventSubscriptionState` is
//! `RUNNING | UNHEALTHY | STOPPED`
//! (`smithy_query(query="shape", shape="EventSubscriptionState")`), and the unhealthy value
//! describes a stream that "is associated but events cannot currently be published", with
//! `FailureReason` "The reason why the stream is in an unhealthy state, if applicable".
//! Nothing of this surface publishes an event or observes a delivery failure, so a stored
//! association reports the running half until it is disassociated and the stopped half
//! afterwards, and reports no reason for a failure that never happened.
//!
//! An association is only stored where the destination role may actually deliver to the
//! destination stream ([`role_withholds_delivery`]): the service publishes the events AS that
//! role, so what the role's own permissions allow decides whether the association can do
//! anything at all, and one that could never deliver is refused rather than stored.

use std::time::SystemTime;

/// The `EventSubscriptionState` of an association the service is publishing segment
/// membership events through — "RUNNING: The stream is associated and healthy. Segment
/// membership events are being published."
pub const SEGMENT_STREAM_STATE_RUNNING: &str = "RUNNING";

/// The `EventSubscriptionState` of an association that has been disassociated —
/// "STOPPED: The stream is no longer publishing segment membership events." The record
/// stays readable in this state: it is what tells a caller WHICH destination stopped and
/// when.
pub const SEGMENT_STREAM_STATE_STOPPED: &str = "STOPPED";

/// One domain's segment membership event stream: the destination
/// `AssociateStreamForSegments` persisted, the instant it was associated, and the instant
/// it was disassociated once that has happened.
#[derive(Debug, Clone)]
pub struct StoredSegmentStream {
    /// `DestinationArn`, as stored: "The Amazon Resource Name (ARN) of the Amazon Kinesis
    /// data stream to deliver segment membership events to". It names a resource of
    /// ANOTHER service, so it is persisted as the request stated it and reported back
    /// unchanged — the same way an event stream holds its `Uri`.
    pub destination_arn: String,
    /// `DestinationRoleArn`, as stored: the IAM role the service would assume for the
    /// Kinesis and KMS operations. Also another service's resource, so also stored and
    /// reported verbatim.
    pub destination_role_arn: String,
    /// `AssociatedAt`: "The timestamp of when the stream was associated", generated once by
    /// the association that stored this record and never recomputed.
    pub associated_at: SystemTime,
    /// `DisassociatedAt`: "The timestamp of when the stream was disassociated" — `None`
    /// while the association is still publishing, so a read reports no instant for a
    /// disassociation that has not happened.
    pub disassociated_at: Option<SystemTime>,
}

impl StoredSegmentStream {
    /// The record an association made at `now` stores: the destination it names, publishing
    /// from that instant and not yet disassociated.
    pub fn associated(
        destination_arn: String,
        destination_role_arn: String,
        now: SystemTime,
    ) -> Self {
        Self {
            destination_arn,
            destination_role_arn,
            associated_at: now,
            disassociated_at: None,
        }
    }

    /// `State` as the wire reports it: the running half until this association was
    /// disassociated, the stopped half afterwards. A function of the stored instants, so
    /// two reads of one association cannot disagree about its state.
    pub fn state(&self) -> String {
        if self.disassociated_at.is_some() {
            SEGMENT_STREAM_STATE_STOPPED.to_string()
        } else {
            SEGMENT_STREAM_STATE_RUNNING.to_string()
        }
    }

    /// Whether this association is still publishing segment membership events — the state
    /// `RUNNING` describes, and the state a domain holds "only one associated stream at a
    /// time" in.
    pub fn is_publishing(&self) -> bool {
        self.disassociated_at.is_none()
    }

    /// Stop publishing through this association, as of `now`.
    ///
    /// `DisassociatedAt` is the instant the association STOPPED, so the first
    /// disassociation sets it and a repeated one leaves it where it was: the operation is
    /// `@idempotent`, and the stream stopped once.
    pub fn disassociate(&mut self, now: SystemTime) {
        self.disassociated_at.get_or_insert(now);
    }
}

/// The Amazon Kinesis permissions the destination role has to grant for segment membership
/// events to reach the destination stream, as `DestinationRoleArn` documents them: the role
/// "must grant the following Amazon Kinesis permissions to deliver segment membership events
/// to the stream: kinesis:PutRecord kinesis:PutRecords kinesis:DescribeStream"
/// (`smithy_query(query="doc", shape="AssociateStreamForSegmentsRequest",
/// member="DestinationRoleArn")`). The list is the model's own, so a role that withholds any
/// one of them is a role no delivery can be made under.
pub const DELIVERY_ACTIONS: [&str; 3] = [
    "kinesis:PutRecord",
    "kinesis:PutRecords",
    "kinesis:DescribeStream",
];

/// The `AccessDeniedException` message an association is refused with when the role it names
/// does not let this service reach the stream it names, as the service words that refusal:
/// fixed text whose two variable parts are the `DestinationRoleArn` and the `DestinationArn`
/// the request carried, verbatim.
pub fn role_cannot_access_stream(role_arn: &str, destination_arn: &str) -> String {
    format!(
        "The provided role {role_arn} does not have permission to access the Kinesis Data \
         Stream {destination_arn}."
    )
}

/// Whether IAM ANSWERED that the permissions in force on the role `role_arn` names do not
/// let this service deliver segment membership events to the stream `destination_arn` names.
///
/// The delivery is the ROLE's to make — the service assumes it and puts records into the
/// destination under it — so an association is only worth storing where that role may make
/// every call the delivery consists of ([`DELIVERY_ACTIONS`]), each asked of the destination
/// the request named. The question is put to IAM itself, through the tree's one reading of
/// what a caller-supplied role may do
/// ([`::service_common::iam_role::role_withholds_action_through`]), so the documents in force
/// are collected and decided by the service that holds them.
///
/// `false` — withhold nothing — for everything that is not such an answer, exactly as that
/// reading answers it: a value naming no role of this account, a role this account's IAM
/// holds nothing under, an answer this emulator could not read, and an emulator with no IAM
/// mounted to ask. A refusal has to be grounded in what IAM said.
pub async fn role_withholds_delivery(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    role_arn: &str,
    destination_arn: &str,
) -> bool {
    for action in DELIVERY_ACTIONS {
        if ::service_common::iam_role::role_withholds_action_through(
            callback,
            region,
            role_arn,
            action,
            destination_arn,
        )
        .await
        {
            return true;
        }
    }
    false
}

/// The `ResourceNotFoundException` message for a domain that has no segment event stream
/// associated, as the service words that refusal: the fixed sentence naming the resource
/// kind that is missing, whose only variable part is the `DomainName` the request's URI
/// label carried. Shared by every operation addressing a domain's association, so the same
/// missing association reads the same whichever of them was called.
pub fn segment_stream_not_found(domain_name: &str) -> String {
    format!("No segment event stream found for domain {domain_name}")
}

/// The `ResourceNotFoundException` message the SEGMENT-STREAM operations word an absent
/// domain with: the service reports that absence from the `/segment-streams` path in the
/// surface ([`super::domain_with_name_could_not_be_found`]), whose only variable part
/// is the `DomainName` the request's URI label carried. Shared by every operation of this
/// surface, so the same absent name reads the same whichever of them was called.
pub fn segment_stream_domain_not_found(domain_name: &str) -> String {
    super::domain_with_name_could_not_be_found(domain_name)
}

/// The `BadRequestException` message for an association asked of a domain whose stream is
/// still publishing: `AssociateStreamForSegments` documents "a domain can have only one
/// associated stream at a time", and the service words that refusal in one fixed sentence,
/// interpolating neither the domain the request addressed nor either destination.
pub fn segment_stream_already_active() -> String {
    "Domain already has an active stream association".to_string()
}

/// The `Message` a disassociation confirms itself with: `DisassociateStreamForSegments`
/// documents the member as "A confirmation message indicating the stream was disassociated
/// successfully", and the service words it as one fixed sentence that interpolates nothing —
/// neither the domain the request addressed nor the destination that stopped, both of which
/// a caller reads back from `GetStreamForSegments`.
pub fn segment_stream_disassociated() -> String {
    "Stream disassociated successfully".to_string()
}
