// SPDX-License-Identifier: CC0-1.0

//! The mount-session slice of this service's state: which endpoints a file system can be
//! mounted at right now, and how one of them is reported.
//!
//! # The rule this module implements
//!
//! `CreateMountSession` "returns a set of endpoints that you can use to mount the file
//! system", each with "the network address, port, and mount token for the connection". An
//! endpoint is therefore not a value this operation invents: it is one of the places the file
//! system IS reachable, and the place a file system is reachable at is its mount target —
//! "an endpoint for mounting the S3 File System from compute resources in a specific
//! Availability Zone and VPC", whose private address the control plane reports. So a mount
//! session reports one endpoint per mount target that SERVES, by exactly the rule the data
//! plane serves by ([`super::nfs_data_plane`]): an `available` mount target of an
//! `available` file system, at the address that mount target's network interface holds.
//!
//! That is what makes `preferredAvailabilityZoneId` a preference rather than a filter: a
//! mount target is per Availability Zone ([`super::ComAmazonawsS3filesS3filesState::mount_target_in_zone`]),
//! so the zones a session can be issued in are the zones the file system has mount targets
//! in. The preference is "best effort: if an endpoint in the preferred Availability Zone
//! isn't available, endpoints in another Availability Zone are returned instead of failing
//! the request", and "the Availability Zone of an individual endpoint can differ from this
//! value" — so the preference ORDERS the endpoints the file system has and never removes one
//! and never refuses the request.
//!
//! Nothing here mints a secret: the `mountToken` an endpoint carries is "an opaque token
//! that the client presents when it connects to this endpoint", which is a credential handed
//! to the caller, so it comes from the one component that generates secrets
//! ([`mint_mount_token`]).

use std::time::SystemTime;

use super::{ComAmazonawsS3filesS3filesState, MountTarget, STATUS_AVAILABLE};
use crate::ops::types::{ConflictException, InternalServerException, MountSessionEndpoint};

/// The `NetworkOrigin` value a client inside the Amazon Web Services Cloud connects with,
/// from the enum's own value list (`NetworkOrigin`: `AWS_NETWORK | EXTERNAL_NETWORK`). It is
/// the origin this service serves, and the one a request that named none is answered for:
/// every endpoint reported below is a private address inside the mount target's VPC.
pub const NETWORK_ORIGIN_AWS_NETWORK: &str = "AWS_NETWORK";

/// The `NetworkOrigin` value for a client outside it.
pub const NETWORK_ORIGIN_EXTERNAL_NETWORK: &str = "EXTERNAL_NETWORK";

/// The `message` the modelled `ValidationException` reports for a request asking for an
/// endpoint reachable from outside the Amazon Web Services Cloud.
///
/// `CreateMountSessionRequest$networkOrigin` states it: "Indicates whether the client
/// connects to the file system from within the Amazon Web Services Cloud (`AWS_NETWORK`).
/// External network (`EXTERNAL_NETWORK`) connections are not supported." The value is
/// modelled, so it deserializes; what the service does not support is the connection it asks
/// for, which is the input being invalid rather than the operation being unwritten.
pub const EXTERNAL_NETWORK_UNSUPPORTED_MESSAGE: &str =
    "networkOrigin EXTERNAL_NETWORK is not supported. Connect to the file system from within \
     the Amazon Web Services Cloud (AWS_NETWORK), and then try again.";

/// The `message` the modelled `ValidationException` reports for a `networkOrigin` the enum
/// does not declare.
///
/// `NetworkOrigin`'s value list is its whole value list, so a value outside it names no origin
/// at all: the sentence names the value the request carried and the values there are, taken
/// from the enum rather than written out as prose.
pub fn undeclared_network_origin(value: &str) -> String {
    format!(
        "networkOrigin must be one of {NETWORK_ORIGIN_AWS_NETWORK}, \
         {NETWORK_ORIGIN_EXTERNAL_NETWORK}, got {value:?}"
    )
}

/// The port a mount-session endpoint answers on.
///
/// The endpoint is the file system's own mount target, which a client mounts over NFS version
/// 4.1 ([`super::MOUNTED_FILE_SYSTEM_TYPE`]), and an NFS version 4 server answers on TCP port
/// 2049 — the port IANA registers for `nfs` and the one RFC 8881 (NFSv4.1) requires a server
/// to listen on. So this is the protocol's port, not a number chosen here.
pub const MOUNT_SESSION_PORT: i32 = 2049;

