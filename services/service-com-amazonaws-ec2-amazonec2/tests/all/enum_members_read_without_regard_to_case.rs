// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the modelled enum members this service reads WITHOUT REGARD TO ASCII
//! CASE, driven over the wire the service speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`, answered
//! with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a member this service reads WITHOUT REGARD TO ASCII CASE
//! (`crate::state::CASE_INSENSITIVE_MEMBERS`, keyed by the input shape AND the member) is read
//! as the value it SPELLS, whatever ASCII case it is spelled in, so a request carrying a
//! declared value in another case is SERVED rather than refused at the boundary — and the
//! resource the call leaves behind reports that value in the ONE spelling the model declares,
//! so a later read of it cannot show a spelling the model does not have. A value that is no
//! declared value in ANY case is still refused, and so is a declared value in another case
//! under a member read STRICTLY, which is what keeps the reading per member rather than a
//! rewrite of every enum of this model.
//!
//! The rows of each table differ along what the rule generalises over: which member carries
//! the value (an IPAM pool's address family, a network ACL rule's action), which of the
//! member's declared values is asked for, which case it is spelled in, which of the two
//! operations that write a network ACL rule the request names, and whether the pool the
//! family belongs to is a top-level one or a child of another pool.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The code the boundary's constraint walk answers a value outside a declared enum catalog
/// with, which is what a member read with the strict reading still earns.
const BOUNDARY_ENUM_VIOLATION: &str = "ValidationError";

