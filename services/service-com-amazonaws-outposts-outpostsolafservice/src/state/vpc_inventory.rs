// SPDX-License-Identifier: CC0-1.0

//! Which VPCs the account HOLDS, as this service resolves one a request names.
//!
//! Private connectivity "establishes a service link VPN connection between the Outpost
//! and its home Amazon Web Services Region using a VPC and subnet that you specify"
//! (`CreatePrivateConnectivityConfig`), so the VPC a request names is not a value this
//! service holds a record of: which VPCs exist is a fact of the account's own Amazon
//! EC2 inventory — the one `DescribeVpcs` answers from — and an id that names none of
//! them addresses no network the service link could be established over.
//!
//! One file for that resolution, so every operation of this service that takes a
//! `VpcId` resolves it against the same inventory and words the refusal the same way.
//! What Amazon EC2 holds RUNNING on an Outpost is the other fact this service reads out
//! of that same store ([`super::ec2_instances`]).
//!
//! LOCKING. The owning store's lock is taken for one pass and released before
//! returning, and a handler calls this with no lock of its own held — so no call of
//! this service holds one store while waiting for the other.

/// The service that owns a VPC, and the inventory a `VpcId` is resolved against.
use ::service_com_amazonaws_ec2_amazonec2::state as vpc_inventory;

/// The first id in `vpc_ids`, in request order, that names no VPC the account holds —
/// or `None` when it holds every one of them.
///
/// A pure READ of the owning store: which VPCs an account has is that service's own
/// fact, and nothing here creates or moves one.
///
/// An emulator serving no Amazon EC2 at all holds no inventory to resolve against, so no
/// id can be shown to name nothing there.
pub fn unresolvable_vpc_id<'a, Eng: Send + Sync + 'static>(
    engine: &Eng,
    vpc_ids: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let inventory = vpc_inventory::service_state(engine)?;
    let inventory = inventory.lock();
    vpc_ids
        .into_iter()
        .find(|vpc_id| !inventory.vpcs.contains_key(*vpc_id))
        .map(str::to_string)
}

/// What a `VpcId` that names no VPC of the account is refused with, in one place so the
/// operations that resolve one cannot word it two ways.
///
/// The VPC is a resource of another service, so the request names one that does not
/// exist: the modelled `NotFoundException` (HTTP 404), stating the id AS SUPPLIED — the
/// only thing the caller can act on, and the value it sent.
pub fn vpc_not_found(vpc_id: &str) -> String {
    format!("VPC {vpc_id} could not be found")
}