/// ONE place a file system can be mounted at: the addresses of one serving mount target and
/// the Availability Zone it stands in.
///
/// Every value is the mount target record's own, which is the address the service that owns
/// network interfaces assigned — nothing here derives an address or a zone.
#[derive(Debug, Clone)]
pub struct MountSessionPlacement {
    /// The Availability Zone ID of the mount target's subnet, empty when the owner of the
    /// subnet reported none for it.
    pub availability_zone_id: String,
    /// The mount target's IPv4 address, when it has one.
    pub ipv4_address: Option<String>,
    /// The mount target's IPv6 address, when it has one.
    pub ipv6_address: Option<String>,
}

/// The placement a mount target offers a mount session, and `None` for one that offers none:
/// a mount target the service that owns its network interface reported no address for cannot
/// be connected to, so there is no endpoint to report for it.
fn serving_placement(mount_target: &MountTarget) -> Option<MountSessionPlacement> {
    let placement = MountSessionPlacement {
        availability_zone_id: mount_target.availability_zone_id.clone(),
        ipv4_address: mount_target.ipv4_address.clone(),
        ipv6_address: mount_target.ipv6_address.clone(),
    };
    let reachable = placement.ipv4_address.is_some() || placement.ipv6_address.is_some();
    reachable.then_some(placement)
}

impl ComAmazonawsS3filesS3filesState {
    /// The endpoints a mount session of `file_system_id` is issued over, in the order they
    /// are reported — empty when the file system is reachable at none.
    ///
    /// The set is what SERVES, by the data plane's own rule: an `available` mount target of
    /// an `available` file system, which is the whole promise `available` carries. The
    /// preference, when the request named one, orders that set so the preferred zone's
    /// endpoints come first and leaves every other endpoint reported after them; the sort is
    /// stable, so endpoints within one group stay in the mount targets' creation order.
    ///
    /// Call [`Self::settle`] first: whether a mount target is `available` is a transition the
    /// clock owes, not something this read decides.
    pub fn mount_session_placements(
        &self,
        file_system_id: &str,
        preferred_availability_zone_id: Option<&str>,
    ) -> Vec<MountSessionPlacement> {
        let serving_file_system = self
            .file_systems
            .get(file_system_id)
            .is_some_and(|file_system| file_system.status == STATUS_AVAILABLE);
        if !serving_file_system {
            return Vec::new();
        }
        let mut placements: Vec<MountSessionPlacement> = self
            .mount_targets_in_order(Some(file_system_id))
            .into_iter()
            .filter(|mount_target| mount_target.status == STATUS_AVAILABLE)
            .filter_map(serving_placement)
            .collect();
        if let Some(preferred) = preferred_availability_zone_id {
            placements.sort_by_key(|placement| placement.availability_zone_id != preferred);
        }
        placements
    }
}

/// One endpoint of a mount session's response, built from the placement it is issued over.
///
/// `issuedAt` is "the time at which this endpoint was issued", reported by the same rule as
/// every other timestamp of this service ([`super::reported_creation_time`]): the whole epoch
/// second it falls in, which is what this service's protocol round-trips.
pub fn mount_session_endpoint(
    placement: &MountSessionPlacement,
    mount_token: String,
    issued_at: SystemTime,
) -> MountSessionEndpoint {
    MountSessionEndpoint {
        availability_zone_id: (!placement.availability_zone_id.is_empty())
            .then(|| placement.availability_zone_id.clone()),
        ipv4_address: placement.ipv4_address.clone(),
        ipv6_address: placement.ipv6_address.clone(),
        port: Some(MOUNT_SESSION_PORT),
        mount_token: Some(mount_token),
        issued_at: Some(super::reported_creation_time(issued_at)),
    }
}

/// The `mountToken` one endpoint reports: "an opaque token that the client presents when it
/// connects to this endpoint to mount the file system".
///
/// The token is a secret handed to the caller, but it is NOT a credential of this emulator
/// and must never be accepted as one, so it is minted by the single component that generates
/// secrets — the emulator's credential store — and removed from that store again. Nothing
/// here constructs a secret.
///
/// `None` when the store minted nothing, which leaves the operation to refuse rather than
/// report an endpoint with a token it made up.
pub fn mint_mount_token(credentials: &::emulator_server::CredentialStore) -> Option<String> {
    let minted = credentials.create(&::emulator_server::aws_credentials::AWS_SESSION);
    let token = minted
        .secret(::emulator_server::aws_credentials::SESSION_TOKEN)
        .unwrap_or_default()
        .to_string();
    // The mount token is not a credential of this emulator; see above.
    let _ = credentials.delete(&minted.id);
    (!token.is_empty()).then_some(token)
}

