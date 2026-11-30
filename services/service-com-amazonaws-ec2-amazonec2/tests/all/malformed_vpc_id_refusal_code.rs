// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the CODE every surface refuses an unresolvable `VpcId` with.
//!
//! The rule under test: **EC2 spells the FORM half of its VPC-id rule
//! `InvalidVpcId.Malformed` — the resource token as `Id` — and the EXISTENCE half
//! `InvalidVpcID.NotFound`, with the capital `ID`.** The two halves do not share one spelling,
//! and the spelling is a fact of the HALF rather than of the operation: whichever surface
//! refuses a value it cannot read as a VPC id, and whichever sentence that surface words the
//! refusal in, the code a client branches on is the same one. EC2 models no error shapes at all
//! (`smithy_query(query="operation",operation="CreateCarrierGateway")` reports `errors: []`),
//! so the wire code is the whole machine-readable contract, and a one-character difference
//! turns a classified client error into an unrecognised one.
//!
//! The rows span what the rule generalises over: five SURFACES that resolve a `VpcId` (a create
//! that draws the malformed/not-found distinction, two that answer one refusal for every value
//! they cannot resolve, one that screens the id as a request parameter beside a second VPC id,
//! and a describe that screens a `VpcIds` entry), three SENTENCES those surfaces word the one
//! code in, and the shapes of unreadable value (a value that is no id at all, the prefix with
//! no digits, a digit count outside both published forms, a non-hexadecimal digit, another
//! resource kind's id, and a long-form identifier EC2 never issued). The second test closes the
//! rule from the other side, so the capital-`ID` not-found half stays reachable.

use super::ec2_query::{call, error_code, error_message, indexed};
use super::wire::{param, Param};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The code the FORM half of the rule carries, spelled `Id`.
const MALFORMED: &str = "InvalidVpcId.Malformed";

