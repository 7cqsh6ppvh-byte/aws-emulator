// SPDX-License-Identifier: CC0-1.0

//! An Anycast static IP list `Id` written in the alphabet an ENTITY identifier is written in
//! is RESOLVED against the store, end to end over HTTP.
//!
//! RULE: `GetAnycastIpList$Id` and `UpdateAnycastIpList$Id` are plain `string` `@httpLabel`s
//! the model constrains no further
//! (`smithy_query(query="operation",operation="GetAnycastIpList,UpdateAnycastIpList")` — no
//! `@pattern`, no `@length`), so a value written in a form an identifier of this kind could
//! have been issued in — under a namespace label, or in the alphabet an entity identifier is
//! written in (decimal digits and uppercase ASCII, carrying no separator, at any width) under a
//! letter no kind of this service issues an identifier under — could have been
//! issued, and WHICH identifier of such a form was issued is a property of the STORE alone.
//! The target is therefore resolved FIRST: an identifier of that class no stored list answers
//! to is the list that is ABSENT (`EntityNotFound`, HTTP 404, this resource's fixed
//! not-found sentence), whatever the `If-Match` precondition carries and whatever the body
//! submits. The form table of the whole surface lives in
//! [`crate::anycast_ip_list_identifier_forms`]; what this suite pins is that the answer for an
//! identifier of this class is INVARIANT across the dimensions the handler reads after the
//! lookup — so the lookup really does come first — while a value written in NEITHER form stays
//! the argument the operation cannot read.
//!
//! The rows differ along what the rule generalises over: the width and composition of the
//! identifier (digits alone, uppercase letters alone, both mixed, one character and far wider
//! than any id this service mints), crossed with every `If-Match` the mutation can carry (the
//! live list's
//! current version, a value that is no version token and a well-formed token never minted) and
//! every body it can submit (an address type it could apply, no members at all, and an IPAM
//! CIDR range nothing can parse).
//!
//! The wire harness is [`crate::distribution_lifecycle`]'s, the create and read
//! [`crate::anycast_ip_list_lifecycle`]'s and the update writer
//! [`crate::anycast_ip_list_update`]'s, reused rather than copied.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::{
    id_format_invalid_message, ANYCAST_IP_LIST_NOT_FOUND_MESSAGE, IP_ADDRESS_TYPE_IPV4,
    IP_ADDRESS_TYPE_IPV6,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::anycast_ip_list_lifecycle::{create_anycast_ip_list, get_anycast_ip_list, Create};
use crate::anycast_ip_list_update::update_anycast_ip_list;
use crate::distribution_lifecycle::{emulator, Answer};

/// The name the live list this suite is asserted around is created under.
const LIST_NAME: &str = "entityidlist";

/// An IPAM CIDR configuration no update can apply: no octet of an IPv4 address reaches 300, so
/// a row submitting it would be refused on its BODY if the body were read first.
const UNPARSEABLE_RANGE: [(&str, &str); 1] = [(
    "300.1.1.0/24",
    "arn:aws:ec2::000000000000:ipam-pool/ipam-pool-unparseable",
)];

/// Identifiers written in the alphabet an entity identifier is written in, under a letter no
/// kind of this service issues an identifier under, that no create in this suite handed out:
/// `(case, value)`.
///
/// The rows vary the two things the alphabet leaves open — the width and the mix of digits and
/// letters — because neither is a constraint the model puts on the member: the widths this
/// service mints at are forms CloudFront writes an identifier in, never the only ones.
fn never_issued_entity_identifiers() -> Vec<(&'static str, String)> {
    vec![
        ("digits alone", "0123456789".to_string()),
        ("uppercase letters alone", "ZZZZZZZZZZZZZ".to_string()),
        ("letters and digits mixed", "IAL1A2B3C4D5E6".to_string()),
        ("one letter wide", "Q".to_string()),
        ("one digit wide", "7".to_string()),
        (
            "far wider than any id this service mints",
            "A".repeat(64),
        ),
    ]
}

/// Every `If-Match` the update can run under: the live list's current version, a value that is
/// no version token at all, and a well-formed token this service never minted. `IfMatch` is a
/// required member, so there is no row without one.
fn if_match_forms(current: &str) -> Vec<(&'static str, String)> {
    vec![
        ("the live list's current version", current.to_string()),
        ("a value that is no version token", "not-a-version".to_string()),
        (
            "a well-formed token never minted",
            "E1PDK09ESLDGHD".to_string(),
        ),
    ]
}

/// What an answer states, as the three things a refusal is: `(status, code, message)`.
fn stated(answer: &Answer) -> (u16, String, String) {
    (
        answer.status,
        answer.error_code().to_string(),
        answer
            .root()
            .find_text("Message")
            .unwrap_or_default()
            .to_string(),
    )
}

/// The one answer every row of the class has to carry: the absent list, under this resource's
/// fixed not-found sentence.
fn absent_list() -> (u16, String, String) {
    (
        404,
        "EntityNotFound".to_string(),
        ANYCAST_IP_LIST_NOT_FOUND_MESSAGE.to_string(),
    )
}

