// SPDX-License-Identifier: CC0-1.0

//! The refusals the two Route 53 CREATE operations answer before anything is
//! stored: the conflicts a hosted zone's namespace cannot hold, the VPC a
//! private zone cannot be created for, and the endpoint a public health check
//! cannot be pointed at.
//!
//! Four rules, each stated by the model and each asserted here over a SET of
//! inputs rather than over one request:
//!
//! 1. A VPC resolves one DNS name through ONE private hosted zone, so a create
//!    that would leave a VPC carrying two zones of one name is refused
//!    (`ConflictingDomainExists`, HTTP 400). The same name on ANOTHER VPC is a
//!    namespace of its own and is served.
//! 2. A private hosted zone is created for a VPC of the calling ACCOUNT, and a
//!    VPC belongs to the Region it was created in, so the `(VPCId, VPCRegion)`
//!    pair is resolved against the account's own Amazon EC2 inventory and a pair
//!    that resolves to no VPC is refused (`InvalidVPCId`, HTTP 400).
//! 3. Every hosted zone in a reusable delegation set shares its four name
//!    servers, so a zone whose name overlaps one already in the set — the same
//!    name, or one inside the other — is refused (`ConflictingDomainExists`,
//!    HTTP 400). A name that overlaps nothing in the set, and the same name in
//!    ANOTHER set, are served.
//! 4. A health check with a PUBLIC endpoint is probed from the internet, so the
//!    address it names has to be globally routable unicast: "Route 53 can't
//!    check the health of endpoints for which the IP address is in local,
//!    private, non-routable, or multicast ranges"
//!    (`HealthCheckConfig$IPAddress`), and such an address is refused
//!    (`InvalidInput`, HTTP 400).
//!
//! Every test drives the service through the real router, using the SAME harness
//! the sibling hosted-zone suites use, so what is asserted is the HTTP/restXml
//! behaviour a Route 53 client sees.

use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{call, create_zone_body, router_holding_vpcs, Reply};
use crate::reusable_delegation_sets::{bare_set_id, create_set, set_of};
use crate::vpc_associations::{bare_zone_id, create_zone, vpc_block, HOME_REGION};

/// The `Error/Message` of a refusal, or a panic naming the case.
fn message_of(reply: &Reply, case: &str) -> String {
    reply
        .first("Error/Message")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the refusal must carry a message; body {}",
                reply.body
            )
        })
        .to_string()
}

/// The bare (`Z…`) ids `ListHostedZones` reports, in document order.
async fn listed_zone_ids(router: &MultiServiceRouter) -> Vec<String> {
    let reply = call(router, "GET", "/2013-04-01/hostedzone", "").await;
    assert_eq!(
        reply.status, 200,
        "ListHostedZones must answer 200, got {} with body {}",
        reply.status, reply.body
    );
    reply
        .all("HostedZone/Id")
        .into_iter()
        .map(|id| id.trim_start_matches("/hostedzone/").to_string())
        .collect()
}

/// A private-zone `HostedZoneConfig` + `VPC` block.
fn private_config(vpc_id: &str, region: &str) -> String {
    format!(
        "<HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>{}",
        vpc_block(Some(vpc_id), Some(region))
    )
}

// ---------------------------------------------------------------------------
// Rule 1: one VPC resolves one name through one zone
// ---------------------------------------------------------------------------

/// The VPC the first private zone of rule 1 is created for.
const HELD_VPC: &str = "vpc-0a1b2c3d";
/// A second VPC of the account, which carries a namespace of its own.
const OTHER_HELD_VPC: &str = "vpc-1a2b3c4d";

/// One create asked for after a private zone already serves `shared.example.com`
/// for [`HELD_VPC`]: the name and the VPC asked for, and the status expected.
struct ConflictRow {
    case: &'static str,
    name: &'static str,
    vpc_id: &'static str,
    status: u16,
}

