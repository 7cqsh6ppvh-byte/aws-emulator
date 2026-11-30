// SPDX-License-Identifier: CC0-1.0

//! Whether the infrastructure a build was told to build on can be realised — which is what
//! decides whether that build produces an image at all.
//!
//! An image build does its work on an EC2 instance: an infrastructure configuration is "the
//! environment in which your image will be built and tested" and names the network that
//! instance is launched into — its `securityGroupIds` ("the security group IDs to associate
//! with the instance used to customize your Amazon EC2 AMI") and its `subnetId` ("the subnet
//! ID in which to place the instance used to customize your Amazon EC2 AMI"). Neither is a
//! resource of this service: both belong to Amazon EC2, and nothing in the model ties a
//! configuration's values to EC2's state, which is why a configuration naming either is stored
//! as written and refused by nothing ([`super::ComAmazonawsImagebuilderImagebuilderState::infrastructure_configuration`]).
//!
//! The reference is resolved where it is USED instead: when the build launches its instance.
//! So the one call that runs a build of this emulator asks EC2 about the network the build was
//! told to use ([`launch_image_build`]), and:
//!
//! * a network EC2 holds is one the build instance can be launched into, so the build goes on
//!   to produce its image ([`super::produce_output_ami`]);
//! * a reference EC2 answers for by refusing it — an id that names no group or subnet of the
//!   Region the build runs in — is one no instance can be launched with, so the build cannot
//!   build the image and ends FAILED in the stage that work belongs to
//!   ([`super::ComAmazonawsImagebuilderImagebuilderState::fail_image_build`]), carrying what
//!   EC2 answered as the reason. Nothing is produced for it: a build that could not launch an
//!   instance registers no AMI.
//! * where no EC2 answers at all — an emulator assembled without it, or a Region label no
//!   endpoint can be addressed in — nothing is established about the network, so the build is
//!   left exactly as it was, which is the same answer the AMI an image produces gets
//!   ([`super::produce_output_ami`]).
//!
//! One build asks EC2 at most ONCE per kind of reference, however many security groups the
//! configuration names: the ids of one kind are resolved in a single lookup, so the work a
//! build does here is fixed and what one request of it will process is EC2's own bound to
//! state.

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

use crate::ops::types::InfrastructureConfiguration;

use super::{
    ComAmazonawsImagebuilderImagebuilderState, QueuedImageBuild, IMAGE_PHASE_BUILDING,
};

/// The network one build was told to launch its instance into, as the configuration it
/// referenced named it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BuildNetwork {
    /// "The security group IDs to associate with the instance used to customize your Amazon
    /// EC2 AMI", as the configuration holds them.
    security_group_ids: Vec<String>,
    /// "The subnet ID in which to place the instance used to customize your Amazon EC2 AMI",
    /// when the configuration names one.
    subnet_id: Option<String>,
}

impl BuildNetwork {
    /// Whether this build names any EC2 resource to resolve at all: a configuration naming
    /// neither a security group nor a subnet leaves the build instance on the account's
    /// default network, which no reference of its own can fail to reach.
    fn is_empty(&self) -> bool {
        self.security_group_ids.is_empty() && self.subnet_id.is_none()
    }
}

/// Run the build the call that queued `queued` started: resolve the network it was told to
/// build on against Amazon EC2, and either register the image it produces or end the build in
/// failure.
///
/// Called by each operation that runs a build — a build a caller asked for by hand, a pipeline
/// execution, and the retry that re-runs one — once the build version has been filed and this
/// store's guard is released, so every path that runs a build resolves the same references the
/// same way and no guard is held across the hop.
pub async fn launch_image_build<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    queued: &QueuedImageBuild,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    // The references are read under the guard and the guard is dropped before EC2 is asked.
    let network = {
        let store = state.lock();
        build_network(&store, queued)
    };
    if let Some(reason) = unrealisable_network(ctx, &queued.region, &network).await {
        state.lock().fail_image_build(
            &queued.arn,
            &queued.region,
            // The instance the network belongs to is the one the build customizes, so the
            // stage that cannot be done is the build stage — and a build that failed in it has
            // no completed stage for a retry to resume after.
            IMAGE_PHASE_BUILDING,
            reason,
        );
        return;
    }
    super::produce_output_ami(engine, ctx, queued).await;
}