/// Create the one list every row is asserted beside and report `(Id, ETag)`.
async fn live_list(router: &MultiServiceRouter) -> (String, String) {
    let create = Create {
        case: "the list the entity-identifier rule is asserted around",
        name: LIST_NAME.to_string(),
        ip_count: 3,
        ip_address_type: Some(IP_ADDRESS_TYPE_IPV4),
        ipam_cidr_configs: Vec::new(),
        tags: Vec::new(),
    };
    let answer = create_anycast_ip_list(router, &create.xml()).await;
    assert_eq!(
        answer.status, 202,
        "case {}: expected HTTP 202 from the create, got {} ({})",
        create.case, answer.status, answer.raw
    );
    (
        answer.root().text_at("Id").unwrap_or_default().to_string(),
        answer.header("etag").to_string(),
    )
}

#[tokio::test]
async fn an_entity_form_identifier_no_list_holds_is_the_absent_list_on_both_routes() {
    let router = emulator();
    let (id, etag) = live_list(&router).await;
    let expected = absent_list();

    for (case, candidate) in never_issued_entity_identifiers() {
        // The READ resolves such an identifier against the store: nothing holds it, so the
        // list is reported absent rather than the identifier reported unreadable.
        let read = get_anycast_ip_list(&router, &candidate).await;
        assert_eq!(
            stated(&read),
            expected,
            "case {case} ({candidate:?}) on GetAnycastIpList: expected {expected:?}, got {:?} \
             in {}",
            stated(&read),
            read.raw
        );

        // The MUTATION resolves it before the precondition it would be checked against and
        // before anything the body submits, so every combination of the two answers exactly
        // what the read answered.
        for (header_case, if_match) in if_match_forms(&etag) {
            for (body_case, ip_address_type, ipam_cidr_configs) in [
                (
                    "an address type it could apply",
                    Some(IP_ADDRESS_TYPE_IPV6),
                    None,
                ),
                ("no members at all", None, None),
                (
                    "an IPAM CIDR range nothing can parse",
                    None,
                    Some(&UNPARSEABLE_RANGE[..]),
                ),
            ] {
                let answer = update_anycast_ip_list(
                    &router,
                    &candidate,
                    Some(&if_match),
                    ip_address_type,
                    ipam_cidr_configs,
                )
                .await;
                assert_eq!(
                    stated(&answer),
                    expected,
                    "case {case} ({candidate:?}) on UpdateAnycastIpList with \
                     {header_case} and {body_case}: expected {expected:?}, got {:?} in {}",
                    stated(&answer),
                    answer.raw
                );
            }
        }
    }

    // Nothing above touched the list that exists: it still runs under the address type its
    // create submitted, at the version that create minted.
    let read = get_anycast_ip_list(&router, &id).await;
    assert_eq!(
        read.status, 200,
        "case the live list: expected HTTP 200, got {} ({})",
        read.status, read.raw
    );
    assert_eq!(
        read.root().text_at("IpAddressType"),
        Some(IP_ADDRESS_TYPE_IPV4),
        "case the live list: it must still run under the type it was created with, got {}",
        read.raw
    );
    assert_eq!(
        read.header("etag"),
        etag,
        "case the live list: a refused call must spend no version token, got {}",
        read.raw
    );
}

#[tokio::test]
async fn a_value_of_neither_identifier_form_is_still_unreadable_and_the_list_is_served() {
    let router = emulator();
    let (id, etag) = live_list(&router).await;
    let unreadable = (
        400,
        "InvalidArgument".to_string(),
        id_format_invalid_message("Id"),
    );

    // The contrast the rule stands on: a value written in NEITHER form an identifier of this
    // kind could have been issued in — the alphabet broken by one character of another case, by
    // one character outside it, a label with no separator, a bare word, the list's own name, a
    // lone separator, and the form another CloudFront family mints its identifiers in, which
    // claims that family's namespace — is the argument the operation cannot read, on both
    // routes.
    for (case, candidate) in [
        ("the alphabet with one lower-case character", "IAL1a2B3C4D5E6"),
        ("the alphabet with a character no identifier carries", "IAL1A2B3C4D5E6."),
        ("a namespace label with its separator dropped", "ipl0123456789abcdef0"),
        ("a bare word", "nope"),
        ("the list's own name", LIST_NAME),
        ("a lone separator", "-"),
        (
            "the form another CloudFront family mints its identifiers in",
            "EDFDVBD6EXAMPLE",
        ),
    ] {
        let read = get_anycast_ip_list(&router, candidate).await;
        assert_eq!(
            stated(&read),
            unreadable,
            "case {case} ({candidate:?}) on GetAnycastIpList: expected {unreadable:?}, got {:?} \
             in {}",
            stated(&read),
            read.raw
        );
        let written = update_anycast_ip_list(
            &router,
            candidate,
            Some(&etag),
            Some(IP_ADDRESS_TYPE_IPV6),
            None,
        )
        .await;
        assert_eq!(
            stated(&written),
            unreadable,
            "case {case} ({candidate:?}) on UpdateAnycastIpList: expected {unreadable:?}, got \
             {:?} in {}",
            stated(&written),
            written.raw
        );
    }

    // And the identifier the create really issued is served by both routes: the update lands
    // and the read answers from the record it wrote.
    let updated =
        update_anycast_ip_list(&router, &id, Some(&etag), Some(IP_ADDRESS_TYPE_IPV6), None).await;
    assert_eq!(
        updated.status, 200,
        "case the live list: expected HTTP 200 from the update, got {} ({})",
        updated.status, updated.raw
    );
    let read = get_anycast_ip_list(&router, &id).await;
    assert_eq!(
        read.root().text_at("IpAddressType"),
        Some(IP_ADDRESS_TYPE_IPV6),
        "case the live list: expected the type the update submitted, got {}",
        read.raw
    );
}
