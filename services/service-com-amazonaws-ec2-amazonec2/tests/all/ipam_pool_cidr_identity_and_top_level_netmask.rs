// SPDX-License-Identifier: CC0-1.0

//! What a provision of a CIDR to an IPAM pool is REFUSED for when the pool has no space of
//! its own to choose from, and the id the CIDRs it does provision are reported by — driven
//! over `ec2Query` (README.md / OPERATIONS.md "Wire protocol").
//!
//! THE RULES under test:
//!
//! 1. A SIZE ASKS THE SERVICE TO CHOOSE, SO IT NEEDS SPACE TO CHOOSE OUT OF. "Can be used for
//!    provisioning Amazon-provided IPv6 CIDRs to top-level pools and for provisioning CIDRs to
//!    pools with source pools. Cannot be used to provision BYOIP CIDRs to top-level pools"
//!    (`ProvisionIpamPoolCidrRequest$NetmaskLength`) — so a TOP-LEVEL pool with no
//!    Amazon-provided space behind it must be given the range itself, and asking it for a size
//!    is refused as a bad value of that one member, in a sentence naming the pool the request
//!    asked so that a caller provisioning to several pools can tell which one refused.
//! 2. A PROVISIONED CIDR IS REPORTED BY AN ID OF THE EC2 RESOURCE ID FAMILY: the
//!    `ipam-pool-cidr` prefix and one fixed-width run of lowercase hexadecimal digits, as every
//!    other id this service hands out — unique per record, and the same on a read back.
//!
//! The rows differ along what the rules generalise over: the pool's family and scope, the size
//! asked for, and the family, size and spelling of the ranges a served provision is given.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, emulator, error_code, error_message};
use super::wire::{is_hex_id, is_long_id, param};

/// The Region every call here is signed for, which is therefore each pool's locale.
const REGION: &str = "us-east-1";

/// The status EC2 answers a refused request with.
const REFUSED: u16 = 400;

/// How many hexadecimal digits an `IpamPoolCidr$IpamPoolCidrId` carries after its prefix,
/// written out here rather than read off the service, so a change to the width the service
/// mints fails this suite instead of being re-asserted by it: the width of an EC2 resource id.
const POOL_CIDR_ID_DIGITS: usize = 17;

/// One call that has to succeed, and the body it answered.
async fn ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// An IPAM, as the ids a row needs out of it.
struct Ipam {
    private_scope: String,
    public_scope: String,
}

/// Create an IPAM and answer its default scopes.
async fn ipam(case: &str, router: &MultiServiceRouter) -> Ipam {
    let body = ok(
        case,
        router,
        "CreateIpam",
        &[param("OperatingRegions.1.RegionName", REGION)],
    )
    .await;
    Ipam {
        private_scope: member(case, &body, "privateDefaultScopeId"),
        public_scope: member(case, &body, "publicDefaultScopeId"),
    }
}

/// Create one pool in `scope` of `family`, with `extra` beside it.
async fn pool(
    case: &str,
    router: &MultiServiceRouter,
    scope: &str,
    family: &str,
    extra: &[(String, String)],
) -> String {
    let mut params = vec![
        param("IpamScopeId", scope),
        param("AddressFamily", family),
        param("Locale", REGION),
    ];
    params.extend_from_slice(extra);
    let created = ok(case, router, "CreateIpamPool", &params).await;
    member(case, &created, "ipamPoolId")
}