/// The network the build version `queued` names was told to use, read from the infrastructure
/// configuration that build referenced as this store still holds it.
///
/// A build version this store no longer holds, or one whose configuration has since been
/// deleted, names no network to resolve: what a build was told to build on is read from the
/// configuration, and nothing is claimed about a configuration that is gone.
fn build_network(
    store: &ComAmazonawsImagebuilderImagebuilderState,
    queued: &QueuedImageBuild,
) -> BuildNetwork {
    let region = queued.region.as_str();
    let configuration = store
        .images
        .get(&queued.arn)
        .and_then(|record| record.infrastructure_configuration_arn.clone())
        .and_then(|reference| store.infrastructure_configuration(&reference, region))
        .map(super::InfrastructureConfigurationRecord::view);
    let Some(configuration) = configuration else {
        return BuildNetwork::default();
    };
    let InfrastructureConfiguration {
        security_group_ids,
        subnet_id,
        ..
    } = configuration;
    BuildNetwork {
        security_group_ids: security_group_ids.unwrap_or_default(),
        subnet_id,
    }
}

/// Why `network` cannot be realised in `region`, as EC2 answered for the first reference of it
/// that EC2 does not hold — and `None` when every reference resolves, when there is none to
/// resolve, or when no EC2 answered at all.
///
/// Each reference is resolved by asking EC2 about it BY ID: "describes the specified security
/// groups" and "describes your subnets" both refuse an id that names no resource of the Region
/// they are asked in, and that refusal is EC2's own statement that the id names nothing there.
/// What is reported as the reason is therefore what EC2 said, not a sentence composed here.
async fn unrealisable_network(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    network: &BuildNetwork,
) -> Option<String> {
    if network.is_empty() {
        return None;
    }
    let client = super::ec2_client(ctx, region)?;
    if !network.security_group_ids.is_empty() {
        let answered = client
            .describe_security_groups()
            .set_group_ids(Some(network.security_group_ids.clone()))
            .send()
            .await;
        if let Some(refusal) = refusal_of(answered.err(), "a security group of an image build") {
            return Some(refusal);
        }
    }
    if let Some(subnet_id) = network.subnet_id.as_deref() {
        let answered = client
            .describe_subnets()
            .subnet_ids(subnet_id)
            .send()
            .await;
        if let Some(refusal) = refusal_of(answered.err(), "the subnet of an image build") {
            return Some(refusal);
        }
    }
    None
}

/// What EC2 answered when it REFUSED a lookup of a build's network, or `None` when the lookup
/// was answered or when no EC2 answered it at all.
///
/// A refusal EC2 states is a fact about the reference: the id names no resource of that Region,
/// so no instance can be launched with it. Anything else — a hop that reached no EC2 — states
/// nothing about the reference, so nothing is reported and the build is left as it was.
fn refusal_of<E: ::std::error::Error + ProvideErrorMetadata + 'static>(
    error: Option<::aws_sdk_ec2::error::SdkError<E, ::aws_smithy_runtime_api::http::Response>>,
    what: &str,
) -> Option<String> {
    let error = error?;
    let refusal = error
        .as_service_error()
        .and_then(ProvideErrorMetadata::message)
        .map(ToString::to_string);
    if refusal.is_none() {
        // At `warn`: a deployment where this hop fails is one where no build resolves the
        // network it was told to use, which is worth seeing, and it IS why such a build is
        // left as it was.
        ::tracing::warn!(
            reference = what,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "the network of an image build could not be resolved against the emulator's EC2"
        );
    }
    refusal
}
