// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the way `AssociateDhcpOptions` READS the `DhcpOptionsId` it is given,
//! driven over the wire the service actually speaks — `ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rule under test: EC2's long resource id form is an obfuscated identifier the service
//! decodes BEFORE it resolves anything, so a `dopt-` value in that printed form whose
//! identifier no issue of this service ever produced is not an options set id at all — it is
//! refused `InvalidDhcpOptionsId.Malformed` with the quoted `Invalid id: "<value>"` sentence,
//! ahead of any lookup — while a value the service CAN read that names no option set of the
//! account is `InvalidDhcpOptionID.NotFound`. A client that retries a not-found as eventual
//! consistency therefore never loops on a value it should have been told is unreadable.
//!
//! The tables span that class rather than one recorded request. The unreadable table varies
//! along BOTH halves of the reading: the printed form (the prefix alone, a suffix outside the
//! hexadecimal alphabet, upper-case hex, one digit short of and one past each published
//! length, another kind's prefix, the `default` word misspelt) and the identifier behind it
//! (the all-zero placeholder, the documentation-shaped long form, the widest 64-bit
//! identifier, and a run of pseudo-random identifiers from a fixed seed — what a caller that
//! composes an id of the right length and charset actually produces). The readable table is
//! the other side: the retired short form, a long-form identifier the mint HAS counted that
//! names no set, and the id of a set this service minted and then deleted.
//!
//! The helpers and the draw below are `pub(crate)` because the sibling suite
//! [`super::associate_dhcp_options_composed_id`] spans one FURTHER dimension of the same
//! reading — the leading digit of a composed 17-digit suffix — and reuses them rather than
//! restating them.
//!
//! Every expected code and sentence is written out here, independently of the service.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, indexed};
use super::wire::param;

/// The Region every call here is signed for.
pub(crate) const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers a refusal about the request with.
pub(crate) const REFUSAL_STATUS: u16 = 400;

/// The sentence EC2 refuses a value it cannot read as a resource id with: the fixed text
/// `Invalid id: ` and the value from the REQUEST, in double quotes.
pub(crate) fn invalid_id_message(id: &str) -> String {
    format!("Invalid id: \"{id}\"")
}

/// One `AssociateDhcpOptions` call naming `dhcp_options_id` and `vpc_id`.
pub(crate) async fn associate(
    router: &MultiServiceRouter,
    dhcp_options_id: &str,
    vpc_id: &str,
) -> (u16, String) {
    call(
        router,
        REGION,
        "AssociateDhcpOptions",
        &[
            param("VpcId", vpc_id),
            param("DhcpOptionsId", dhcp_options_id),
        ],
    )
    .await
}

/// A VPC `CreateVpc` makes in [`REGION`], as its `VpcId`.
pub(crate) async fn create_vpc(router: &MultiServiceRouter, case: &str, cidr: &str) -> String {
    let (status, body) = call(router, REGION, "CreateVpc", &[param("CidrBlock", cidr)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateVpc, got {status} with body {body}"
    );
    element(&body, "vpcId").unwrap_or_else(|| panic!("case {case:?}: no vpcId in {body}"))
}

/// The `DhcpOptionsId` `DescribeVpcs` reports for the VPC `vpc_id` names.
pub(crate) async fn reported_dhcp_options_id(
    router: &MultiServiceRouter,
    case: &str,
    vpc_id: &str,
) -> String {
    let (status, body) = call(router, REGION, "DescribeVpcs", &indexed("VpcId", &[vpc_id])).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeVpcs for {vpc_id}, got {status} with \
         body {body}"
    );
    element(&body, "dhcpOptionsId")
        .unwrap_or_else(|| panic!("case {case:?}: no dhcpOptionsId in {body}"))
}

/// The seed the pseudo-random identifiers below are drawn from, named in every assertion so a
/// failing row is reproducible without a debug print.
const IDENTIFIER_SEED: u64 = 0x5DEE_CE66_D1AB_1EC5;

/// How many pseudo-random identifiers the table draws.
const RANDOM_IDENTIFIERS: usize = 8;

/// The floor every drawn identifier is raised to, far above every identifier this service's
/// mint can reach (its stores hold at most a few thousand resources) and far below the 64-bit
/// width the printed long form carries — so each drawn value is deterministically one no issue
/// produced, whatever the seed advances to.
pub(crate) const UNREACHABLE_IDENTIFIER_FLOOR: u64 = 1 << 40;

