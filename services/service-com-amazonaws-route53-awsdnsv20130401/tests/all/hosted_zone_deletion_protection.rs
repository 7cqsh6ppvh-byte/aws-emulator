// SPDX-License-Identifier: CC0-1.0

//! What the SINGLE-ZONE read reports about a zone's deletion protection.
//!
//! THE RULE: `GetHostedZone` answers the zone's deletion-protection posture beside the
//! zone it read — once, as a boolean, for every zone it can read — and nothing in this
//! API version (2013-04-01) turns the protection on, so every zone the surface can create
//! reports it OFF. The posture is a property of the single-zone read's document: no other
//! hosted-zone document carries it, and a read that found no zone reports no posture at
//! all.
//!
//! The rows differ along what the rule generalises over: the zone's visibility (public and
//! private), whether it carries a comment, whether its configuration states that
//! visibility explicitly, which VPC it is associated with, and how the caller spells the id
//! it reads by (bare, and `/hostedzone/`-prefixed as a `HostedZone` hands it back). Every
//! row drives real HTTP requests through the router over the harness this test binary
//! shares ([`crate::hosted_zone_records`]).

use crate::hosted_zone_records::{call, create_zone_body, router_holding_vpcs, Reply};

/// The element the single-zone read reports the posture in.
const POSTURE: &str = "HostedZoneDeletionProtectionEnabled";

/// The posture every zone this surface creates reports: the protection is off, because no
/// operation of this API version turns it on.
const OFF: &str = "false";

/// The VPCs the router below holds, which the private rows associate their zone with.
const HELD_VPCS: &[(&str, &str)] = &[("vpc-0a1b2c3d", "us-east-1"), ("vpc-4e5f6a7b", "eu-west-1")];

/// One row: the zone to create, and the `CreateHostedZone` members beside its name.
struct Row {
    case: &'static str,
    name: &'static str,
    extra: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a public zone created with no configuration at all",
            name: "plain.example.com",
            extra: "",
        },
        Row {
            case: "a public zone created with a comment",
            name: "commented.example.com",
            extra: "<HostedZoneConfig><Comment>a commented zone</Comment></HostedZoneConfig>",
        },
        Row {
            case: "a public zone whose configuration states its visibility explicitly",
            name: "explicit-public.example.com",
            extra: "<HostedZoneConfig><Comment>explicitly public</Comment>\
                    <PrivateZone>false</PrivateZone></HostedZoneConfig>",
        },
        Row {
            case: "a private zone associated with a VPC",
            name: "internal.example.com",
            extra: "<HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>\
                    <VPC><VPCRegion>us-east-1</VPCRegion><VPCId>vpc-0a1b2c3d</VPCId></VPC>",
        },
        Row {
            case: "a private zone in another Region, with a comment",
            name: "internal-eu.example.co.uk",
            extra: "<HostedZoneConfig><Comment>private and commented</Comment>\
                    <PrivateZone>true</PrivateZone></HostedZoneConfig>\
                    <VPC><VPCRegion>eu-west-1</VPCRegion><VPCId>vpc-4e5f6a7b</VPCId></VPC>",
        },
    ]
}

/// The bare (`Z…`) id of the zone a create answered with.
fn bare_id(reply: &Reply, case: &str) -> String {
    let id = reply
        .first("HostedZone/Id")
        .unwrap_or_else(|| panic!("case {case:?}: the create must answer HostedZone/Id; body {}", reply.body));
    id.trim_start_matches("/hostedzone/").to_string()
}

#[tokio::test]
async fn the_single_zone_read_reports_every_zones_deletion_protection_posture() {
    let router = router_holding_vpcs(HELD_VPCS);

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let created = call(
            &router,
            "POST",
            "/2013-04-01/hostedzone",
            &create_zone_body(row.name, &format!("protection-ref-{index}"), row.extra),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 from CreateHostedZone, got {} with body {}",
            created.status, created.body
        );
        // The posture belongs to the single-zone READ's document: the create answers the
        // zone it minted and no posture for it.
        assert_eq!(
            created.first(POSTURE),
            None,
            "case {case:?}: CreateHostedZone reports no posture, got {:?}; body {}",
            created.first(POSTURE),
            created.body
        );

        let id = bare_id(&created, case);
        // Both spellings of the id name the same zone, so both reads report the posture.
        // The prefixed form is sent percent-encoded, as one path segment, because that is
        // the form the `Id` a `HostedZone` hands back takes in a URI.
        for addressed in [id.clone(), format!("%2Fhostedzone%2F{id}")] {
            let read = call(
                &router,
                "GET",
                &format!("/2013-04-01/hostedzone/{addressed}"),
                "",
            )
            .await;
            assert_eq!(
                read.status, 200,
                "case {case:?} read by {addressed:?}: expected 200 from GetHostedZone, got {} \
                 with body {}",
                read.status, read.body
            );
            assert_eq!(
                read.all(POSTURE),
                vec![OFF],
                "case {case:?} read by {addressed:?}: expected the posture {OFF} reported once, \
                 got {:?}; body {}",
                read.all(POSTURE),
                read.body
            );
            // Reported beside the zone rather than inside it: a client reading the zone's
            // own members is unaffected by it.
            assert_eq!(
                read.first("HostedZone/Name").map(str::to_string),
                Some(format!("{}.", row.name)),
                "case {case:?} read by {addressed:?}: the read still reports the zone it read, \
                 got {:?}; body {}",
                read.first("HostedZone/Name"),
                read.body
            );
        }
    }

    // Every OTHER hosted-zone document reports no posture: it is the single-zone read's.
    let listed = call(&router, "GET", "/2013-04-01/hostedzone", "").await;
    assert_eq!(
        listed.status, 200,
        "expected 200 from ListHostedZones, got {} with body {}",
        listed.status, listed.body
    );
    assert_eq!(
        listed.all(POSTURE),
        Vec::<&str>::new(),
        "ListHostedZones reports no posture, got {:?}; body {}",
        listed.all(POSTURE),
        listed.body
    );
    let by_name = call(&router, "GET", "/2013-04-01/hostedzonesbyname", "").await;
    assert_eq!(
        by_name.all(POSTURE),
        Vec::<&str>::new(),
        "ListHostedZonesByName reports no posture, got {:?}; body {}",
        by_name.all(POSTURE),
        by_name.body
    );

    // And a read that found no zone reports no posture either: there is no zone to report
    // one for.
    let absent = call(&router, "GET", "/2013-04-01/hostedzone/ZNOSUCHZONE000", "").await;
    assert_eq!(
        (absent.status, absent.error_code()),
        (404, "NoSuchHostedZone"),
        "expected 404 NoSuchHostedZone for a zone nothing holds, got {} with body {}",
        absent.status,
        absent.body
    );
    assert_eq!(
        absent.first(POSTURE),
        None,
        "a refused read reports no posture, got {:?}; body {}",
        absent.first(POSTURE),
        absent.body
    );
}