/// The rows differ along the two axes the rule generalises over: how the
/// requested name relates to the name the VPC already resolves (the same name,
/// the same name spelled with the root dot, the same name in another case, a
/// name inside it, and an unrelated name), and whether the VPC is the one that
/// already carries the name.
const CONFLICT_ROWS: &[ConflictRow] = &[
    ConflictRow {
        case: "the same name on the same VPC",
        name: "shared.example.com",
        vpc_id: HELD_VPC,
        status: 400,
    },
    ConflictRow {
        case: "the same name spelled with the root dot, on the same VPC",
        name: "shared.example.com.",
        vpc_id: HELD_VPC,
        status: 400,
    },
    ConflictRow {
        case: "the same name in another case, on the same VPC",
        name: "SHARED.Example.COM",
        vpc_id: HELD_VPC,
        status: 400,
    },
    ConflictRow {
        case: "the same name on another VPC of the account",
        name: "shared.example.com",
        vpc_id: OTHER_HELD_VPC,
        status: 201,
    },
    ConflictRow {
        case: "a name inside the first zone's, on the same VPC",
        name: "team.shared.example.com",
        vpc_id: HELD_VPC,
        status: 201,
    },
    ConflictRow {
        case: "an unrelated name on the same VPC",
        name: "other.example.com",
        vpc_id: HELD_VPC,
        status: 201,
    },
];

#[tokio::test]
async fn a_second_private_zone_of_one_name_on_one_vpc_is_refused() {
    let router = router_holding_vpcs(&[(HELD_VPC, HOME_REGION), (OTHER_HELD_VPC, HOME_REGION)]);
    let first = create_zone(
        &router,
        "shared.example.com",
        "conflict-first",
        &private_config(HELD_VPC, HOME_REGION),
    )
    .await;
    assert_eq!(
        first.status, 201,
        "the first private zone must be created, got {} with body {}",
        first.status, first.body
    );
    let first_id = bare_zone_id(&first);

    for (index, row) in CONFLICT_ROWS.iter().enumerate() {
        let before = listed_zone_ids(&router).await;
        let reply = create_zone(
            &router,
            row.name,
            &format!("conflict-{index}"),
            &private_config(row.vpc_id, HOME_REGION),
        )
        .await;
        assert_eq!(
            reply.status, row.status,
            "case {:?}: expected HTTP {}, got {} with body {}",
            row.case, row.status, reply.status, reply.body
        );
        let after = listed_zone_ids(&router).await;
        if row.status == 400 {
            assert_eq!(
                reply.error_code(),
                "ConflictingDomainExists",
                "case {:?}: expected ConflictingDomainExists, got body {}",
                row.case,
                reply.body
            );
            // The sentence names the VPC and the Region the request sent and the
            // zone of the account that already holds that VPC under the name.
            let expected = format!(
                "The VPC {} in region {HOME_REGION} has already been associated with the hosted \
                 zone {first_id} with the same domain name.",
                row.vpc_id
            );
            let got = message_of(&reply, row.case);
            assert_eq!(
                got, expected,
                "case {:?}: expected message {expected:?}, got {got:?}",
                row.case
            );
            assert_eq!(
                after, before,
                "case {:?}: a refused create must persist no zone",
                row.case
            );
        } else {
            assert_eq!(
                after.len(),
                before.len() + 1,
                "case {:?}: an accepted create must persist exactly one zone, got {after:?} \
                 after {before:?}",
                row.case
            );
        }
    }

    // The zone that held the VPC first is untouched by every refusal.
    let read = call(
        &router,
        "GET",
        &format!("/2013-04-01/hostedzone/{first_id}"),
        "",
    )
    .await;
    assert_eq!(
        read.first("VPCs/VPC/VPCId"),
        Some(HELD_VPC),
        "the first zone must still hold the VPC it was created with; body {}",
        read.body
    );
}

// ---------------------------------------------------------------------------
// Rule 2: the VPC has to be one the account holds, in the Region it is in
// ---------------------------------------------------------------------------

/// A VPC of the account in a Region of its own, so one row can ask about it
/// under the WRONG Region.
const ELSEWHERE_VPC: (&str, &str) = ("vpc-00112233445566778", "eu-west-1");

/// One private-zone create whose VPC the account does not hold: the pair asked
/// for, and why it resolves to no VPC.
struct UnknownVpcRow {
    case: &'static str,
    vpc_id: &'static str,
    region: &'static str,
}

