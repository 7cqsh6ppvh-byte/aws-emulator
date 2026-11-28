// SPDX-License-Identifier: CC0-1.0

//! The health check SOURCE a private Route 53 health check is probed from, across the TWO
//! services that own the halves of it: the VPC a source is created in is a fact of the
//! account's Amazon EC2 inventory — the one `DescribeVpcs` answers from — and the source
//! itself is a Route 53 resource.
//!
//! The rule under test: `CreateHealthCheckSource` resolves the VPC it names against that
//! inventory, so a VPC the account holds is usable and one it does not hold is refused with
//! the modelled `InvalidVPCId` — whichever service's store the fact lives in. The lifecycle
//! of a source, its configuration, its tags and the gate a health check naming one is held
//! to are the Route 53 crate's own suite (`health_check_sources.rs`); this one is here for
//! the part that crosses services, driven through the PRODUCTION mount, so which service
//! claims each call is decided by that mount rather than by a hand-picked set.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::opt_element;
use super::route53_zone_discovery::route53;

/// The XML namespace every request document of this API version carries.
const XMLNS: &str = "https://route53.amazonaws.com/doc/2013-04-01/";

/// The VPC the account holds, the Region it was created in, and one VPC the account does
/// not hold.
const HELD_VPC: &str = "vpc-0a1b2c3d";
const VPC_REGION: &str = "us-east-1";
const UNHELD_VPC: &str = "vpc-0f1e2d3c";

/// The IPv4 block the registered VPC carries. Immaterial to Route 53 — nothing here reads
/// it — but a VPC of the account has one, so the record is stored as Amazon EC2 reports it.
const VPC_CIDR_BLOCK: &str = "10.0.0.0/16";

/// The whole emulator over one engine, with the account holding [`HELD_VPC`] in its Amazon
/// EC2 inventory.
///
/// The inventory is seeded directly, both the record and the Region it belongs to, because
/// the id has to be the one the Route 53 request names and `CreateVpc` mints its own.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    {
        let state = ec2::state::service_state(&*engine)
            .expect("the shared engine must carry the Amazon EC2 store");
        let mut store = state.lock();
        store.vpcs.insert(
            HELD_VPC.to_string(),
            ec2::ops::types::Vpc {
                vpc_id: Some(HELD_VPC.to_string()),
                cidr_block: Some(VPC_CIDR_BLOCK.to_string()),
                state: Some(ec2::state::VPC_STATE_AVAILABLE.to_string()),
                ..Default::default()
            },
        );
        store
            .vpc_regions
            .insert(HELD_VPC.to_string(), VPC_REGION.to_string());
    }
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// The `CreateHealthCheckSource` body for one VPC: two subnets in distinct Availability
/// Zones, which is the smallest configuration
/// `HealthCheckSourceConfig$SubnetConfigurationList` admits.
fn create_body(reference: &str, vpc: &str) -> String {
    format!(
        "<CreateHealthCheckSourceRequest xmlns=\"{XMLNS}\">\
         <CallerReference>{reference}</CallerReference>\
         <HealthCheckSourceConfig><VpcId>{vpc}</VpcId><SubnetConfigurationList>\
         <SubnetConfiguration><SubnetId>subnet-00000000000000001</SubnetId>\
         <AvailabilityZoneId>use1-az1</AvailabilityZoneId>\
         <SecurityGroupIdList><SecurityGroupId>sg-00000000000000001</SecurityGroupId>\
         </SecurityGroupIdList></SubnetConfiguration>\
         <SubnetConfiguration><SubnetId>subnet-00000000000000002</SubnetId>\
         <AvailabilityZoneId>use1-az2</AvailabilityZoneId>\
         <SecurityGroupIdList><SecurityGroupId>sg-00000000000000001</SecurityGroupId>\
         </SecurityGroupIdList></SubnetConfiguration>\
         </SubnetConfigurationList></HealthCheckSourceConfig>\
         </CreateHealthCheckSourceRequest>"
    )
}

#[tokio::test]
async fn a_health_check_source_is_created_only_in_a_vpc_the_account_holds() {
    let router = router();

    // A VPC of the account is usable, and the source reports it back.
    let created = route53(
        &router,
        "a source in a VPC the account holds",
        "POST",
        "/2013-04-01/healthchecksource",
        &create_body("held-vpc", HELD_VPC),
        201,
    )
    .await;
    let id = opt_element(&created, "HealthCheckSourceId").unwrap_or_else(|| {
        panic!("the create must answer HealthCheckSourceId: {created}")
    });
    let read = route53(
        &router,
        "the source's own read",
        "GET",
        &format!("/2013-04-01/healthchecksource/{id}"),
        "",
        200,
    )
    .await;
    assert_eq!(
        opt_element(&read, "VpcId").as_deref(),
        Some(HELD_VPC),
        "the source reports the VPC it was created in: {read}"
    );

    // A VPC the inventory does not report is the one `InvalidVPCId` is about: "The VPC ID
    // that you specified either isn't a valid ID or the current account is not authorized
    // to access this VPC."
    let refused = route53(
        &router,
        "a source in a VPC the account does not hold",
        "POST",
        "/2013-04-01/healthchecksource",
        &create_body("unheld-vpc", UNHELD_VPC),
        400,
    )
    .await;
    assert!(
        refused.contains("<Code>InvalidVPCId</Code>"),
        "a VPC the account does not hold is refused as InvalidVPCId, got {refused}"
    );
}