/// One linear congruential step of `state`, answered as the identifier it advances to.
///
/// A plain step with the constants Knuth publishes for a 64-bit multiplicative generator: no
/// crate, no clock and no entropy source, so a table drawn from a named seed holds the same
/// rows on every run and on every host. The ONE draw this crate's id-reading suites share.
pub(crate) fn pseudo_random_step(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state
}

/// [`RANDOM_IDENTIFIERS`] identifiers from [`IDENTIFIER_SEED`], each printed into the long id
/// form the way this service prints one — 17 lowercase hexadecimal digits, so a 64-bit
/// identifier always reads under a leading `0`. This is the value a caller composing an id of
/// the right length and charset produces, which is exactly what the rule is about.
fn pseudo_random_long_form_ids() -> Vec<String> {
    let mut state = IDENTIFIER_SEED;
    (0..RANDOM_IDENTIFIERS)
        .map(|_| {
            let drawn = pseudo_random_step(&mut state);
            format!(
                "{prefix}-{identifier:017x}",
                prefix = ec2::state::DHCP_OPTIONS_ID_PREFIX,
                identifier = drawn | UNREACHABLE_IDENTIFIER_FLOOR,
            )
        })
        .collect()
}

/// RULE: a `DhcpOptionsId` this service cannot read — because of its printed form or because
/// of the identifier that form carries — is refused `InvalidDhcpOptionsId.Malformed` with the
/// quoted `Invalid id: "<value>"` sentence, BEFORE any lookup, and nothing is written.
#[tokio::test]
async fn associate_dhcp_options_refuses_an_id_it_cannot_read() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(&router, "the subject VPC", "10.60.0.0/16").await;
    let own_set = reported_dhcp_options_id(&router, "the subject VPC", &vpc_id).await;

    // (case, the DhcpOptionsId) — the printed-form half of the reading, then the identifier
    // half.
    let mut cases: Vec<(String, String)> = vec![
        ("the prefix alone", "dopt-"),
        ("a suffix outside the hexadecimal alphabet", "dopt-zzzzzzzz"),
        ("upper-case hexadecimal", "dopt-0000000000000BEEF"),
        ("one digit short of the short form", "dopt-0000bee"),
        ("one digit past the short form", "dopt-0000beef0"),
        ("one digit short of the long form", "dopt-0000000000000bee"),
        ("one digit past the long form", "dopt-0000000000000beef0"),
        ("another kind's prefix", "vpc-00000000000000001"),
        ("the default word misspelt", "defaults"),
        ("the all-zero placeholder", "dopt-00000000000000000"),
        ("the documentation-shaped long form", "dopt-0123456789abcdef0"),
        ("the widest 64-bit identifier", "dopt-0ffffffffffffffff"),
    ]
    .into_iter()
    .map(|(case, id)| (case.to_string(), id.to_string()))
    .collect();
    for (index, id) in pseudo_random_long_form_ids().into_iter().enumerate() {
        cases.push((
            format!(
                "pseudo-random identifier {index} of seed {IDENTIFIER_SEED:#x} printed in the \
                 long form"
            ),
            id,
        ));
    }

    for (case, id) in cases {
        let (status, body) = associate(&router, &id, &vpc_id).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS} for {id:?}, got {status} with body \
             {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code,
            ec2::state::INVALID_DHCP_OPTIONS_ID_MALFORMED,
            "case {case:?}: expected the code {expected:?} for {id:?}, got {code:?} in {body}",
            expected = ec2::state::INVALID_DHCP_OPTIONS_ID_MALFORMED
        );
        let expected_message = invalid_id_message(&id);
        let message = error_message(&body);
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected the message {expected_message:?}, got {message:?}"
        );
    }

    // None of those refusals wrote anything: the VPC still reports the set it was created
    // with.
    let reported = reported_dhcp_options_id(&router, "after every refusal", &vpc_id).await;
    assert_eq!(
        reported, own_set,
        "case \"after every refusal\": expected {vpc_id} to still report {own_set:?}, got \
         {reported:?}"
    );
}