/// The rows differ along WHY the pair names no VPC of the account: an id of the
/// 17-character form nothing created, an id of the 8-character form nothing
/// created, a VPC of the account named under another Region, and a VPC of the
/// account named under the Region a DIFFERENT VPC of it is in. Each Region is a
/// member of the modelled `VPCRegion` enum
/// (smithy_query(query="shape",shape="VPCRegion")).
const UNKNOWN_VPC_ROWS: &[UnknownVpcRow] = &[
    UnknownVpcRow {
        case: "a 17-character id the inventory never held",
        vpc_id: "vpc-0123456789abcdef0",
        region: HOME_REGION,
    },
    UnknownVpcRow {
        case: "an 8-character id the inventory never held",
        vpc_id: "vpc-feedface",
        region: HOME_REGION,
    },
    UnknownVpcRow {
        case: "a VPC of the account, named under another Region",
        vpc_id: ELSEWHERE_VPC.0,
        region: "ap-southeast-2",
    },
    UnknownVpcRow {
        case: "a VPC of the account, named under the Region another of its VPCs is in",
        vpc_id: ELSEWHERE_VPC.0,
        region: HOME_REGION,
    },
];

#[tokio::test]
async fn a_private_zone_is_refused_for_a_vpc_the_account_does_not_hold() {
    let router = router_holding_vpcs(&[(HELD_VPC, HOME_REGION), ELSEWHERE_VPC]);

    for (index, row) in UNKNOWN_VPC_ROWS.iter().enumerate() {
        let before = listed_zone_ids(&router).await;
        let reply = create_zone(
            &router,
            "unknown-vpc.example.com",
            &format!("unknown-vpc-{index}"),
            &private_config(row.vpc_id, row.region),
        )
        .await;
        assert_eq!(
            reply.status, 400,
            "case {:?}: expected HTTP 400, got {} with body {}",
            row.case, reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "InvalidVPCId",
            "case {:?}: expected InvalidVPCId, got body {}",
            row.case,
            reply.body
        );
        // Both values echo the request: that pair is what resolved to no VPC.
        let expected = format!(
            "The VPC: {} in region {} that you provided is not authorized to make the \
             association.",
            row.vpc_id, row.region
        );
        let got = message_of(&reply, row.case);
        assert_eq!(
            got, expected,
            "case {:?}: expected message {expected:?}, got {got:?}",
            row.case
        );
        assert_eq!(
            listed_zone_ids(&router).await,
            before,
            "case {:?}: a refused create must persist no zone",
            row.case
        );
        // Nor is the zone reachable by the name the refused create asked for.
        let by_name = call(
            &router,
            "GET",
            "/2013-04-01/hostedzonesbyname?dnsname=unknown-vpc.example.com",
            "",
        )
        .await;
        assert!(
            by_name.all("HostedZone/Name").is_empty(),
            "case {:?}: a refused create leaves the name naming no zone, got {:?}; body {}",
            row.case,
            by_name.all("HostedZone/Name"),
            by_name.body
        );
    }

    // The contrast: each held pair IS served, so the refusals above are about
    // the pair and nothing else.
    for (at, (vpc_id, region)) in [(HELD_VPC, HOME_REGION), ELSEWHERE_VPC].iter().enumerate() {
        let served = create_zone(
            &router,
            &format!("held-{at}.example.com"),
            &format!("held-vpc-{at}"),
            &private_config(vpc_id, region),
        )
        .await;
        assert_eq!(
            served.status, 201,
            "case {vpc_id}/{region}: a VPC the account holds must be served, got {} with body {}",
            served.status, served.body
        );
        assert_eq!(
            served.first("VPC/VPCId"),
            Some(*vpc_id),
            "case {vpc_id}/{region}: the create must echo the VPC it associated; body {}",
            served.body
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: one reusable delegation set cannot serve two overlapping names
// ---------------------------------------------------------------------------

/// One create asked for after `apex.example.com` already lives in the set: the
/// name and whether it is asked for in the SAME set, and the status expected.
struct SetConflictRow {
    case: &'static str,
    name: &'static str,
    /// Whether the create names the set the first zone was created in; the other
    /// set otherwise.
    same_set: bool,
    status: u16,
}

/// The rows differ along how the requested name relates to the name the set
/// already serves — the same name, the same name spelled with the root dot, the
/// same name in another case, a name INSIDE it, the name it is inside, and an
/// unrelated name — and along which set is asked for.
const SET_CONFLICT_ROWS: &[SetConflictRow] = &[
    SetConflictRow {
        case: "the same name in the same set",
        name: "apex.example.com",
        same_set: true,
        status: 400,
    },
    SetConflictRow {
        case: "the same name spelled with the root dot, in the same set",
        name: "apex.example.com.",
        same_set: true,
        status: 400,
    },
    SetConflictRow {
        case: "the same name in another case, in the same set",
        name: "APEX.Example.com",
        same_set: true,
        status: 400,
    },
    SetConflictRow {
        case: "a child of that name, in the same set",
        name: "test.apex.example.com",
        same_set: true,
        status: 400,
    },
    SetConflictRow {
        case: "the parent of that name, in the same set",
        name: "example.com",
        same_set: true,
        status: 400,
    },
    SetConflictRow {
        case: "an unrelated name in the same set",
        name: "unrelated.example.net",
        same_set: true,
        status: 201,
    },
    SetConflictRow {
        case: "the same name in another set",
        name: "apex.example.com",
        same_set: false,
        status: 201,
    },
];

/// Create a reusable delegation set and answer its bare (`N…`) id.
async fn set_id_of(router: &MultiServiceRouter, reference: &str) -> String {
    let created = create_set(router, reference, None).await;
    assert_eq!(
        created.status, 201,
        "expected 201 from CreateReusableDelegationSet, got {} with body {}",
        created.status, created.body
    );
    bare_set_id(&set_of(&created, reference).id).to_string()
}

/// A `CreateHostedZone` body naming `set_id` as its `DelegationSetId`.
fn zone_in_set_body(name: &str, reference: &str, set_id: &str) -> String {
    create_zone_body(name, reference, "").replace(
        "</CreateHostedZoneRequest>",
        &format!("<DelegationSetId>{set_id}</DelegationSetId></CreateHostedZoneRequest>"),
    )
}

#[tokio::test]
async fn a_second_zone_of_one_name_in_one_delegation_set_is_refused() {
    let router = router_holding_vpcs(&[]);
    let set = set_id_of(&router, "conflict-set").await;
    let other_set = set_id_of(&router, "conflict-other-set").await;

    let first = call(
        &router,
        "POST",
        "/2013-04-01/hostedzone",
        &zone_in_set_body("apex.example.com", "set-conflict-first", &set),
    )
    .await;
    assert_eq!(
        first.status, 201,
        "the first zone in the set must be created, got {} with body {}",
        first.status, first.body
    );

    for (index, row) in SET_CONFLICT_ROWS.iter().enumerate() {
        let asked = if row.same_set { &set } else { &other_set };
        let before = listed_zone_ids(&router).await;
        let reply = call(
            &router,
            "POST",
            "/2013-04-01/hostedzone",
            &zone_in_set_body(row.name, &format!("set-conflict-{index}"), asked),
        )
        .await;
        assert_eq!(
            reply.status, row.status,
            "case {:?}: expected HTTP {}, got {} with body {}",
            row.case, row.status, reply.status, reply.body
        );
        let after = listed_zone_ids(&router).await;
        if row.status == 400 {
            assert_eq!(
                reply.error_code(),
                "ConflictingDomainExists",
                "case {:?}: expected ConflictingDomainExists, got body {}",
                row.case,
                reply.body
            );
            // The set and the name the request asked for, each as it spelled them.
            let expected = format!(
                "Cannot create hosted zone with DelegationSetId DelegationSetId:{asked} as the \
                 DNSName {} conflicts with existing ones sharing the delegation set",
                row.name
            );
            let got = message_of(&reply, row.case);
            assert_eq!(
                got, expected,
                "case {:?}: expected message {expected:?}, got {got:?}",
                row.case
            );
            assert_eq!(
                after, before,
                "case {:?}: a refused create must persist no zone",
                row.case
            );
        } else {
            assert_eq!(
                after.len(),
                before.len() + 1,
                "case {:?}: an accepted create must persist exactly one zone, got {after:?} \
                 after {before:?}",
                row.case
            );
        }
    }

    // A zone of that name in NO set at all is served too: the conflict is a
    // property of the shared name servers, not of the name.
    let outside = create_zone(&router, "apex.example.com", "set-conflict-outside", "").await;
    assert_eq!(
        outside.status, 201,
        "a zone of the same name in no delegation set must be served, got {} with body {}",
        outside.status, outside.body
    );
}

// ---------------------------------------------------------------------------
// Rule 4: a public health check reaches a routable address
// ---------------------------------------------------------------------------

/// What a health check's address is refused for, which decides the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Served: the address is globally routable unicast.
    Served,
    /// Refused as an address reserved for PRIVATE use.
    Private,
    /// Refused as an address that is not routable unicast at all.
    Forbidden,
}

/// One address a health check is pointed at, and what the service answers.
struct AddressRow {
    case: &'static str,
    address: &'static str,
    verdict: Verdict,
}

/// The rows walk the special-use ranges the member's own documentation points
/// at — RFC 1918 private use, RFC 5735 special-use IPv4 (this network,
/// loopback, link-local, multicast, the reserved block and the broadcast
/// address), RFC 6598's shared address space, and RFC 5156 special-use IPv6
/// (the unique-local prefix, loopback, the unspecified address, link-local and
/// multicast) — each on an address the issue did not cite, beside the addresses
/// that ARE routable, the model's own IPv4 and IPv6 examples among them.
const ADDRESS_ROWS: &[AddressRow] = &[
    AddressRow {
        case: "an RFC 1918 10/8 address",
        address: "10.0.0.1",
        verdict: Verdict::Private,
    },
    AddressRow {
        case: "an RFC 1918 172.16/12 address",
        address: "172.20.13.7",
        verdict: Verdict::Private,
    },
    AddressRow {
        case: "an RFC 1918 192.168/16 address",
        address: "192.168.1.10",
        verdict: Verdict::Private,
    },
    AddressRow {
        case: "the last address of the 172.16/12 block",
        address: "172.31.255.254",
        verdict: Verdict::Private,
    },
    AddressRow {
        case: "the address just past the 172.16/12 block",
        address: "172.32.0.1",
        verdict: Verdict::Served,
    },
    AddressRow {
        case: "the address just before the 172.16/12 block",
        address: "172.15.255.254",
        verdict: Verdict::Served,
    },
    AddressRow {
        case: "a loopback address",
        address: "127.0.0.1",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "another address of the loopback block",
        address: "127.53.0.9",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "a link-local address",
        address: "169.254.169.254",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "an address of this network",
        address: "0.0.0.0",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "an address of the shared address space",
        address: "100.64.1.2",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "a multicast address",
        address: "224.0.0.251",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "an address of the reserved block",
        address: "240.1.2.3",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "the broadcast address",
        address: "255.255.255.255",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "a routable IPv4 address",
        address: "198.51.100.7",
        verdict: Verdict::Served,
    },
    AddressRow {
        case: "the IPv4 address the member's documentation gives as an example",
        address: "192.0.2.44",
        verdict: Verdict::Served,
    },
    AddressRow {
        case: "a unique-local IPv6 address",
        address: "fd00::1234",
        verdict: Verdict::Private,
    },
    AddressRow {
        case: "the IPv6 loopback address",
        address: "::1",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "the unspecified IPv6 address",
        address: "::",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "a link-local IPv6 address",
        address: "fe80::1",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "an IPv6 multicast address",
        address: "ff02::2",
        verdict: Verdict::Forbidden,
    },
    AddressRow {
        case: "the IPv6 address the member's documentation gives as an example",
        address: "2001:db8:85a3::abcd:1:2345",
        verdict: Verdict::Served,
    },
];

/// The sentence the service refuses `address` with, for a row that is refused.
fn address_refusal(address: &str, verdict: Verdict) -> String {
    match verdict {
        Verdict::Private => format!(
            "Invalid parameter : PrivateIP supplied for a non private endpoint health check: \
             {address}"
        ),
        Verdict::Forbidden => {
            let family = if address.contains(':') { "IPv6" } else { "IPv4" };
            format!("{family} address {address} is forbidden")
        }
        Verdict::Served => unreachable!("a served address has no refusal"),
    }
}

/// A `CreateHealthCheck` body for an HTTP check on `members`.
fn create_health_check_body(reference: &str, members: &str) -> String {
    format!(
        "<CreateHealthCheckRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
         <CallerReference>{reference}</CallerReference>\
         <HealthCheckConfig><Type>HTTP</Type><Port>80</Port><ResourcePath>/</ResourcePath>\
         {members}</HealthCheckConfig></CreateHealthCheckRequest>"
    )
}

/// The health check ids `ListHealthChecks` reports, in document order.
async fn listed_health_check_ids(router: &MultiServiceRouter) -> Vec<String> {
    let reply = call(router, "GET", "/2013-04-01/healthcheck", "").await;
    assert_eq!(
        reply.status, 200,
        "ListHealthChecks must answer 200, got {} with body {}",
        reply.status, reply.body
    );
    reply
        .all("HealthCheck/Id")
        .into_iter()
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn a_public_health_check_takes_only_a_routable_address() {
    let router = router_holding_vpcs(&[]);

    for (index, row) in ADDRESS_ROWS.iter().enumerate() {
        let before = listed_health_check_ids(&router).await;
        let reply = call(
            &router,
            "POST",
            "/2013-04-01/healthcheck",
            &create_health_check_body(
                &format!("address-{index}"),
                &format!("<IPAddress>{}</IPAddress>", row.address),
            ),
        )
        .await;
        let expected_status = if row.verdict == Verdict::Served { 201 } else { 400 };
        assert_eq!(
            reply.status, expected_status,
            "case {:?} ({}): expected HTTP {expected_status}, got {} with body {}",
            row.case, row.address, reply.status, reply.body
        );
        let after = listed_health_check_ids(&router).await;
        if row.verdict == Verdict::Served {
            assert_eq!(
                after.len(),
                before.len() + 1,
                "case {:?} ({}): an accepted create must persist exactly one health check, got \
                 {after:?} after {before:?}",
                row.case,
                row.address
            );
            continue;
        }
        assert_eq!(
            reply.error_code(),
            "InvalidInput",
            "case {:?} ({}): expected InvalidInput, got body {}",
            row.case,
            row.address,
            reply.body
        );
        let expected = address_refusal(row.address, row.verdict);
        let got = message_of(&reply, row.case);
        assert_eq!(
            got, expected,
            "case {:?} ({}): expected message {expected:?}, got {got:?}",
            row.case, row.address
        );
        assert_eq!(
            after, before,
            "case {:?} ({}): a refused create must persist no health check",
            row.case, row.address
        );
    }

    // A check that names no address at all resolves its
    // `FullyQualifiedDomainName` instead, so there is no address to hold to this
    // rule and the create is served.
    let by_name = call(
        &router,
        "POST",
        "/2013-04-01/healthcheck",
        &create_health_check_body(
            "by-name",
            "<FullyQualifiedDomainName>www.example.com</FullyQualifiedDomainName>",
        ),
    )
    .await;
    assert_eq!(
        by_name.status, 201,
        "a health check on a public FQDN must be served, got {} with body {}",
        by_name.status, by_name.body
    );
}

#[tokio::test]
async fn an_update_cannot_repoint_a_public_health_check_at_an_unroutable_address() {
    let router = router_holding_vpcs(&[]);
    let created = call(
        &router,
        "POST",
        "/2013-04-01/healthcheck",
        &create_health_check_body("repoint", "<IPAddress>198.51.100.8</IPAddress>"),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "the health check must be created, got {} with body {}",
        created.status, created.body
    );
    let id = created
        .first("HealthCheck/Id")
        .unwrap_or_else(|| panic!("the create must answer the id; body {}", created.body))
        .to_string();

    // The same rule on the update that replaces the address: one row per refusal
    // class, plus a routable address the update does accept.
    for row in ADDRESS_ROWS {
        let reply = call(
            &router,
            "POST",
            &format!("/2013-04-01/healthcheck/{id}"),
            &format!(
                "<UpdateHealthCheckRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
                 <IPAddress>{}</IPAddress></UpdateHealthCheckRequest>",
                row.address
            ),
        )
        .await;
        let expected_status = if row.verdict == Verdict::Served { 200 } else { 400 };
        assert_eq!(
            reply.status, expected_status,
            "case {:?} ({}): expected HTTP {expected_status} from UpdateHealthCheck, got {} with \
             body {}",
            row.case, row.address, reply.status, reply.body
        );
        let read = call(&router, "GET", &format!("/2013-04-01/healthcheck/{id}"), "").await;
        let held = read.first("HealthCheckConfig/IPAddress").unwrap_or("");
        if row.verdict == Verdict::Served {
            assert_eq!(
                held, row.address,
                "case {:?}: an accepted update must leave the health check on the new address; \
                 body {}",
                row.case, read.body
            );
            continue;
        }
        let expected = address_refusal(row.address, row.verdict);
        let got = message_of(&reply, row.case);
        assert_eq!(
            got, expected,
            "case {:?} ({}): expected message {expected:?}, got {got:?}",
            row.case, row.address
        );
        assert_ne!(
            held, row.address,
            "case {:?}: a refused update must leave the address alone; body {}",
            row.case, read.body
        );
    }
}