/// The code the EXISTENCE half carries, spelled `ID`.
const NOT_FOUND: &str = "InvalidVpcID.NotFound";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn api(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One VPC the account DOES hold, so every refusal below is about the id the row sends rather
/// than about an account with no VPC at all.
async fn held_vpc(router: &MultiServiceRouter) -> String {
    let (status, body) = api(router, "CreateVpc", &[param("CidrBlock", "10.70.0.0/16")]).await;
    assert_eq!(status, 200, "the VPC the rows are refused beside: {body}");
    super::ec2_query::element(&body, "vpcId").unwrap_or_else(|| panic!("no <vpcId> in {body}"))
}

/// How a surface names the VPC under test, given the value and the VPC the account holds.
type IdParams = fn(&str, &str) -> Vec<Param>;

/// How a surface words the FORM half's sentence for the value it refused.
type Sentence = fn(&str) -> String;

/// One surface that resolves a `VpcId`.
struct Surface {
    /// What this surface is, named in every assertion of it.
    case: &'static str,
    /// The `Action` the request carries.
    action: &'static str,
    /// The request members, built around the value under test.
    params: IdParams,
    /// The sentence this surface words the FORM half in.
    malformed_message: Sentence,
    /// The code a READABLE id the account holds no VPC for gets here: the not-found half on a
    /// surface that draws the distinction, and the one code on a surface that asks a single
    /// question of the member.
    absent_code: &'static str,
    /// The sentence that readable-but-absent id is refused with.
    absent_message: Sentence,
    /// Whether this surface also reads a LONG-FORM identifier EC2 never issued as unreadable:
    /// the ones that decode the identifier do, the ones that only screen the printed form look
    /// such a value up instead.
    decodes_long_form: bool,
}

/// `The vpc ID '<value>' is malformed` — the sentence EC2 words a malformed VPC id with.
fn vpc_id_is_malformed(value: &str) -> String {
    format!("The vpc ID '{value}' is malformed")
}

/// `The vpc ID '<value>' does not exist` — the sentence the existence half carries.
fn vpc_id_does_not_exist(value: &str) -> String {
    format!("The vpc ID '{value}' does not exist")
}

/// Every surface the rule is asked of.
fn surfaces() -> Vec<Surface> {
    vec![
        Surface {
            case: "CreateCarrierGateway's VpcId",
            action: "CreateCarrierGateway",
            params: |value, _held| vec![param("VpcId", value)],
            malformed_message: vpc_id_is_malformed,
            absent_code: NOT_FOUND,
            absent_message: vpc_id_does_not_exist,
            decodes_long_form: true,
        },
        Surface {
            case: "CreateEgressOnlyInternetGateway's VpcId",
            action: "CreateEgressOnlyInternetGateway",
            params: |value, _held| vec![param("VpcId", value)],
            malformed_message: vpc_id_is_malformed,
            // This surface asks ONE question of the member — does it name a VPC this account
            // holds — so every value it cannot resolve gets the FORM half's code.
            absent_code: MALFORMED,
            absent_message: vpc_id_is_malformed,
            decodes_long_form: true,
        },
        Surface {
            case: "GetSecurityGroupsForVpc's VpcId",
            action: "GetSecurityGroupsForVpc",
            params: |value, _held| vec![param("VpcId", value)],
            malformed_message: vpc_id_is_malformed,
            absent_code: MALFORMED,
            absent_message: vpc_id_is_malformed,
            decodes_long_form: true,
        },
        Surface {
            case: "CreateVpcPeeringConnection's requester VpcId",
            action: "CreateVpcPeeringConnection",
            params: |value, held| vec![param("VpcId", value), param("PeerVpcId", held)],
            // The same code in the wording this crate's parameter-layer screen carries.
            malformed_message: |value| format!("Invalid id: {value:?}"),
            absent_code: NOT_FOUND,
            absent_message: vpc_id_does_not_exist,
            decodes_long_form: false,
        },
        Surface {
            case: "DescribeVpcClassicLinkDnsSupport's VpcIds entry",
            action: "DescribeVpcClassicLinkDnsSupport",
            params: |value, _held| indexed("VpcIds", &[value]),
            malformed_message: |value| format!("{value} is not a valid VPC id"),
            absent_code: NOT_FOUND,
            absent_message: vpc_id_does_not_exist,
            decodes_long_form: false,
        },
    ]
}

/// A long-form VPC id EC2 never issued — the shape the recorded probe of this refusal sends.
/// Far past any identifier this emulator's mint reaches, so nothing it hands out can collide
/// with it.
const NEVER_ISSUED_LONG_FORM: &str = "vpc-0123456789abcdef0";

/// A readable VPC id the account holds no VPC for: the retired SHORT form, which carries no
/// identifier to decode and so is looked up rather than refused for its form.
const READABLE_BUT_ABSENT: &str = "vpc-0fffffff";

/// RULE: every surface refuses a value it cannot read as a VPC id with the code
/// `InvalidVpcId.Malformed`, whatever the shape of the value and whichever sentence that
/// surface words the refusal in.
#[tokio::test]
async fn every_surface_spells_the_malformed_vpc_id_code_with_id() {
    let (router, _engine) = super::ec2_query::emulator();
    let held = held_vpc(&router).await;

    // (what the row probes, the value)
    let values: Vec<(&str, String)> = vec![
        ("a value that is no id at all", "not-a-vpc".to_string()),
        ("the prefix with no digits", "vpc-".to_string()),
        (
            "a digit count outside both published forms",
            "vpc-0123456789".to_string(),
        ),
        ("a digit outside hexadecimal", "vpc-0123456g".to_string()),
        (
            "another resource kind's id",
            "subnet-0ffffffffffffffff".to_string(),
        ),
        (
            "the held VPC's id with one digit appended",
            format!("{held}0"),
        ),
    ];

    for surface in surfaces() {
        let mut rows = values.clone();
        if surface.decodes_long_form {
            rows.push((
                "a long-form identifier EC2 never issued",
                NEVER_ISSUED_LONG_FORM.to_string(),
            ));
        }
        for (probe, value) in rows {
            let case = format!("{}: {probe}", surface.case);
            let (status, body) = api(&router, surface.action, &(surface.params)(&value, &held)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                MALFORMED,
                "case {case:?}: expected {MALFORMED}, got body {body}"
            );
            let expected = (surface.malformed_message)(&value);
            assert_eq!(
                error_message(&body),
                expected,
                "case {case:?}: expected {expected:?}, got body {body}"
            );
        }
    }
}

/// RULE, from the other side: a READABLE VPC id the account holds no VPC for gets the half of
/// the rule it is due — the capital-`ID` `InvalidVpcID.NotFound` on a surface that draws the
/// distinction, and the one code on a surface that asks a single question of the member — so
/// neither half is reported as the other.
#[tokio::test]
async fn a_readable_vpc_id_with_no_vpc_behind_it_gets_its_own_half_of_the_rule() {
    let (router, _engine) = super::ec2_query::emulator();
    let held = held_vpc(&router).await;

    for surface in surfaces() {
        let case = surface.case;
        let (status, body) = api(
            &router,
            surface.action,
            &(surface.params)(READABLE_BUT_ABSENT, &held),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            surface.absent_code,
            "case {case:?}: expected {}, got body {body}",
            surface.absent_code
        );
        let expected = (surface.absent_message)(READABLE_BUT_ABSENT);
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected {expected:?}, got body {body}"
        );
    }

    // And the surface the recorded probe drove serves the VPC the account DOES hold, so the
    // refusals above are the id's doing and nothing else.
    let (status, body) = api(&router, "CreateCarrierGateway", &[param("VpcId", &held)]).await;
    assert_eq!(
        status, 200,
        "the held VPC must be served, got {status} with body {body}"
    );
}
