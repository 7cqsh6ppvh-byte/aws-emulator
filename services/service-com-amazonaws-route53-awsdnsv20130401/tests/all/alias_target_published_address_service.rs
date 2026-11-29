// SPDX-License-Identifier: CC0-1.0

//! An alias target that names an ADDRESS is held against the SERVICE that
//! published it.
//!
//! The rule under test: **an alias record set's target must lie within the hosted
//! zone its `AliasTarget.HostedZoneId` names, and a target zone AWS publishes the
//! id of holds the resources of ONE service — so a target naming an address this
//! emulator published for ANOTHER service's resource does not lie within that
//! zone, and the change batch is refused with HTTP 400 `InvalidChangeBatch`
//! leaving the zone untouched.**
//!
//! `AliasTarget$HostedZoneId` is the zone of the TARGET itself ("CloudFront
//! distribution: Specify `Z2FDTNDATAQYW2`", "Global Accelerator accelerator:
//! Specify `Z2BJ6XQ5FK7U4H`", "An Amazon S3 bucket configured as a static
//! website: Specify the hosted zone ID for the region that you created the bucket
//! in", "ELB load balancer: Specify the value of the hosted zone ID for the load
//! balancer"), so each published id names one service's resources. A resource of
//! THIS emulator publishes no name — its data plane is reached at the `host:port`
//! the service that opened the listener reported — so the service answering at an
//! address is read back from the engine-wide register that service recorded
//! itself in, and that is what decides whether the address lies within the zone
//! it was declared under.
//!
//! The rows differ along what the rule generalises over: which published zone the
//! target was declared under (the two fixed ids and two Regions of the Amazon S3
//! website table), which service published the address (the zone's own and
//! another's), the form of the address (IPv4 with a port, a bracketed IPv6 one,
//! one with no port at all, one written with the root dot), an address nothing
//! published, and a zone id read off the resource rather than published for a
//! service.
//!
//! The harness (`router`'s engine is built here so an address can be published on
//! it) and the change builders come from `hosted_zone_records` and
//! `record_set_validation`, so every call goes through the same router a
//! socket-served request goes through.

use std::sync::Arc;

use service_common::published_data_planes::PublishedPlanes;
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::create_zone_ok;
use crate::record_set_validation::{change, list, message, submit, Rrset};

/// The zone every row below writes its record set in.
const ZONE: &str = "example.com";

/// The id AWS publishes for every CloudFront distribution, and the one it
/// publishes for every Global Accelerator accelerator
/// (`smithy_query(query="doc",shape="AliasTarget",member="HostedZoneId")`).
const CLOUDFRONT_ZONE: &str = "Z2FDTNDATAQYW2";
const GLOBAL_ACCELERATOR_ZONE: &str = "Z2BJ6XQ5FK7U4H";

/// Two entries of the per-Region Amazon S3 WEBSITE endpoint table that member's
/// documentation links (the *Amazon S3 Website Endpoints* table of the Amazon Web
/// Services General Reference): `ap-northeast-1` and `us-west-2`. Neither is the
/// id the issue under test cited.
const S3_WEBSITE_ZONE_AP_NORTHEAST_1: &str = "Z2M4EHUR26P7ZW";
const S3_WEBSITE_ZONE_US_WEST_2: &str = "Z3BJ6K6RIION7M";

/// A hosted zone id read off a RESOURCE rather than published for a service: the
/// `CanonicalHostedZoneId` an Application Load Balancer in `us-east-1` reports,
/// which names no zone whose contents are decidable from the request.
const RESOURCE_ZONE: &str = "Z35SXDOTRQ7X7K";

/// The signing names the services below record a published address under, which
/// is the `sigv4Name` of each service's own model.
const CLOUDFRONT: &str = "cloudfront";
const GLOBAL_ACCELERATOR: &str = "globalaccelerator";
const S3: &str = "s3";
const LOAD_BALANCING: &str = "elasticloadbalancing";

/// One alias target address, the published zone it is declared under, and whether
/// the batch must be refused.
struct Row {
    case: &'static str,
    /// The `AliasTarget.HostedZoneId` the change names.
    zone: &'static str,
    /// The `AliasTarget.DNSName` the change names: an address of this machine.
    target: &'static str,
    /// The service this emulator published that address for, or `None` for an
    /// address nothing published.
    published_by: Option<&'static str>,
    /// Whether the batch must be refused.
    refused: bool,
}

/// The target in the form a refusal and a listing report it in: lower-cased and
/// terminated by the root dot.
fn reported(target: &str) -> String {
    format!("{}.", target.trim_end_matches('.').to_ascii_lowercase())
}

/// The whole message a refused batch carries for one row.
fn out_of_zone(target: &str, zone_id: &str) -> String {
    format!(
        "[Tried to create an alias that targets {}, type A in zone {zone_id}, but the alias \
         target name does not lie within the target zone]",
        reported(target)
    )
}

/// A router with just this service mounted, on an engine whose register of
/// published data-plane addresses already holds every row's publication — exactly
/// as the service that opened each listener recorded it.
fn router_publishing(rows: &[Row]) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let planes = PublishedPlanes::of(&*engine).expect("the engine vends the register");
    for row in rows {
        if let Some(service) = row.published_by {
            planes.publish(row.target.trim_end_matches('.'), service);
        }
    }
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(engine),
    );
    router
}