/// One `(name, value)` request member.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call of `action` that must have been served, and the body it answered.
async fn served(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The IPAM a row creates, with the private scope a pool is created in.
async fn create_ipam(case: &str, router: &MultiServiceRouter) -> String {
    let body = served(
        case,
        router,
        "CreateIpam",
        &[p("OperatingRegion.1.RegionName", REGION)],
    )
    .await;
    element(&body, "privateDefaultScopeId")
        .unwrap_or_else(|| panic!("case {case:?}: the created IPAM reports a private scope"))
}

// ---------------------------------------------------------------------------
// An IPAM pool's address family
// ---------------------------------------------------------------------------

/// `CreateIpamPool` reads its `AddressFamily` without regard to ASCII case: a request spelling
/// a declared family in any case creates the pool, and the pool REPORTS the declared spelling.
#[tokio::test]
async fn an_ipam_pool_address_family_is_read_without_regard_to_case() {
    let (router, _engine) = super::ec2_query::emulator();
    let scope = create_ipam("an address family in another case", &router).await;

    // Rows: each declared family (`smithy_query(query="shape",shape="AddressFamily")` gives
    // `[ipv4, ipv6]`) spelled as declared, upper-cased and mixed — which is what the reading
    // generalises over — with the declared spelling every one of them must be stored as.
    let rows = [
        ("ipv4", "ipv4"),
        ("IPV4", "ipv4"),
        ("IPv4", "ipv4"),
        ("ipv6", "ipv6"),
        ("IPV6", "ipv6"),
        ("iPv6", "ipv6"),
    ];
    for (spelled, declared) in rows {
        let case = format!("an IPAM pool asked for as {spelled:?}");
        let body = served(
            &case,
            &router,
            "CreateIpamPool",
            &[p("IpamScopeId", &scope), p("AddressFamily", spelled)],
        )
        .await;
        let reported = element(&body, "addressFamily");
        assert_eq!(
            reported.as_deref(),
            Some(declared),
            "case {case:?}: expected the pool to report the declared spelling \
             {declared:?}, got {reported:?}"
        );
        // And a READ of the same pool reports it the same way, so what the create answered is
        // what the store holds rather than an echo of the request.
        let pool_id = element(&body, "ipamPoolId")
            .unwrap_or_else(|| panic!("case {case:?}: the created pool reports an id"));
        let read = served(
            &case,
            &router,
            "DescribeIpamPools",
            &[p("IpamPoolId.1", &pool_id)],
        )
        .await;
        let read_back = element(&read, "addressFamily");
        assert_eq!(
            read_back.as_deref(),
            Some(declared),
            "case {case:?}: expected a read of {pool_id} to report {declared:?}, got \
             {read_back:?}"
        );
    }

    // A pool created INSIDE another is the shape the IPAM deployments use, and the family is
    // read the same way there: a child pool asked for with an upper-cased family is created
    // one level deeper in its source pool's tree, in the scope the request named.
    let top = served(
        "a top-level pool to draw on",
        &router,
        "CreateIpamPool",
        &[p("IpamScopeId", &scope), p("AddressFamily", "ipv4")],
    )
    .await;
    let source_pool_id =
        element(&top, "ipamPoolId").expect("the top-level pool reports an id");
    for spelled in ["IPV4", "iPv4"] {
        let case = format!("a regional child pool asked for as {spelled:?}");
        let body = served(
            &case,
            &router,
            "CreateIpamPool",
            &[
                p("IpamScopeId", &scope),
                p("AddressFamily", spelled),
                p("SourceIpamPoolId", &source_pool_id),
                p("Locale", REGION),
            ],
        )
        .await;
        for (member, expected) in [
            ("addressFamily", "ipv4"),
            ("poolDepth", "2"),
            ("sourceIpamPoolId", source_pool_id.as_str()),
            ("state", "create-in-progress"),
            ("ipamScopeType", "private"),
            ("locale", REGION),
        ] {
            let reported = element(&body, member);
            assert_eq!(
                reported.as_deref(),
                Some(expected),
                "case {case:?}: expected {member} {expected:?}, got {reported:?} in {body}"
            );
        }
    }

    // A family the catalog does not hold in ANY case is still refused, so the reading above
    // re-spells a declared value rather than accepting any value at all.
    for spelled in ["ipv5", "IPV8", "ip"] {
        let case = format!("an IPAM pool asked for as {spelled:?}");
        let (status, body) = invoke(
            &router,
            "CreateIpamPool",
            &[p("IpamScopeId", &scope), p("AddressFamily", spelled)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a family no case of which is declared, got \
             {status} with body {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// A network ACL rule's action
// ---------------------------------------------------------------------------

/// The two operations that write a network ACL rule read its `RuleAction` without regard to
/// ASCII case: an entry authored with a declared action in any case is created (or replaced),
/// and the stored entry reports the declared spelling.
#[tokio::test]
async fn a_network_acl_rule_action_is_read_without_regard_to_case() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_body = served(
        "a rule action in another case",
        &router,
        "CreateVpc",
        &[p("CidrBlock", "10.40.0.0/16")],
    )
    .await;
    let vpc_id = element(&vpc_body, "vpcId").expect("the created VPC reports an id");
    let acl_body = served(
        "a rule action in another case",
        &router,
        "CreateNetworkAcl",
        &[p("VpcId", &vpc_id)],
    )
    .await;
    let acl_id = element(&acl_body, "networkAclId").expect("the created ACL reports an id");

    // Rows: a rule number of its own per row, the action as the request spells it, the
    // declared spelling it must be stored as, and which of the two writers authors it — the
    // four things this reading generalises over. A replace is asked for the rule the create
    // on the row before it left behind, which is the only way a replace has one to replace.
    let rows = [
        (100, "deny", "deny", "CreateNetworkAclEntry"),
        (110, "DENY", "deny", "CreateNetworkAclEntry"),
        (120, "Allow", "allow", "CreateNetworkAclEntry"),
        (130, "aLLoW", "allow", "CreateNetworkAclEntry"),
        (100, "ALLOW", "allow", "ReplaceNetworkAclEntry"),
        (110, "Deny", "deny", "ReplaceNetworkAclEntry"),
    ];
    for (rule_number, spelled, declared, action) in rows {
        let case = format!("{action} {rule_number} asked for as {spelled:?}");
        let number = rule_number.to_string();
        served(
            &case,
            &router,
            action,
            &[
                p("NetworkAclId", &acl_id),
                p("RuleNumber", &number),
                p("Protocol", "6"),
                p("RuleAction", spelled),
                p("Egress", "false"),
                p("CidrBlock", "0.0.0.0/0"),
                p("PortRange.From", "22"),
                p("PortRange.To", "22"),
            ],
        )
        .await;
        // The stored entry is read back through the describe, which is what proves the entry
        // the write left behind carries the declared spelling.
        let read = served(
            &case,
            &router,
            "DescribeNetworkAcls",
            &[p("NetworkAclId.1", &acl_id)],
        )
        .await;
        let entry = read
            .split("<item>")
            .find(|item| item.contains(&format!("<ruleNumber>{rule_number}</ruleNumber>")))
            .unwrap_or_else(|| panic!("case {case:?}: no entry at {rule_number} in {read}"))
            .to_string();
        let stored = element(&entry, "ruleAction");
        assert_eq!(
            stored.as_deref(),
            Some(declared),
            "case {case:?}: expected the stored entry to report {declared:?}, got {stored:?}"
        );
    }

    // Every rule authored above is on the ACL, so a case spelling neither created a second
    // entry at one number nor left one unwritten.
    let read = served(
        "the authored rules",
        &router,
        "DescribeNetworkAcls",
        &[p("NetworkAclId.1", &acl_id)],
    )
    .await;
    let mut numbers: Vec<String> = elements(&read, "ruleNumber");
    numbers.sort();
    assert_eq!(
        numbers,
        vec![
            "100".to_string(),
            "110".to_string(),
            "120".to_string(),
            "130".to_string(),
            "32767".to_string(),
            "32767".to_string(),
        ],
        "the authored rules: expected the four authored numbers beside the implicit deny of \
         each direction, got {numbers:?} in {read}"
    );

    // An action no case of which is declared is still refused.
    for spelled in ["drop", "DENIED", "permit"] {
        let case = format!("an entry asked for as {spelled:?}");
        let (status, body) = invoke(
            &router,
            "CreateNetworkAclEntry",
            &[
                p("NetworkAclId", &acl_id),
                p("RuleNumber", "200"),
                p("Protocol", "-1"),
                p("RuleAction", spelled),
                p("Egress", "false"),
                p("CidrBlock", "0.0.0.0/0"),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for an action no case of which is declared, got \
             {status} with body {body}"
        );
        let code = error_code(&body);
        assert!(
            !code.is_empty(),
            "case {case:?}: expected a refusal code, got {body}"
        );
    }
}

/// The rule is a member of ONE INPUT SHAPE, which is why the table is keyed by both: the other
/// members of these very requests keep the STRICT reading, and a request that spells one of
/// their values in another case is still refused.
///
/// The rows differ along which member the value belongs to and what kind of member it is: a
/// free-text `String` whose value happens to read like a protocol token, and another modelled
/// ENUM of the same input shape. (The crate's own suites pin the same strict reading for a
/// hostname type spelled `IP-Name` — `tests/all/modify_private_dns_name_options.rs` and
/// `tests/all/modify_subnet_attribute.rs` — which is why the reading cannot be widened to
/// every enum of this model.)
#[tokio::test]
async fn the_other_members_of_those_requests_keep_the_strict_reading() {
    let (router, _engine) = super::ec2_query::emulator();
    let scope = create_ipam("the strict reading", &router).await;
    let vpc_body = served(
        "the strict reading",
        &router,
        "CreateVpc",
        &[p("CidrBlock", "10.45.0.0/16")],
    )
    .await;
    let vpc_id = element(&vpc_body, "vpcId").expect("the created VPC reports an id");
    let acl_body = served(
        "the strict reading",
        &router,
        "CreateNetworkAcl",
        &[p("VpcId", &vpc_id)],
    )
    .await;
    let acl_id = element(&acl_body, "networkAclId").expect("the created ACL reports an id");

    // `CreateNetworkAclEntryRequest$Protocol` is a free-text `String`: a protocol token in
    // another case is NOT re-spelled, and the entry's own rule still refuses a value that is
    // no protocol number — in EC2's own sentence for an unknown protocol, which names the
    // value as the request sent it.
    let (status, body) = invoke(
        &router,
        "CreateNetworkAclEntry",
        &[
            p("NetworkAclId", &acl_id),
            p("RuleNumber", "300"),
            p("Protocol", "TCP"),
            p("RuleAction", "deny"),
            p("Egress", "false"),
            p("CidrBlock", "0.0.0.0/0"),
            p("PortRange.From", "22"),
            p("PortRange.To", "22"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "a protocol token in another case: expected HTTP 400, got {status} with body {body}"
    );
    let message = error_message(&body);
    assert_eq!(
        message, "Invalid value 'TCP' for IP protocol. Unknown protocol.",
        "a protocol token in another case: expected the value read as the request sent it, got \
         {message:?}"
    );

    // `CreateIpamPoolRequest$PublicIpSource` is a modelled enum of the SAME input shape as the
    // address family above, and is NOT a member this service reads without regard to case: a
    // declared value spelled in another case is still refused by the boundary's own walk.
    let (status, body) = invoke(
        &router,
        "CreateIpamPool",
        &[
            p("IpamScopeId", &scope),
            p("AddressFamily", "ipv4"),
            p("PublicIpSource", "BYOIP"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "a public IP source in another case: expected HTTP 400, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, BOUNDARY_ENUM_VIOLATION,
        "a public IP source in another case: expected {BOUNDARY_ENUM_VIOLATION}, got {code:?} \
         in {body}"
    );
}
