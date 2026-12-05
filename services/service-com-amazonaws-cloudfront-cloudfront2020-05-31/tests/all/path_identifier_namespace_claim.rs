// SPDX-License-Identifier: CC0-1.0

//! WHICH submitted path identifier a route refuses UNREAD, across the two surfaces whose
//! identifiers are written in different forms, end to end over HTTP.
//!
//! The rule under test: an operation addressed by a path identifier may refuse a value unread
//! only where the value could be no identifier CloudFront ever issued FOR THE ADDRESSED KIND —
//! every member carrying one is a plain `string` `@httpLabel` the model constrains no further
//! (`smithy_query(query="operation",operation="GetAnycastIpList,UpdateAnycastIpList,\
//! GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,\
//! DeleteFieldLevelEncryptionConfig,DeleteFieldLevelEncryptionProfile")` reports no `@pattern`
//! and no `@length`), so neither a width nor a body alphabet is a constraint to refuse a value
//! on. Two things about a value say no identifier of the addressed kind could have been written
//! as it:
//!
//! * it is written in NONE of the forms that kind's identifiers are written in — for a kind
//!   whose identifiers carry a namespace LABEL (the Anycast static IP list, `ipl-…`) that means
//!   neither under a label nor in the alphabet an entity identifier is written in; for a kind of
//!   the ENTITY mint (the field-level encryption records, `C…` and `P…`) it means outside that
//!   alphabet — decimal digits and uppercase ASCII letters, carrying no separator and no lower
//!   case;
//! * or it is written in that alphabet but CLAIMS a namespace of this mint the addressed kind
//!   does not own: it opens with one of the letters this service issues identifiers under (`E`
//!   for the distribution family, `K` for a public key, `P` for a field-level encryption profile,
//!   `C` for a field-level encryption configuration) without being written exactly as the
//!   addressed kind's own identifiers are issued — that letter over a body of the issued width.
//!
//! EVERY other value is resolved against the STORE, and the resource it holds none of is the
//! resource reported ABSENT: WHICH identifier of a kind was ever issued is a property of the
//! store rather than of the value, and the width this service mints at is one width CloudFront
//! writes an identifier in rather than the only one — so a value of the alphabet under a letter
//! no kind of this service issues an identifier under, or under a leading digit, is carried
//! through at ANY width, narrower and wider than the one this service issues at alike.
//!
//! The two surfaces answer that refusal differently, which is what makes them worth driving
//! together: the Anycast static IP list's routes model an argument error, so an identifier they
//! cannot read is `InvalidArgument` (HTTP 400) with the sentence naming the member it arrived in,
//! while the field-level encryption records' routes model one not-found code and no argument
//! error, so both conditions travel as that code's 404 and the MESSAGE is the whole of what tells
//! them apart.
//!
//! The rows span what the rule generalises over, on both surfaces:
//!
//! * the LEADING CHARACTER of a value of the identifier alphabet: each namespace letter this
//!   service issues an identifier under, a letter no kind issues one under, and a leading digit;
//! * the WIDTH of its body: a single character, one short of the width this service issues an
//!   identifier at, that width itself, one past it, and well above it (the shape a caller writes
//!   when it makes an identifier up);
//! * the FORMS written outside the alphabet: a lower-case hyphenated name, a minted identifier
//!   recased, a UUID and a bare word — which the two surfaces read differently, since a value
//!   under a namespace LABEL is one form a list's identifier is written in and no form a
//!   field-level encryption record's is;
//! * and, on the Anycast static IP list, the namespace LABEL its own identifiers carry: the
//!   label, separator and body width this service mints under, another label under the other
//!   separator, and a label with its separator dropped.
//!
//! Every width and namespace letter is read off an identifier this emulator really issued, so no
//! width here is written out by hand. Both sentences of each surface are fixed text, so no row
//! may see its value echoed back, and the resources this account really holds are read at their
//! own identifiers afterwards: these are reporting calls and refused mutations, so none of them
//! may change what a later caller sees.
//!
//! The harnesses are the crate's own, reused rather than copied: the Anycast static IP list's
//! create, read and update ([`crate::anycast_ip_list_lifecycle`],
//! [`crate::anycast_ip_list_update`]) and the field-level encryption identifier harness
//! ([`crate::field_level_encryption_identifier_width_and_namespace`]).

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::{
    id_format_invalid_message, ANYCAST_IP_LIST_NOT_FOUND_MESSAGE, IP_ADDRESS_TYPE_IPV4,
    IP_ADDRESS_TYPE_IPV6,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::anycast_ip_list_lifecycle::{create_anycast_ip_list, get_anycast_ip_list, Create};
use crate::anycast_ip_list_update::update_anycast_ip_list;
use crate::distribution_lifecycle::{emulator, Answer};
use crate::field_level_encryption_config_lifecycle::get_config;
use crate::field_level_encryption_identifier_width_and_namespace::{
    address, assert_refusal, namespace_letter_of, reads_the_form, seed, Kind, NAMESPACE_LETTERS,
    UNREADABLE_IDENTIFIER,
};
use crate::field_level_encryption_profile_lifecycle::get_profile;

/// The name the Anycast static IP list this suite stands up is created under.
const LIST_NAME: &str = "namespaceclaimlist";

/// A letter no kind of this service issues an identifier under, so a value carrying it claims no
/// namespace for a route to read.
const UNISSUED_NAMESPACE: char = 'W';

/// A body of `width` characters of the identifier alphabet, cycling its digits and uppercase
/// letters so no row is a value this emulator ever minted.
fn body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// One value of the identifier ALPHABET, and what the rule says about it.
struct Candidate {
    case: String,
    id: String,
    /// Whether the value claims a namespace of this mint the addressed kind does not own, which
    /// is the whole of what makes a value of the alphabet unreadable.
    claims_another_namespace: bool,
}

/// Every value of the identifier alphabet this suite submits, for a kind whose identifiers are
/// issued under `own` (or under a namespace label, where `own` is [`None`]) at `issued`
/// characters: each namespace letter of this mint, a letter no kind issues one under and a
/// leading digit, over bodies from one character to well above the issued width.
fn candidates_of_the_alphabet(own: Option<char>, issued: usize) -> Vec<Candidate> {
    let mut rows = Vec::new();
    for opening in NAMESPACE_LETTERS
        .into_iter()
        .chain([UNISSUED_NAMESPACE, '7'])
    {
        let claims_a_namespace = NAMESPACE_LETTERS.contains(&opening);
        for (width, width_case) in [
            (1, "a single character"),
            (issued - 1, "one character short of the issued width"),
            (issued, "the issued width"),
            (issued + 1, "one character past the issued width"),
            (issued + 9, "well above the issued width"),
        ] {
            let id = format!("{opening}{}", body(width - 1));
            rows.push(Candidate {
                case: format!("{opening:?} over a body of {width_case}"),
                claims_another_namespace: claims_a_namespace
                    && !(own == Some(opening) && width == issued),
                id,
            });
        }
    }
    rows
}

/// The values written OUTSIDE the identifier alphabet every surface's rows share: the other form
/// CloudFront issues an identifier in, and a bare word. Each caller adds the rows whose reading
/// is its own surface's — a value under a namespace LABEL is one form a list's identifier is
/// written in and no form a field-level encryption record's is — and the one row built from its
/// own minted identifier.
fn outside_the_alphabet() -> Vec<(String, String)> {
    vec![
        (
            "a UUID, the other form CloudFront issues an identifier in".to_string(),
            "3f2504e0-4f89-41d3-9a0c-0305e82c3301".to_string(),
        ),
        ("a bare word".to_string(), "nope".to_string()),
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

/// Create the one Anycast static IP list the rows are asserted beside and report `(Id, ETag)`.
async fn live_list(router: &MultiServiceRouter) -> (String, String) {
    let create = Create {
        case: "the list the namespace-claim rule is asserted around",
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

/// RULE, on the surface whose identifiers carry a namespace LABEL: an Anycast static IP list `Id`
/// of the entity-identifier alphabet claiming a namespace of this mint is the argument the route
/// cannot read (400 `InvalidArgument`), because no list's identifier comes from that namespace,
/// while one claiming none is resolved against the store at any width and answers the absent
/// list (404 `EntityNotFound`) — on the read and on the update alike, and before the `If-Match`
/// the update carries.
#[tokio::test]
async fn an_anycast_list_refuses_only_an_identifier_claiming_another_namespace() {
    let router = emulator();
    let (id, etag) = live_list(&router).await;
    // The width this service issues an ENTITY identifier at, read off a value this emulator
    // really minted for one of the kinds of that mint rather than written out here.
    let seeded = seed(&router).await;
    let issued = seeded.minted(Kind::Config).len();

    let absent = (
        404,
        "EntityNotFound".to_string(),
        ANYCAST_IP_LIST_NOT_FOUND_MESSAGE.to_string(),
    );
    let unreadable = (
        400,
        "InvalidArgument".to_string(),
        id_format_invalid_message("Id"),
    );

    // A list's identifiers carry a namespace LABEL, so no letter of the entity mint is this
    // kind's own: `own` is `None`.
    let mut rows: Vec<(String, String, bool)> = candidates_of_the_alphabet(None, issued)
        .into_iter()
        .map(|row| (row.case, row.id, row.claims_another_namespace))
        .collect();
    // The forms a namespaced identifier is written in, none of which may refuse a value: the
    // label, separator and body width this service mints under, another label under the other
    // separator, and a label this service never mints over a far longer body.
    for (case, candidate) in [
        (
            "the label, separator and body width this service mints under",
            "ipl-00000000000000000".to_string(),
        ),
        (
            "another namespace label under the other separator",
            "aip_1A2B3C4D5E6F7G8H9J0K1L".to_string(),
        ),
        (
            "a label this service never mints over a body of 32 digits",
            "zz_99999999999999999999999999999999".to_string(),
        ),
        (
            // A name a caller writes for a resource of its own is written as a namespace label
            // over a body too: it could have been issued, so the store is what answers for it.
            "a lower-case hyphenated name, which carries a namespace label too",
            "no-such-resource-at-all".to_string(),
        ),
    ] {
        rows.push((case.to_string(), candidate, false));
    }
    // And the values of no identifier form at all: the minted label upper-cased, the label with
    // its separator dropped, and the shapes a caller writes by hand.
    for (case, candidate) in outside_the_alphabet().into_iter().chain([
        (
            "the minted identifier upper-cased".to_string(),
            id.to_uppercase(),
        ),
        (
            "the minted label with its separator dropped".to_string(),
            id.replacen('-', "", 1),
        ),
    ]) {
        rows.push((case, candidate, true));
    }

    for (case, candidate, unreadable_row) in &rows {
        let expected = if *unreadable_row {
            unreadable.clone()
        } else {
            absent.clone()
        };
        let read = get_anycast_ip_list(&router, candidate).await;
        assert_eq!(
            stated(&read),
            expected,
            "case {case} ({candidate:?}) on GetAnycastIpList: expected {expected:?}, got {:?} in \
             {}",
            stated(&read),
            read.raw
        );
        // The update reads its identifier the same way, before the precondition it would be
        // checked against: the list's current version is presented, so no row can be answered by
        // the precondition instead.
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
            expected,
            "case {case} ({candidate:?}) on UpdateAnycastIpList: expected {expected:?}, got {:?} \
             in {}",
            stated(&written),
            written.raw
        );
        // Both sentences are fixed text: nothing the request submitted reaches the wire. Read
        // only of a value long enough for its presence to mean something, since a single
        // character of the alphabet occurs in the envelope's own element names.
        if candidate.len() >= 8 {
            assert!(
                !read.raw.contains(candidate.as_str()),
                "case {case}: the refusal echoed {candidate:?} back in {}",
                read.raw
            );
        }
    }

    // The list that really exists is still served, at the version and the address type its
    // create handed back: every refusal above answered an identifier rather than the store.
    let read = get_anycast_ip_list(&router, &id).await;
    assert_eq!(
        read.status, 200,
        "case the live list: expected HTTP 200, got {} ({})",
        read.status, read.raw
    );
    assert_eq!(
        read.header("etag"),
        etag,
        "case the live list: a refused call must spend no version token, got {}",
        read.raw
    );
    assert_eq!(
        read.root().text_at("IpAddressType"),
        Some(IP_ADDRESS_TYPE_IPV4),
        "case the live list: it must still run under the type it was created with, got {}",
        read.raw
    );
}

/// RULE, on the surface whose identifiers come from the ENTITY mint: a field-level encryption
/// record's `Id` of the identifier alphabet claiming a namespace this kind does not own — another
/// kind's letter, or its own letter at a width no identifier is issued at — is the identifier the
/// route reports it cannot READ, while one claiming no namespace at all is resolved against the
/// store at any width and answers the record that is ABSENT, under the one not-found code either
/// way. Every operation addressed by one of these identifiers decides it the same way, bar the
/// configuration's RESOURCE read, whose own recorded contract reads no form at all.
#[tokio::test]
async fn a_field_level_encryption_route_refuses_only_an_identifier_claiming_another_namespace() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        let minted = seeded.minted(kind).to_string();
        let own = namespace_letter_of(&minted);
        let issued = minted.len();

        let rows: Vec<(String, String, bool)> = candidates_of_the_alphabet(Some(own), issued)
            .into_iter()
            .map(|row| (row.case, row.id, row.claims_another_namespace))
            .chain(
                outside_the_alphabet()
                    .into_iter()
                    .chain([
                        (
                            "the minted identifier in lower case".to_string(),
                            minted.to_lowercase(),
                        ),
                        (
                            "a lower-case hyphenated name of no identifier form".to_string(),
                            "no-such-resource-at-all".to_string(),
                        ),
                    ])
                    .map(|(case, id)| (case, id, true)),
            )
            .collect();

        for (case, candidate, unreadable_row) in &rows {
            assert_ne!(
                candidate, &minted,
                "case {case:?}: the value submitted must not be the identifier the store holds"
            );
            for (operation, answer) in address(&router, kind, candidate, &seeded).await {
                let expected = if *unreadable_row && reads_the_form(operation) {
                    UNREADABLE_IDENTIFIER
                } else {
                    kind.absent()
                };
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({candidate:?})"),
                    kind.code(),
                    expected,
                );
            }
        }
    }

    // Both seeded records are still served at their own identifiers, so every refusal above
    // answered an identifier rather than the store the refused updates and deletes ran against.
    for (case, answer) in [
        (
            "the seeded configuration",
            get_config(&router, &seeded.config_id).await,
        ),
        (
            "the seeded profile",
            get_profile(&router, &seeded.profile_id).await,
        ),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case}: expected it to be served after every refusal, got {} with {}",
            answer.status, answer.raw
        );
    }
}
