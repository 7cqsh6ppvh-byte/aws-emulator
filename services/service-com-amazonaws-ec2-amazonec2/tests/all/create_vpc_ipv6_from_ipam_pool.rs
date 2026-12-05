// SPDX-License-Identifier: CC0-1.0

//! A VPC whose IPv6 CIDR block comes OUT OF AN IPAM POOL, driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! THE RULES under test:
//!
//! 1. THE POOL IS RESOLVED BEFORE ANYTHING ELSE. "The ID of an IPv6 IPAM pool which will be
//!    used to allocate this VPC an IPv6 CIDR" (`CreateVpcRequest$Ipv6IpamPoolId`): an id the
//!    account holds no pool for names a pool nothing could allocate from, so the request is
//!    refused with the IPAM pool's own not-found class — never with a server fault and never
//!    with a success.
//! 2. THE BLOCK COMES OUT OF THE POOL'S SPACE. The request names the block or the SIZE of one
//!    ("the netmask length of the IPv6 CIDR you want to allocate to this VPC from an Amazon VPC
//!    IP Address Manager (IPAM) pool", `$Ipv6NetmaskLength`), and the block then comes out of
//!    the space provisioned to that pool, with the pool reporting the VPC as holding it and
//!    giving the space back when the VPC goes.
//! 3. WHAT THE ASSOCIATION REPORTS ABOUT THE SPACE FOLLOWS FROM THE POOL. "`byoip` or `amazon`
//!    indicates public IP address space … `none` indicates private space"
//!    (`VpcIpv6CidrBlockAssociation$IpSource`) and "public IPv6 addresses are those advertised
//!    on the internet from Amazon Web Services" (`$Ipv6AddressAttribute`) — so a pool of the
//!    PRIVATE scope answers private space and one of the public scope answers the origin its
//!    own `PublicIpSource` names.
//! 4. ONE FACT IS NAMED ONCE, AND A SIZE IS ONE A VPC MAY COVER. The size asks for a block of
//!    a pool, so it asks for nothing without one; a block Amazon chooses, a block of an EC2
//!    address pool and a block of an IPAM pool are three different places the space can come
//!    from, so a request naming two of them has not said which; and a VPC's IPv6 block is
//!    "from /44 to /60 in increments of /4" (the Amazon VPC IPAM User Guide), the bound this
//!    suite walks at each end and one step off it.
//!
//! Each table row is a distinct input along what the rules generalise over — the pool's scope
//! and public IP source, the size asked for, whether the request names the block itself, and
//! which pair of members it combines — so no row is the specification. Every VPC is read back
//! through `DescribeVpcs` and every allocation through `GetIpamPoolAllocations`, so what the
//! create answered is what the store holds.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, emulator, error_code, error_message};
use super::wire::param;

/// The Region every call here is signed for, which is therefore each pool's locale.
const REGION: &str = "us-east-1";

/// The IPv6 space provisioned to the pool every served row allocates out of.
const POOL_SPACE: &str = "2001:db8::/48";

/// The status EC2 answers a refused request with.
const REFUSED: u16 = 400;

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

/// One row of the served table: the case, the pool's scope, the IPv6 members beside the pool,
/// and the `(ipSource, ipv6AddressAttribute)` pair the association must report.
type ServedRow = (
    &'static str,
    Scope,
    Vec<(String, String)>,
    &'static str,
    &'static str,
);

/// One row of the combination table: the case, the members beside `CidrBlock`, and the code
/// the refusal carries.
type CombinationRow = (&'static str, Vec<(String, String)>, &'static str);

