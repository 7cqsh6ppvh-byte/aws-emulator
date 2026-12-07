// SPDX-License-Identifier: CC0-1.0

//! WHERE a resolved container image path sends the client that follows it: the address THIS
//! emulator serves the registry holding the image at.
//!
//! # Why a published path carries a served registry
//!
//! `DeployedImage$ResolvedImage` is "The specific digest path of the image hosted in this
//! `ProductionVariant`", and `DeployedImage` states the form the resolution takes: an image
//! path given as `registry/repository[:tag]` "resolves to a path of the form
//! `registry/repository[@digest]`" (`smithy_query(query="shape",shape="DeployedImage")`). Both
//! halves of that value are read: the repository and the `@digest` name the IMAGE, and the
//! registry component is an ADDRESS — a client splits the path on the first `/`, DIALS what is
//! ahead of that `/` and asks it for the repository at the digest, which is how a caller pulls
//! the deployed image, verifies the deployed digest against a build, or hands the path to a
//! registry API.
//!
//! So the registry component has to name the registry that actually HOSTS the image for this
//! deployment — the provider that published the path serves it. On AWS that is Amazon ECR's own
//! DNS name, which resolves at Amazon ECR. Here the provider standing in for it is this
//! emulator, and the address its Amazon ECR publishes a registry at is the one a client on this
//! machine can dial as it stands (`Repository$repositoryUri` is "The URI for the repository.
//! You can use this URI for container image `push` and `pull` operations"): the socket that
//! registry answers on, and otherwise the endpoint this emulator answers registry requests at
//! for every registry it holds. A name AWS serves is never published: a client following it
//! leaves this emulator for real AWS, where nothing of this deployment exists.
//!
//! A resolved path therefore keeps the repository and the digest it resolved to — those are
//! facts about the image — and carries the authority Amazon ECR of this emulator publishes the
//! addressed registry at ([`served_registry_authority`], which READS that service's record of
//! where it publishes one and never adds to it). The registry a reader of the value needs to
//! know about is reported beside it, as the path specified ([`super::deployed_image`]'s
//! `SpecifiedImage`, "The image path you specified when you created the model"), which is
//! echoed exactly as the caller wrote it.
//!
//! # Which references are rewritten
//!
//! The ones that address an image registry this emulator stands in for, read exactly as the
//! DIGEST resolution reads them ([`super::image_digest`]), so one reference is one registry to
//! both:
//!
//! 1. an address Amazon ECR of this emulator PUBLISHED a registry at, which names that
//!    registry's own Region (`ecr_store::registry_region_served_at`);
//! 2. an Amazon ECR registry host in AWS's own spelling,
//!    `<account>.dkr.ecr.<region>.<zone>`, whichever account it names — the caller's own
//!    registry, another account's, and the accounts AWS publishes SageMaker's containers from
//!    ([`super::aws_container_registry`]) — whose Region label says which registry is addressed
//!    (`ecr_store::registry_host_parts`);
//! 3. an address of this emulator's own endpoint, which serves every Region's registry and so
//!    names no Region of its own: the reference is published in the Region the request was
//!    signed for, the same Region its digest resolved in.
//!
//! Every other path is reported as resolved, with the registry component the caller wrote: a
//! path naming no registry at all leaves the registry to the client's own resolver, and a path
//! addressing a registry that is no Amazon ECR registry addresses a provider this emulator does
//! not stand in for — announcing one of its own addresses for such a path would claim this
//! emulator hosts an image it was never given.
//!
//! Resolved on the WRITE path that records the reference ([`super::deployed_image`]), so the
//! stored record is what every reader replays and no read changes what a later caller sees.

use ::service_com_amazonaws_ecr_amazonec2containerregistry_v20150921::state as ecr_store;

/// The resolved image path `resolved` as it is PUBLISHED: its repository and digest under the
/// authority this emulator serves the registry it addresses at, and `resolved` itself for a
/// path addressing no registry this emulator stands in for (the module docs state which).
///
/// `resolved` is a path already in the documented `registry/repository[@digest]` form
/// ([`super::image_at_digest`]), so only the authority ahead of the first `/` is replaced and
/// everything naming the image is kept.
///
/// This is a REPORT of where that registry is published and never an opening of one: no socket
/// is bound here, nothing is recorded in the registry's store, and the Region read off the
/// reference keys a lookup and nothing else ([`served_registry_authority`]) — so a caller
/// writing reference after reference cannot grow what this process holds.
pub fn image_in_served_registry<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    resolved: &str,
) -> String {
    let Some((authority, path)) = resolved.split_once('/') else {
        return resolved.to_string();
    };
    let Some(region) = addressed_registry_region(engine, ctx, authority) else {
        return resolved.to_string();
    };
    let served = served_registry_authority(engine, ctx, &region);
    format!("{served}/{path}")
}

/// The Region of the registry the authority `authority` addresses, and `None` for an authority
/// addressing no registry this emulator stands in for — the three readings the module docs
/// state, in that order.
fn addressed_registry_region<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    authority: &str,
) -> Option<String> {
    if let Some(region) = ecr_store::registry_region_served_at(engine, authority) {
        return Some(region);
    }
    if let Some(parts) = ecr_store::registry_host_parts(&authority.to_ascii_lowercase()) {
        return Some(parts.region.to_string());
    }
    super::image_digest::addresses_this_emulator(ctx, authority)
        .then(|| super::request_region(ctx))
}

/// The authority Amazon ECR of this emulator publishes the registry of `region` at: the socket
/// that registry's own API is served at where Amazon ECR has opened one for it
/// (`ComAmazonawsEcrAmazonec2containerregistryV20150921State::registry_authority`, the record
/// that service keeps of it), else the endpoint this emulator answers registry requests at for
/// every registry it holds (`ecr_store::announced_registry_endpoint`) — the two cases that
/// service publishes a repository of its own under, in the same order.
///
/// The record is READ and never added to: `region` comes off a caller's own reference, so a
/// made-up Region label resolves to the endpoint this emulator is reached at rather than to a
/// port bound for it, and nothing a caller writes can grow the sockets this process holds.
/// Which registry answers at the endpoint is decided per request there, by the credential the
/// client presents, so a path published on it is served for the registry it names.
fn served_registry_authority<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> String {
    if let Some(state) = ecr_store::service_state(engine) {
        let published = state
            .lock()
            .registry_authority(region)
            .map(str::to_string);
        if let Some(authority) = published {
            return authority;
        }
    }
    ecr_store::announced_registry_endpoint(ctx)
}