/// A `dopt-` id carrying an identifier this service's mint HAS counted that no option set of
/// the account is stored under.
///
/// The mint is ONE monotonic counter printed as `<prefix>-{counter:017x}`, so every identifier
/// at or below the one `minted` carries is a value the service could have handed out — the
/// readable half of the id reading. The highest such identifier no stored set is keyed by is
/// picked, so the row is a value that is read and then found to name nothing, whatever other
/// resources the creates above happened to mint.
async fn counted_identifier_no_set_holds(router: &MultiServiceRouter, minted: &str) -> String {
    let (status, body) = call(router, REGION, "DescribeDhcpOptions", &[]).await;
    assert_eq!(
        status, 200,
        "case \"an identifier the mint has counted\": expected HTTP 200 from \
         DescribeDhcpOptions, got {status} with body {body}"
    );
    let held = elements(&body, "dhcpOptionsId");
    let identifier = minted
        .rsplit_once('-')
        .and_then(|(_, suffix)| u64::from_str_radix(suffix, 16).ok())
        .unwrap_or_else(|| panic!("the minted set {minted:?} must print a hexadecimal suffix"));
    (1..identifier)
        .rev()
        .map(|candidate| {
            format!(
                "{prefix}-{candidate:017x}",
                prefix = ec2::state::DHCP_OPTIONS_ID_PREFIX,
            )
        })
        .find(|candidate| !held.contains(candidate))
        .unwrap_or_else(|| {
            panic!(
                "expected an identifier below {identifier} that no option set of {held:?} is \
                 stored under"
            )
        })
}

/// RULE, the other side: a value this service CAN read that names no option set of the account
/// is `InvalidDhcpOptionID.NotFound` — which is what the screen above keeps reachable.
///
/// The rows are the three ways a readable value can name nothing: the retired short form,
/// which carries no identifier to decode; a long-form identifier the mint HAS counted, spent
/// on another resource of this store; and the id of an options set this service minted and
/// then deleted. The round trip in between is the readable path serving: the minted set is
/// associated and read back off the VPC before it is deleted.
#[tokio::test]
async fn associate_dhcp_options_reports_a_readable_id_that_names_nothing_as_absent() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(&router, "the subject VPC", "10.61.0.0/16").await;
    let own_set = reported_dhcp_options_id(&router, "the subject VPC", &vpc_id).await;

    // A set this service mints, so its id carries an identifier the mint has counted.
    let (status, body) = call(
        &router,
        REGION,
        "CreateDhcpOptions",
        &[
            param("DhcpConfiguration.1.Key", "domain-name-servers"),
            param("DhcpConfiguration.1.Value.1", "10.61.0.2"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the minted set\": expected HTTP 200 from CreateDhcpOptions, got {status} with \
         body {body}"
    );
    let minted = element(&body, "dhcpOptionsId")
        .unwrap_or_else(|| panic!("case \"the minted set\": no dhcpOptionsId in {body}"));

    // The readable path serves: the VPC is pointed at the minted set and reports it back.
    let (status, body) = associate(&router, &minted, &vpc_id).await;
    assert_eq!(
        status, 200,
        "case \"the minted set\": expected HTTP 200 associating {minted}, got {status} with \
         body {body}"
    );
    let reported = reported_dhcp_options_id(&router, "the minted set", &vpc_id).await;
    assert_eq!(
        reported, minted,
        "case \"the minted set\": expected {vpc_id} to report {minted:?}, got {reported:?}"
    );

    // The VPC moves back onto its own set, so nothing depends on the minted one, and the set
    // is deleted: its identifier stays one this service issued.
    let (status, body) = associate(&router, &own_set, &vpc_id).await;
    assert_eq!(
        status, 200,
        "case \"back onto its own set\": expected HTTP 200 associating {own_set}, got {status} \
         with body {body}"
    );
    let (status, body) = call(
        &router,
        REGION,
        "DeleteDhcpOptions",
        &[param("DhcpOptionsId", &minted)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the deleted set\": expected HTTP 200 from DeleteDhcpOptions, got {status} with \
         body {body}"
    );

    // A long-form identifier the mint HAS counted, spent on another resource of this store:
    // the identifiers below the minted set's own are all values the one monotonic mint has
    // reached, so the highest of them no option set is stored under is read and reported absent
    // rather than refused as unreadable.
    let counted = counted_identifier_no_set_holds(&router, &minted).await;

    // (case, the DhcpOptionsId)
    let cases = [
        ("the retired short form", "dopt-0000beef".to_string()),
        ("an identifier the mint has counted", counted),
        ("the id of a set that was deleted", minted.clone()),
    ];

    for (case, id) in cases {
        let (status, body) = associate(&router, &id, &vpc_id).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS} for {id:?}, got {status} with body \
             {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code,
            ec2::state::INVALID_DHCP_OPTION_ID_NOT_FOUND,
            "case {case:?}: expected the code {expected:?} for {id:?}, got {code:?} in {body}",
            expected = ec2::state::INVALID_DHCP_OPTION_ID_NOT_FOUND
        );
    }

    // None of those refusals wrote anything either.
    let reported = reported_dhcp_options_id(&router, "after every refusal", &vpc_id).await;
    assert_eq!(
        reported, own_set,
        "case \"after every refusal\": expected {vpc_id} to still report {own_set:?}, got \
         {reported:?}"
    );
}
