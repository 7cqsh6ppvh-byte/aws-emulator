// SPDX-License-Identifier: CC0-1.0

//! The `ResourceStatusReason` sentences CloudFormation writes on a resource's own stack
//! events — "success/failure message associated with the resource" — for the steps of a
//! deployment that are CloudFormation's own rather than an owning service's.
//!
//! One module for that one concern, because the walk that deploys a stack's resources
//! ([`super::provisioning`]) is what records them and a suite reading a stack's event stream
//! is what asserts them, so neither side spells the sentence itself. A reason that carries an
//! owning service's own refusal is not one of these: that text is the service's.
//!
//! Each is FIXED text, the model documenting no event wording at all, so these are recorded
//! behaviour; the one sentence with a variable part takes it from the resource the event is
//! about ([`resource_delete_complete`]), never from the request.

/// The reason CloudFormation records on the second in-progress event of a resource — the one
/// that reports the create request reached the resource's provisioner.
pub const RESOURCE_CREATION_INITIATED: &str = "Resource creation Initiated";

/// The reason CloudFormation records on the in-progress event that reports a resource
/// CONFIGURED: the configuration the deployment asked for is with the service that owns the
/// resource, and what is left is that resource becoming consistent there — which is the event
/// that carries the detailed status of that stage
/// ([`super::detailed_status::CONFIGURATION_COMPLETE`]).
pub const RESOURCE_EVENTUAL_CONSISTENCY_CHECK: &str = "Eventual consistency check initiated";

/// The reason CloudFormation records on the `UPDATE_IN_PROGRESS` event that OPENS the
/// creation of a resource an update REPLACES.
///
/// A deployment that asks for a value the resource that exists cannot take creates a new
/// physical resource for the same logical one, and this is the sentence that says so — which
/// is what distinguishes a replacement from a change applied to the resource that was already
/// there. What becomes of the resource it replaced is that resource's own
/// `UpdateReplacePolicy` ([`super::deletion_policy`] carries the values it takes).
pub const RESOURCE_REPLACEMENT_IN_PROGRESS: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";

/// The reason CloudFormation records on the `DELETE_IN_PROGRESS` event of the physical resource
/// a replacement has to take down BEFORE it creates the one that replaces it
/// ([`super::template::replacement_deletes_first`] is which types those are).
///
/// The other half of the pair [`RESOURCE_REPLACEMENT_IN_PROGRESS`] belongs to: a replacement
/// whose owning service CAN hold both resources at once creates the new one first and announces
/// that, while one whose service cannot deletes the resource it has first — and this is the
/// sentence that says so, which is what tells a client reading the stream that there was no
/// window in which both existed.
pub const RESOURCE_REPLACEMENT_DELETES_FIRST: &str =
    "Requested update requires the replacement of the existing resource; deleting existing \
     resource, then creating a new one.";

/// The reason CloudFormation records on the `DELETE_COMPLETE` event of that same resource: the
/// physical resource the replacement deleted, named.
///
/// The only part of it that is not fixed text is the identifier, which is the one the resource
/// being replaced really carries — the event names the instance it is about.
pub fn resource_delete_complete(physical_resource_id: &str) -> String {
    format!("Resource {physical_resource_id} delete complete")
}