/// Which scope a row's pool lives in, and what its public IP source is.
#[derive(Debug, Clone, Copy)]
enum Scope {
    /// The IPAM's private default scope: space that is never advertised.
    Private,
    /// The public default scope, with `PublicIpSource` set to the value named.
    Public(&'static str),
}

/// An IPAM with one IPv6 pool of `scope`, with [`POOL_SPACE`] provisioned to it: the router,
/// the pool id and the IPAM's private default scope (which a row that needs a second pool
/// creates in).
async fn pool_with_space(case: &str, scope: Scope) -> (MultiServiceRouter, String, String) {
    let (router, _engine) = emulator();
    let ipam = ok(
        case,
        &router,
        "CreateIpam",
        &[param("OperatingRegions.1.RegionName", REGION)],
    )
    .await;
    let private_scope = member(case, &ipam, "privateDefaultScopeId");
    let mut params = vec![
        param("AddressFamily", ec2::state::ADDRESS_FAMILY_IPV6),
        param("Locale", REGION),
    ];
    match scope {
        Scope::Private => {
            params.push(param("IpamScopeId", &private_scope));
        }
        Scope::Public(source) => {
            params.push(param(
                "IpamScopeId",
                &member(case, &ipam, "publicDefaultScopeId"),
            ));
            params.push(param("PublicIpSource", source));
        }
    }
    let created = ok(case, &router, "CreateIpamPool", &params).await;
    let pool_id = member(case, &created, "ipamPoolId");
    ok(
        case,
        &router,
        "ProvisionIpamPoolCidr",
        &[param("IpamPoolId", &pool_id), param("Cidr", POOL_SPACE)],
    )
    .await;
    (router, pool_id, private_scope)
}

/// Whether the IPv6 block `inner` sits inside `outer` — the suite's own arithmetic, so what
/// the service chose is judged against the pool's space rather than against its own helpers.
fn within(case: &str, outer: &str, inner: &str) -> bool {
    let bounds = |cidr: &str| -> (u128, u32) {
        let (address, prefix_length) = cidr
            .split_once('/')
            .unwrap_or_else(|| panic!("case {case:?}: {cidr:?} must be a CIDR block"));
        let prefix_length: u32 = prefix_length
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: {cidr:?} must carry a prefix length"));
        let address: ::std::net::Ipv6Addr = address
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: {cidr:?} must be an IPv6 block"));
        (u128::from_be_bytes(address.octets()), prefix_length)
    };
    let (outer_base, outer_length) = bounds(outer);
    let (inner_base, inner_length) = bounds(inner);
    if inner_length < outer_length {
        return false;
    }
    let mask = if outer_length == 0 {
        0
    } else {
        u128::MAX << (128 - outer_length)
    };
    (outer_base & mask) == (inner_base & mask)
}

/// RULE 1: an `Ipv6IpamPoolId` the account holds no pool for refuses the create, with the
/// IPAM pool's own not-found code and the one sentence EC2 words that class with.
///
/// The rows differ along the form of the id — several well-formed ids of the IPAM pool id
/// space that the account holds no pool under.
#[tokio::test]
async fn an_ipv6_ipam_pool_the_account_does_not_hold_refuses_the_create() {
    let case = "an id no pool of the account carries";
    let (router, held, _private_scope) = pool_with_space(case, Scope::Private).await;
    let absent: Vec<String> = vec![
        "ipam-pool-0000000000000000f".to_string(),
        "ipam-pool-0a1b2c3d4e5f60718".to_string(),
        "ipam-pool-00000000000000001".to_string(),
    ];

    for pool_id in absent {
        let case = format!("{case}: {pool_id}");
        let (status, body) = call(
            &router,
            REGION,
            "CreateVpc",
            &[
                param("CidrBlock", "10.0.0.0/16"),
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6NetmaskLength", "56"),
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
            ec2::state::INVALID_IPAM_POOL_ID_NOT_FOUND,
            "case {case:?}: expected {}, got {code:?} in {body}",
            ec2::state::INVALID_IPAM_POOL_ID_NOT_FOUND
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            format!("The ipam-pool ID '{pool_id}' does not exist"),
            "case {case:?}: got {message:?}"
        );
    }

    // The pool the account DOES hold is untouched by every refusal, and still serves a create.
    let served = ok(
        case,
        &router,
        "CreateVpc",
        &[
            param("CidrBlock", "10.0.0.0/16"),
            param("Ipv6IpamPoolId", &held),
            param("Ipv6NetmaskLength", "56"),
        ],
    )
    .await;
    assert!(
        element(&served, "ipv6CidrBlock").is_some(),
        "case {case:?}: the held pool must still serve a create, got {served}"
    );
}

/// RULES 2 and 3: a VPC takes its IPv6 block out of the pool it names, reports where that
/// space came from, and the pool holds the block for as long as the VPC does.
///
/// The rows differ along the pool's scope and public IP source, the size asked for, and
/// whether the request names the block itself instead of a size.
#[tokio::test]
async fn a_vpc_takes_its_ipv6_block_out_of_the_pool_it_names() {
    // (case, the pool's scope, the IPv6 members beside the pool, the ipSource and the address
    //  attribute the association must report)
    let rows: Vec<ServedRow> = vec![
        (
            "a /56 out of a private-scope pool",
            Scope::Private,
            vec![param("Ipv6NetmaskLength", "56")],
            "none",
            "private",
        ),
        (
            "a /60 out of a private-scope pool",
            Scope::Private,
            vec![param("Ipv6NetmaskLength", "60")],
            "none",
            "private",
        ),
        (
            "the whole provisioned block, named by the request",
            Scope::Private,
            vec![param("Ipv6CidrBlock", POOL_SPACE)],
            "none",
            "private",
        ),
        (
            "a /56 out of a public-scope pool of brought-in space",
            Scope::Public("byoip"),
            vec![param("Ipv6NetmaskLength", "56")],
            "byoip",
            "public",
        ),
        (
            "a /60 out of a public-scope pool of Amazon space",
            Scope::Public("amazon"),
            vec![param("Ipv6NetmaskLength", "60")],
            "amazon",
            "public",
        ),
    ];

    for (case, scope, members, ip_source, attribute) in rows {
        let (router, pool_id, _scope) = pool_with_space(case, scope).await;
        let mut params = vec![
            param("CidrBlock", "10.0.0.0/16"),
            param("Ipv6IpamPoolId", &pool_id),
        ];
        params.extend(members.clone());
        let created = ok(case, &router, "CreateVpc", &params).await;
        let vpc_id = member(case, &created, "vpcId");
        let block = member(case, &created, "ipv6CidrBlock");
        assert!(
            within(case, POOL_SPACE, &block),
            "case {case:?}: expected a block inside the pool's space {POOL_SPACE}, got {block}"
        );
        assert_eq!(
            element(&created, "ipSource").as_deref(),
            Some(ip_source),
            "case {case:?}: expected ipSource {ip_source:?}, got {created}"
        );
        assert_eq!(
            element(&created, "ipv6AddressAttribute").as_deref(),
            Some(attribute),
            "case {case:?}: expected ipv6AddressAttribute {attribute:?}, got {created}"
        );
        // An IPAM pool is not an `Ipv6Pool`, so the association names no address pool.
        assert_eq!(
            element(&created, "ipv6Pool"),
            None,
            "case {case:?}: a pool-allocated association names no Ipv6Pool, got {created}"
        );

        // The read reports the same block, so the create answered what the store holds.
        let described = ok(
            case,
            &router,
            "DescribeVpcs",
            &[param("VpcId.1", &vpc_id)],
        )
        .await;
        assert_eq!(
            element(&described, "ipv6CidrBlock").as_deref(),
            Some(block.as_str()),
            "case {case:?}: expected the read to report {block}, got {described}"
        );

        // And the pool reports the VPC as holding that space.
        let held = ok(
            case,
            &router,
            "GetIpamPoolAllocations",
            &[param("IpamPoolId", &pool_id)],
        )
        .await;
        assert!(
            elements(&held, "cidr").contains(&block),
            "case {case:?}: expected the pool to report {block} as allocated, got {held}"
        );
        assert!(
            elements(&held, "resourceId").contains(&vpc_id),
            "case {case:?}: expected the allocation to name {vpc_id}, got {held}"
        );

        // The space goes back when the VPC does, so a later VPC can be given it again.
        ok(case, &router, "DeleteVpc", &[param("VpcId", &vpc_id)]).await;
        let released = ok(
            case,
            &router,
            "GetIpamPoolAllocations",
            &[param("IpamPoolId", &pool_id)],
        )
        .await;
        assert!(
            !elements(&released, "resourceId").contains(&vpc_id),
            "case {case:?}: expected the deleted VPC's allocation to be released, got {released}"
        );
    }
}

/// RULE 4: the combinations a request may not carry, each refused before anything is created.
#[tokio::test]
async fn an_ipv6_request_that_names_one_fact_twice_is_refused() {
    let case = "the combination rules";
    let (router, pool_id, private_scope) = pool_with_space(case, Scope::Private).await;

    // (case, the members beside CidrBlock, the code)
    let rows: Vec<CombinationRow> = vec![
        (
            "a size with no pool to take it from",
            vec![param("Ipv6NetmaskLength", "56")],
            "InvalidParameterCombination",
        ),
        (
            "a pool beside an Amazon-provided block",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("AmazonProvidedIpv6CidrBlock", "true"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "an IPAM pool beside an address pool",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6Pool", "ipv6pool-ec2-0123456789abcdef0"),
                param("Ipv6CidrBlock", POOL_SPACE),
            ],
            "InvalidParameterCombination",
        ),
        (
            "a block and a size at once",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6CidrBlock", POOL_SPACE),
                param("Ipv6NetmaskLength", "56"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "a size no block of the pool's space has",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6NetmaskLength", "44"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a size below the smallest a VPC's IPv6 block may be",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6NetmaskLength", "40"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a size past the largest a VPC's IPv6 block may be",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6NetmaskLength", "64"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a size inside the range but not on its step",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6NetmaskLength", "58"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a block outside the pool's space",
            vec![
                param("Ipv6IpamPoolId", &pool_id),
                param("Ipv6CidrBlock", "2001:db9::/56"),
            ],
            "InvalidParameterValue",
        ),
    ];

    for (row, members, expected_code) in rows {
        let mut params = vec![param("CidrBlock", "10.0.0.0/16")];
        params.extend(members);
        let (status, body) = call(&router, REGION, "CreateVpc", &params).await;
        assert_eq!(
            status, REFUSED,
            "case {row:?}: expected HTTP {REFUSED}, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, expected_code,
            "case {row:?}: expected {expected_code}, got {code:?} in {body}"
        );
    }

    // An IPv4 pool is no pool for an IPv6 block either: the families a pool holds are one.
    let ipv4_pool = member(
        case,
        &ok(
            case,
            &router,
            "CreateIpamPool",
            &[
                param("IpamScopeId", &private_scope),
                param("AddressFamily", ec2::state::ADDRESS_FAMILY_IPV4),
                param("Locale", REGION),
            ],
        )
        .await,
        "ipamPoolId",
    );
    let (status, body) = call(
        &router,
        REGION,
        "CreateVpc",
        &[
            param("CidrBlock", "10.0.0.0/16"),
            param("Ipv6IpamPoolId", &ipv4_pool),
            param("Ipv6NetmaskLength", "56"),
        ],
    )
    .await;
    assert_eq!(
        status, REFUSED,
        "case \"an IPv4 pool for an IPv6 block\": expected HTTP {REFUSED}, got {status} with \
         body {body}"
    );
    let message = error_message(&body);
    assert!(
        message.contains("ipv6IpamPoolId") && message.contains(ec2::state::ADDRESS_FAMILY_IPV6),
        "case \"an IPv4 pool for an IPv6 block\": expected the sentence to name the member and \
         the family, got {message:?}"
    );
}