#[tokio::test]
async fn an_alias_target_address_lies_within_the_zone_of_the_service_that_published_it() {
    let rows: &[Row] = &[
        Row {
            case: "a distribution's own address under the CloudFront zone",
            zone: CLOUDFRONT_ZONE,
            target: "127.0.0.1:41001",
            published_by: Some(CLOUDFRONT),
            refused: false,
        },
        Row {
            case: "a load balancer's address under the CloudFront zone",
            zone: CLOUDFRONT_ZONE,
            target: "127.0.0.1:41002",
            published_by: Some(LOAD_BALANCING),
            refused: true,
        },
        Row {
            case: "an accelerator's own address under the accelerator zone",
            zone: GLOBAL_ACCELERATOR_ZONE,
            target: "127.0.0.1:41003",
            published_by: Some(GLOBAL_ACCELERATOR),
            refused: false,
        },
        Row {
            case: "a distribution's address under the accelerator zone",
            zone: GLOBAL_ACCELERATOR_ZONE,
            target: "127.0.0.1:41004",
            published_by: Some(CLOUDFRONT),
            refused: true,
        },
        Row {
            case: "a bucket website's address under its own Region's zone",
            zone: S3_WEBSITE_ZONE_AP_NORTHEAST_1,
            target: "127.0.0.1:41005",
            published_by: Some(S3),
            refused: false,
        },
        Row {
            case: "a load balancer's address under an Amazon S3 website zone",
            zone: S3_WEBSITE_ZONE_US_WEST_2,
            target: "127.0.0.1:41006",
            published_by: Some(LOAD_BALANCING),
            refused: true,
        },
        Row {
            case: "an IPv6 address of a load balancer under the CloudFront zone",
            zone: CLOUDFRONT_ZONE,
            target: "[::1]:41007",
            published_by: Some(LOAD_BALANCING),
            refused: true,
        },
        Row {
            case: "an address written with the root dot, published by another service",
            zone: CLOUDFRONT_ZONE,
            target: "127.0.0.1:41008.",
            published_by: Some(LOAD_BALANCING),
            refused: true,
        },
        Row {
            case: "an address with no port at all, published by another service",
            zone: GLOBAL_ACCELERATOR_ZONE,
            target: "127.0.0.2",
            published_by: Some(S3),
            refused: true,
        },
        Row {
            // Nothing answers there, so there is no service to hold the target
            // against and the alias is accepted whatever zone it names.
            case: "an address this emulator published nothing at",
            zone: CLOUDFRONT_ZONE,
            target: "127.0.0.1:41010",
            published_by: None,
            refused: false,
        },
        Row {
            // An id read off the resource fixes neither a domain nor a service,
            // so every target it names is accepted.
            case: "a load balancer's address under the zone id read off that load balancer",
            zone: RESOURCE_ZONE,
            target: "127.0.0.1:41011",
            published_by: Some(LOAD_BALANCING),
            refused: false,
        },
    ];

    let router = router_publishing(rows);
    let zone_id = create_zone_ok(&router, ZONE, "alias-target-published-address").await;

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let record = Rrset::new(&format!("alias{index}.{ZONE}"), "A").alias(row.zone, row.target);
        let reply = submit(&router, &zone_id, &change("CREATE", &record)).await;
        let listed = list(&router, &zone_id).await;
        let names = listed.all("ResourceRecordSet/Name");
        let stands_at = record.canonical();
        if row.refused {
            assert_eq!(
                reply.status, 400,
                "case {case:?}: expected 400, got {} with body {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.error_code(),
                "InvalidChangeBatch",
                "case {case:?}: expected InvalidChangeBatch, got {}",
                reply.body
            );
            let actual = message(&reply);
            let expected = out_of_zone(row.target, row.zone);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the refusal {expected:?}, got {actual:?}"
            );
            assert!(
                !names.contains(&stands_at.as_str()),
                "case {case:?}: a refused batch must land nothing, but {stands_at} is listed in \
                 {names:?}"
            );
            continue;
        }
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected the alias to be accepted, got {} with body {}",
            reply.status, reply.body
        );
        assert!(
            names.contains(&stands_at.as_str()),
            "case {case:?}: expected {stands_at} in the listing, got {names:?}"
        );
        let targets = listed.all("AliasTarget/DNSName");
        let expected = reported(row.target);
        assert!(
            targets.contains(&expected.as_str()),
            "case {case:?}: expected the alias target {expected:?} in the listing, got {targets:?}"
        );
    }
}

#[tokio::test]
async fn the_rule_is_about_what_a_change_writes_whatever_its_action_is() {
    // The same target and zone, written by an UPSERT rather than a CREATE: what
    // decides the refusal is the alias the change WRITES, not the action it is
    // written with. A DELETE restates the values of a record set that already
    // exists in order to remove it, so it names no new target at all — which is
    // what keeps a record set written before its target's listener moved
    // deletable.
    let rows: &[Row] = &[Row {
        case: "an UPSERT of a load balancer's address under the CloudFront zone",
        zone: CLOUDFRONT_ZONE,
        target: "127.0.0.1:41021",
        published_by: Some(LOAD_BALANCING),
        refused: true,
    }];
    let router = router_publishing(rows);
    let zone_id = create_zone_ok(&router, ZONE, "alias-target-published-address-upsert").await;
    let row = &rows[0];
    let record = Rrset::new(&format!("upsert.{ZONE}"), "A").alias(row.zone, row.target);
    let reply = submit(&router, &zone_id, &change("UPSERT", &record)).await;
    assert_eq!(
        reply.status, 400,
        "case {:?}: expected 400, got {} with body {}",
        row.case, reply.status, reply.body
    );
    let actual = message(&reply);
    let expected = out_of_zone(row.target, row.zone);
    assert_eq!(
        actual, expected,
        "case {:?}: expected the refusal {expected:?}, got {actual:?}",
        row.case
    );
    let listed = list(&router, &zone_id).await;
    let names = listed.all("ResourceRecordSet/Name");
    let stands_at = record.canonical();
    assert!(
        !names.contains(&stands_at.as_str()),
        "case {:?}: a refused batch must land nothing, but {stands_at} is listed in {names:?}",
        row.case
    );
}
