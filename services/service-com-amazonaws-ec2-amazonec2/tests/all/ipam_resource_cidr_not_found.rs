// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the SENTENCE `ModifyIpamResourceCidr` refuses an unresolvable resource CIDR
//! with, driven over the wire the service speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=…`, answered with XML
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test is that WHEN IPAM HAS DISCOVERED NO ROW FOR THE PAIR THE REQUEST NAMES, THE
//! REFUSAL NAMES THAT PAIR: `InvalidResourceCidr.NotFound` with `The specified resource ID
//! <ResourceId> and CIDR <ResourceCidr> does not exist.`, whose two variable parts are the request's
//! own `ResourceId` and `ResourceCidr` and whose remaining text is fixed.
//!
//! The rows differ along what that generalises over: WHICH of the four members naming a row was the
//! reason it could not be resolved (the resource, the range, the Region, the scope), and the FORM of
//! the two values the sentence carries (a VPC id, a subnet id, an id of another resource kind, an
//! IPv4 range, a single-address range, an IPv6 range, and a value longer than the crate echoes) —
//! so a message that merely matched one
//! recorded pair, or that dropped either value, fails here. The control row is the pair IPAM HAS
//! discovered, which is answered rather than refused.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};
use super::wire::{param, Param};

/// The Region every call here is signed for, which is therefore the IPAM's home Region and the one
/// operating Region its creation gives it.
const REGION: &str = "us-east-1";

/// Another Region of the same partition, which the IPAM here does NOT operate in: a resource CIDR
/// named in it is a row IPAM has discovered nothing for.
const OTHER_REGION: &str = "us-west-2";

/// The range of the VPC these tests have IPAM discover, and the one range every refusal below is
/// measured against.
const VPC_CIDR: &str = "10.200.6.0/24";

/// A range inside [`VPC_CIDR`] that one subnet of the VPC holds.
const SUBNET_CIDR: &str = "10.200.6.0/26";