/// The modelled 409 for a mount session on a file system that is reachable at no endpoint.
///
/// A mount session hands the caller the endpoints it mounts the file system at, so a file
/// system with no mount target serving yet has none to hand back: that is the request
/// conflicting with the current state of the resource, and the sentence states the condition
/// and what the caller does about it — the same shape as
/// [`super::file_system_has_mount_targets`], the other conflict a file system's mount targets
/// decide.
pub fn file_system_not_mountable(file_system_id: &str) -> ConflictException {
    super::conflict(
        file_system_id,
        super::RESOURCE_TYPE_FILE_SYSTEM,
        format!(
            "The file system '{file_system_id}' cannot be mounted because it has no available \
             mount target. You must create a mount target, and then try again."
        ),
    )
}

/// The modelled 500 for an endpoint whose mount token the emulator's credential store did not
/// mint.
///
/// The token is what a client presents to connect, so an endpoint without one is not an
/// endpoint: this emulator failing to issue the session is a server-side failure, which is
/// what the modelled server error says.
pub fn mount_token_not_issued() -> InternalServerException {
    InternalServerException {
        error_code: "InternalServerException".to_string(),
        message: Some(
            "The mount session's mount token could not be issued. Retry your request."
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A placement is offered only by a mount target something can connect to: the rows span
    /// the address families a mount target may hold (`ipAddressType` `IPV4_ONLY`,
    /// `IPV6_ONLY`, `DUAL_STACK`) and the one that holds none.
    #[test]
    fn only_a_mount_target_with_an_address_offers_an_endpoint() {
        // (case, ipv4, ipv6, whether an endpoint is offered)
        let rows = [
            ("an IPv4-only mount target", Some("10.0.0.7"), None, true),
            ("an IPv6-only mount target", None, Some("2001:db8::7"), true),
            (
                "a dual-stack mount target",
                Some("10.0.0.8"),
                Some("2001:db8::8"),
                true,
            ),
            ("a mount target with no address", None, None, false),
        ];
        for (case, ipv4, ipv6, expected) in rows {
            let mount_target = MountTarget {
                mount_target_id: "fsmt-0123456789abcdef0".to_string(),
                file_system_id: "fs-0123456789abcdef0".to_string(),
                subnet_id: "subnet-0123456789abcdef0".to_string(),
                vpc_id: "vpc-0123456789abcdef0".to_string(),
                availability_zone_id: "use1-az1".to_string(),
                availability_zone_name: "us-east-1a".to_string(),
                ipv4_address: ipv4.map(str::to_string),
                ipv6_address: ipv6.map(str::to_string),
                network_interface_id: "eni-0123456789abcdef0".to_string(),
                security_groups: Vec::new(),
                owner_id: "000000000000".to_string(),
                status: STATUS_AVAILABLE.to_string(),
                status_message: None,
                available_due_at: SystemTime::UNIX_EPOCH,
                sequence: 1,
            };
            let offered = serving_placement(&mount_target).is_some();
            assert_eq!(
                offered, expected,
                "case {case:?}: expected an endpoint to be offered = {expected}, got {offered}"
            );
        }
    }

    /// Every endpoint reports the protocol's port and the placement's own addresses, and
    /// reports an Availability Zone only where the owner of the subnet named one.
    #[test]
    fn an_endpoint_reports_the_placement_it_was_issued_over() {
        // (case, the zone the subnet's owner reported, what the response reports)
        let rows = [
            ("a zone the owner named", "use1-az4", Some("use1-az4")),
            ("no zone at all", "", None),
        ];
        for (case, zone, expected) in rows {
            let placement = MountSessionPlacement {
                availability_zone_id: zone.to_string(),
                ipv4_address: Some("10.0.0.9".to_string()),
                ipv6_address: None,
            };
            let endpoint = mount_session_endpoint(
                &placement,
                "a-token".to_string(),
                SystemTime::UNIX_EPOCH,
            );
            assert_eq!(
                endpoint.availability_zone_id.as_deref(),
                expected,
                "case {case:?}: expected availabilityZoneId {expected:?}, got {:?}",
                endpoint.availability_zone_id
            );
            assert_eq!(
                endpoint.port,
                Some(MOUNT_SESSION_PORT),
                "case {case:?}: expected the NFS port, got {:?}",
                endpoint.port
            );
            assert_eq!(
                endpoint.ipv4_address.as_deref(),
                Some("10.0.0.9"),
                "case {case:?}: expected the placement's own address, got {:?}",
                endpoint.ipv4_address
            );
        }
    }
}
