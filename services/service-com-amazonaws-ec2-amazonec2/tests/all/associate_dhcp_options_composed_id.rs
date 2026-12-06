// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for one further dimension of the way `AssociateDhcpOptions` READS the
//! `DhcpOptionsId` it is given: the LEADING hexadecimal digit of a 17-digit suffix a caller
//! COMPOSED — a value of the very length and alphabet this service prints an options-set id
//! in, carrying no identifier any issue of this service produced.
//!
//! The rule under test: this service reads a `DhcpOptionsId` — its printed form AND the
//! identifier that form encodes — BEFORE it resolves anything, so a value it cannot read is
//! refused HTTP 400 `InvalidDhcpOptionsId.Malformed` with the quoted `Invalid id: "<value>"`
//! sentence ahead of any lookup, while a value it CAN read that names no option set of the
//! account is `InvalidDhcpOptionID.NotFound`.
//!
//! [`super::associate_dhcp_options_id_decoding`] spans that reading along the printed form and
//! along a run of identifiers printed the way this service prints one, which always read under
//! a leading `0`. The long form carries 68 bits for a 64-bit identifier, so an id this service
//! has issued always reads `dopt-0…`; a caller that fills the digits of an id instead leads
//! with ANY of the sixteen, which is the dimension this suite enumerates — the `0` row refused
//! on the identifier behind it, the other fifteen on the printed form. The harness, the draw
//! and the unreachable-identifier floor are that suite's; only the row generator is new.
//!
//! The rows are bracketed by the association path SERVING — an options set this service minted
//! is associated, read back off the VPC and restored — so the screen is shown to refuse only
//! what it cannot read, and to write nothing when it refuses.
//!
//! Every expected code and sentence is written out here, independently of the service.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::associate_dhcp_options_id_decoding::{
    associate, create_vpc, invalid_id_message, pseudo_random_step, reported_dhcp_options_id,
    REFUSAL_STATUS, REGION, UNREACHABLE_IDENTIFIER_FLOOR,
};
use super::ec2_query::{call, element, error_code, error_message};
use super::wire::param;

/// The error code EC2 answers a value it cannot read as an options-set id with — note the
/// lower-cased `Id`, which is what tells it apart from the lookup-miss code.
const MALFORMED: &str = "InvalidDhcpOptionsId.Malformed";

/// How many lowercase hexadecimal digits the long EC2 resource id form carries.
const LONG_FORM_DIGITS: usize = 17;

/// Every digit a hexadecimal suffix can lead with, in the lowercase alphabet the form admits.
const LEADING_DIGITS: [char; 16] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f',
];

/// The seed the composed suffixes' trailing digits are drawn from, named in every assertion so
/// a failing row is reproducible without a debug print.
const SUFFIX_SEED: u64 = 0x1E57_0DEF_ACED_0F17;

