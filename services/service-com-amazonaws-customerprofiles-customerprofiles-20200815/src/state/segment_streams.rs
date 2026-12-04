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