/// One call that has to answer HTTP 200, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One member of a response body, or a panic naming the case.
fn minted(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// The form fields of a `ModifyIpamResourceCidr` naming one resource CIDR.
fn modify_params(scope_id: &str, resource_id: &str, resource_cidr: &str, region: &str) -> Vec<Param> {
    vec![
        param("CurrentIpamScopeId", scope_id),
        param("ResourceId", resource_id),
        param("ResourceCidr", resource_cidr),
        param("ResourceRegion", region),
        param("Monitored", "false"),
    ]
}

/// The sentence this operation has to answer for the pair `resource_id` / `resource_cidr`, written
/// out here — fixed text with the request's two values in it — so the test pins AWS's template
/// rather than whatever the handler builds.
fn expected_message(resource_id: &str, resource_cidr: &str) -> String {
    format!("The specified resource ID {resource_id} and CIDR {resource_cidr} does not exist.")
}

/// One row of the table: the four members that name a resource CIDR, and the case they stand for.
struct Row {
    case: &'static str,
    scope_id: String,
    resource_id: String,
    resource_cidr: String,
    region: &'static str,
}

/// A pair IPAM has discovered no row for is refused with the pair NAMED: the code is
/// `InvalidResourceCidr.NotFound` and the message is AWS's template filled from the request's own
/// `ResourceId` and `ResourceCidr`, whichever of the four members naming the row was the reason it
/// could not be resolved. The pair IPAM HAS discovered is answered instead.
#[tokio::test]
async fn an_unresolvable_resource_cidr_is_refused_naming_the_resource_and_the_range() {
    let case = "the discovered row";
    let (router, _engine) = super::ec2_query::emulator();

    // The IPAM whose private default scope the rows below are asked in, and one further private
    // scope of it that nothing has been transferred into, so it holds no row at all.
    let created = ok(case, &router, "CreateIpam", &[]).await;
    let ipam_id = minted(case, &created, "ipamId");
    let scope_id = minted(case, &created, "privateDefaultScopeId");
    let empty_scope = ok(
        case,
        &router,
        "CreateIpamScope",
        &[
            param("IpamId", &ipam_id),
            param("Description", "a scope no resource CIDR was transferred into"),
        ],
    )
    .await;
    let empty_scope_id = minted(case, &empty_scope, "ipamScopeId");

    // One VPC and one subnet of it, in the Region the IPAM operates in, so the account really holds
    // the resources the refused rows name ranges of.
    let vpc_body = ok(case, &router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = minted(case, &vpc_body, "vpcId");
    let subnet_body = ok(
        case,
        &router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", SUBNET_CIDR)],
    )
    .await;
    let subnet_id = minted(case, &subnet_body, "subnetId");

    let rows = [
        Row {
            case: "a resource the account holds none of",
            scope_id: scope_id.clone(),
            resource_id: "vpc-0123456789abcdef0".to_string(),
            resource_cidr: VPC_CIDR.to_string(),
            region: REGION,
        },
        Row {
            case: "a range the held resource does not hold",
            scope_id: scope_id.clone(),
            resource_id: vpc_id.clone(),
            resource_cidr: "10.250.0.0/24".to_string(),
            region: REGION,
        },
        Row {
            case: "a single-address range of the held resource",
            scope_id: scope_id.clone(),
            resource_id: vpc_id.clone(),
            resource_cidr: "10.200.6.1/32".to_string(),
            region: REGION,
        },
        Row {
            case: "a range that is not IPv4 at all",
            scope_id: scope_id.clone(),
            resource_id: vpc_id.clone(),
            resource_cidr: "2600:1f18:8000::/56".to_string(),
            region: REGION,
        },
        Row {
            case: "a subnet carrying the range of its VPC",
            scope_id: scope_id.clone(),
            resource_id: subnet_id.clone(),
            resource_cidr: VPC_CIDR.to_string(),
            region: REGION,
        },
        Row {
            case: "an id of a resource kind IPAM monitors none of",
            scope_id: scope_id.clone(),
            resource_id: "eni-0123456789abcdef0".to_string(),
            resource_cidr: "192.168.0.0/16".to_string(),
            region: REGION,
        },
        Row {
            case: "the discovered pair named in a Region its resource is not in",
            scope_id: scope_id.clone(),
            resource_id: vpc_id.clone(),
            resource_cidr: VPC_CIDR.to_string(),
            region: OTHER_REGION,
        },
        Row {
            case: "the discovered pair asked in a private scope it was not transferred into",
            scope_id: empty_scope_id.clone(),
            resource_id: vpc_id.clone(),
            resource_cidr: VPC_CIDR.to_string(),
            region: REGION,
        },
        Row {
            case: "the discovered subnet pair asked in that same empty scope",
            scope_id: empty_scope_id.clone(),
            resource_id: subnet_id.clone(),
            resource_cidr: SUBNET_CIDR.to_string(),
            region: REGION,
        },
    ];

    for row in &rows {
        let (status, body) = call(
            &router,
            REGION,
            "ModifyIpamResourceCidr",
            &modify_params(
                &row.scope_id,
                &row.resource_id,
                &row.resource_cidr,
                row.region,
            ),
        )
        .await;
        let row_case = row.case;
        assert_eq!(
            status, 400,
            "case {row_case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            ec2::state::INVALID_RESOURCE_CIDR_NOT_FOUND,
            "case {row_case:?}: expected {expected}, got {actual:?}",
            expected = ec2::state::INVALID_RESOURCE_CIDR_NOT_FOUND,
            actual = error_code(&body)
        );
        assert_eq!(
            error_message(&body),
            expected_message(&row.resource_id, &row.resource_cidr),
            "case {row_case:?}: expected the sentence naming the resource and the range, got \
             {actual:?}",
            actual = error_message(&body)
        );
    }

    // Neither member is bounded by the model, so a value far longer than any id or CIDR is named
    // back only up to the one ceiling this crate repeats a caller-chosen value to: the sentence
    // stays the service's rather than growing with the request.
    let long_case = "a resource id longer than the crate echoes";
    let long_id = "v".repeat(ec2::state::MAX_ECHOED_RESOURCE_ID_CHARS + 40);
    let (status, body) = call(
        &router,
        REGION,
        "ModifyIpamResourceCidr",
        &modify_params(&scope_id, &long_id, VPC_CIDR, REGION),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {long_case:?}: expected HTTP 400, got {status} with body {body}"
    );
    let elided: String = long_id
        .chars()
        .take(ec2::state::MAX_ECHOED_RESOURCE_ID_CHARS)
        .collect();
    assert_eq!(
        error_message(&body),
        expected_message(&elided, VPC_CIDR),
        "case {long_case:?}: expected the sentence naming the elided resource id, got {actual:?}",
        actual = error_message(&body)
    );

    // The CONTROL: the pair IPAM really has discovered is answered, so the refusals above are about
    // the pair the request named and not about this operation refusing everything.
    let answered = ok(
        "the discovered pair",
        &router,
        "ModifyIpamResourceCidr",
        &modify_params(&scope_id, &vpc_id, VPC_CIDR, REGION),
    )
    .await;
    assert_eq!(
        element(&answered, "resourceCidr").as_deref(),
        Some(VPC_CIDR),
        "case {case:?}: the answered row reports the range the request named, got {answered}"
    );
    assert_eq!(
        element(&answered, "managementState").as_deref(),
        Some(ec2::state::IPAM_MANAGEMENT_STATE_IGNORED),
        "case {case:?}: a row this call stops monitoring is reported ignored, got {answered}"
    );
}