/// An options set this service mints, as its `DhcpOptionsId` — the readable value the table
/// below is bracketed by, and the id whose printed width the composed rows are held to.
async fn minted_option_set(router: &MultiServiceRouter, case: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateDhcpOptions",
        &[
            param("DhcpConfiguration.1.Key", "domain-name-servers"),
            param("DhcpConfiguration.1.Value.1", "AmazonProvidedDNS"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateDhcpOptions, got {status} with body {body}"
    );
    element(&body, "dhcpOptionsId")
        .unwrap_or_else(|| panic!("case {case:?}: no dhcpOptionsId in {body}"))
}

/// The hexadecimal suffix of a `dopt-` id.
fn suffix_of(case: &str, id: &str) -> String {
    id.rsplit_once('-')
        .map(|(_, suffix)| suffix.to_string())
        .unwrap_or_else(|| panic!("case {case:?}: {id:?} must print a hyphen and a suffix"))
}

/// One composed id per entry of [`LEADING_DIGITS`]: that digit, then 16 digits drawn from
/// [`SUFFIX_SEED`] through the sibling suite's step and raised above its unreachable-identifier
/// floor, so every row is deterministically an identifier no issue of this service produced.
///
/// Each row is checked as it is built: the suffix is [`LONG_FORM_DIGITS`] digits long and leads
/// with the digit it was built from, so a future change to the formatting cannot quietly
/// collapse the sixteen rows onto one shape.
fn composed_ids() -> Vec<(String, String)> {
    let mut state = SUFFIX_SEED;
    LEADING_DIGITS
        .iter()
        .map(|leading| {
            let trailing = pseudo_random_step(&mut state) | UNREACHABLE_IDENTIFIER_FLOOR;
            let case = format!(
                "a composed {LONG_FORM_DIGITS}-digit suffix leading with {leading:?}, drawn \
                 from seed {SUFFIX_SEED:#x}"
            );
            let id = format!(
                "{prefix}-{leading}{trailing:016x}",
                prefix = ec2::state::DHCP_OPTIONS_ID_PREFIX,
            );
            let suffix = suffix_of(&case, &id);
            assert_eq!(
                suffix.len(),
                LONG_FORM_DIGITS,
                "case {case:?}: expected a {LONG_FORM_DIGITS}-digit suffix, got {len} in {id:?}",
                len = suffix.len()
            );
            assert!(
                suffix.starts_with(*leading),
                "case {case:?}: expected the suffix of {id:?} to lead with {leading:?}, got \
                 {suffix:?}"
            );
            (case, id)
        })
        .collect()
}

/// RULE: a `DhcpOptionsId` a caller composed in the printed form of an issued id is refused
/// `InvalidDhcpOptionsId.Malformed` with the quoted `Invalid id: "<value>"` sentence, whatever
/// digit its suffix leads with — and the association path still serves the readable value
/// either side of the table, which the refusals leave untouched.
#[tokio::test]
async fn associate_dhcp_options_refuses_a_composed_id_whatever_it_leads_with() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(&router, "the subject VPC", "10.62.0.0/16").await;
    let original = reported_dhcp_options_id(&router, "the subject VPC", &vpc_id).await;

    // The readable path serves first: a set this service minted is associated and read back
    // off the VPC, then the VPC is restored onto the set it was created with. That is what
    // bounds the rows below to the classification — the association itself works.
    let minted = minted_option_set(&router, "the minted set").await;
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
    let (status, body) = associate(&router, &original, &vpc_id).await;
    assert_eq!(
        status, 200,
        "case \"restored onto its own set\": expected HTTP 200 associating {original}, got \
         {status} with body {body}"
    );

    // The composed rows carry the SAME length of suffix as the set this service just minted,
    // which is what makes them the values a caller filling an id's digits produces.
    let minted_suffix = suffix_of("the minted set", &minted);
    assert_eq!(
        minted_suffix.len(),
        LONG_FORM_DIGITS,
        "case \"the minted set\": expected a {LONG_FORM_DIGITS}-digit suffix on {minted:?}, got \
         {len} digits",
        len = minted_suffix.len()
    );

    for (case, id) in composed_ids() {
        assert_ne!(
            id, minted,
            "case {case:?}: the row must not be the minted set's own id {minted:?}"
        );

        let (status, body) = associate(&router, &id, &vpc_id).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS} for {id:?}, got {status} with body \
             {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, MALFORMED,
            "case {case:?}: expected the code {MALFORMED:?} for {id:?}, got {code:?} in {body}"
        );
        let expected_message = invalid_id_message(&id);
        let message = error_message(&body);
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected the message {expected_message:?}, got {message:?}"
        );
    }

    // Nothing the table sent was written: the VPC still reports the set it was created with.
    let reported = reported_dhcp_options_id(&router, "after every refusal", &vpc_id).await;
    assert_eq!(
        reported, original,
        "case \"after every refusal\": expected {vpc_id} to still report {original:?}, got \
         {reported:?}"
    );

    // And the readable value still serves afterwards: the screen refuses what it cannot read
    // and nothing else.
    let (status, body) = associate(&router, &minted, &vpc_id).await;
    assert_eq!(
        status, 200,
        "case \"the minted set after the refusals\": expected HTTP 200 associating {minted}, \
         got {status} with body {body}"
    );
    let reported =
        reported_dhcp_options_id(&router, "the minted set after the refusals", &vpc_id).await;
    assert_eq!(
        reported, minted,
        "case \"the minted set after the refusals\": expected {vpc_id} to report {minted:?}, \
         got {reported:?}"
    );
}