/// RULE 1: a TOP-LEVEL pool with no Amazon-provided space asked for a SIZE is refused as a bad
/// value of that member, in AWS's sentence naming the pool.
///
/// The rows differ along the pool's family and scope, the public IP source it carries and the
/// size asked for — and the control row is a pool WITHIN another, which the same request
/// serves, because that pool has its source pool's space to choose out of.
#[tokio::test]
async fn a_top_level_pool_with_no_amazon_space_is_told_to_name_the_cidr() {
    // (case, whether the pool is in the public scope, the family, the public IP source, the
    //  size asked for)
    let rows: Vec<(&str, bool, &str, Option<&str>, &str)> = vec![
        (
            "an IPv4 pool of the private scope",
            false,
            ec2::state::ADDRESS_FAMILY_IPV4,
            None,
            "24",
        ),
        (
            "an IPv4 pool of the private scope asked for one address",
            false,
            ec2::state::ADDRESS_FAMILY_IPV4,
            None,
            "32",
        ),
        (
            "an IPv4 pool of the public scope, of brought-in space",
            true,
            ec2::state::ADDRESS_FAMILY_IPV4,
            Some(ec2::state::IPAM_POOL_PUBLIC_IP_SOURCE_BYOIP),
            "22",
        ),
    ];

    for (case, public, family, source, netmask_length) in rows {
        let (router, _engine) = emulator();
        let home = ipam(case, &router).await;
        let scope = if public {
            home.public_scope.clone()
        } else {
            home.private_scope.clone()
        };
        let extra: Vec<(String, String)> = source
            .map(|source| vec![param("PublicIpSource", source)])
            .unwrap_or_default();
        let pool_id = pool(case, &router, &scope, family, &extra).await;

        let (status, body) = call(
            &router,
            REGION,
            "ProvisionIpamPoolCidr",
            &[
                param("IpamPoolId", &pool_id),
                param("NetmaskLength", netmask_length),
            ],
        )
        .await;
        assert_eq!(
            status, REFUSED,
            "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code,
            ec2::state::INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {}, got {code:?} in {body}",
            ec2::state::INVALID_PARAMETER_VALUE
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            format!(
                "The request cannot contain Netmask Length for {pool_id}. A top-level pool \
                 without amazon PublicIpSource must use an explicit CIDR."
            ),
            "case {case:?}: got {message:?}"
        );

        // Nothing was stored for the refused request, and naming the range itself serves.
        let held = ok(
            case,
            &router,
            "GetIpamPoolCidrs",
            &[param("IpamPoolId", &pool_id)],
        )
        .await;
        assert!(
            elements(&held, "cidr").is_empty(),
            "case {case:?}: a refused provision stores nothing, got {held}"
        );
        let range = if family == ec2::state::ADDRESS_FAMILY_IPV6 {
            "2001:db8::/48"
        } else {
            "10.100.0.0/16"
        };
        let served = ok(
            case,
            &router,
            "ProvisionIpamPoolCidr",
            &[param("IpamPoolId", &pool_id), param("Cidr", range)],
        )
        .await;
        assert_eq!(
            element(&served, "cidr").as_deref(),
            Some(range),
            "case {case:?}: naming the range itself must serve, got {served}"
        );

        // And a pool WITHIN that one IS served a size: it has the source pool's space.
        let child = pool(
            case,
            &router,
            &scope,
            family,
            &[param("SourceIpamPoolId", &pool_id)],
        )
        .await;
        let chosen = ok(
            case,
            &router,
            "ProvisionIpamPoolCidr",
            &[
                param("IpamPoolId", &child),
                param("NetmaskLength", netmask_length),
            ],
        )
        .await;
        assert_eq!(
            element(&chosen, "netmaskLength").as_deref(),
            Some(netmask_length),
            "case {case:?}: a child pool is served the size it asked for, got {chosen}"
        );
    }
}

/// RULE 2: every provisioned CIDR is reported by an id of the EC2 resource id family, unique
/// per record and the same on a read back.
///
/// The rows differ along the family, the size and the spelling of the ranges provisioned,
/// which is what the minted id has to be independent of.
#[tokio::test]
async fn a_provisioned_cidr_is_reported_by_a_resource_id() {
    let rows: [(&str, &str, &[&str]); 3] = [
        (
            "two IPv4 ranges of different sizes",
            ec2::state::ADDRESS_FAMILY_IPV4,
            &["10.30.0.0/16", "192.0.2.0/24"],
        ),
        (
            "one IPv6 range",
            ec2::state::ADDRESS_FAMILY_IPV6,
            &["2001:db8::/32"],
        ),
        (
            "three IPv4 ranges, the last spelled with host bits set",
            ec2::state::ADDRESS_FAMILY_IPV4,
            &["10.31.0.0/16", "10.32.0.0/24", "10.33.0.7/24"],
        ),
    ];

    for (case, family, ranges) in rows {
        let (router, _engine) = emulator();
        let home = ipam(case, &router).await;
        let pool_id = pool(case, &router, &home.private_scope, family, &[]).await;
        let mut minted: Vec<String> = Vec::new();
        for range in ranges {
            let body = ok(
                case,
                &router,
                "ProvisionIpamPoolCidr",
                &[param("IpamPoolId", &pool_id), param("Cidr", range)],
            )
            .await;
            let id = member(case, &body, "ipamPoolCidrId");
            assert!(
                is_hex_id(
                    ec2::state::IPAM_POOL_CIDR_ID_PREFIX,
                    &id,
                    POOL_CIDR_ID_DIGITS
                ),
                "case {case:?}: expected {range} to be reported by an id of \
                 {POOL_CIDR_ID_DIGITS} hexadecimal digits under the \
                 {} prefix, got {id:?}",
                ec2::state::IPAM_POOL_CIDR_ID_PREFIX
            );
            assert!(
                is_long_id(ec2::state::IPAM_POOL_CIDR_ID_PREFIX, &id),
                "case {case:?}: expected an id of the EC2 resource id form for {range}, got \
                 {id:?}"
            );
            assert!(
                !minted.contains(&id),
                "case {case:?}: expected a fresh id for {range}, got {id:?}, which this store \
                 had already minted ({minted:?})"
            );
            minted.push(id);
        }

        // The ids a read reports are the ids the provisions answered, so a client that kept
        // one can still find its range.
        let held = ok(
            case,
            &router,
            "GetIpamPoolCidrs",
            &[param("IpamPoolId", &pool_id)],
        )
        .await;
        let mut reported = elements(&held, "ipamPoolCidrId");
        reported.sort();
        let mut expected = minted.clone();
        expected.sort();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the read to report the ids the provisions answered, got \
             {held}"
        );
    }
}
