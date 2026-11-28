// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the rule that a `ReservedDBInstancesOfferingId` is VALIDATED as a
//! UUID before it is resolved against the offering catalogue.
//!
//! The two operations that resolve that member — `PurchaseReservedDBInstancesOffering`, which
//! buys the offering it names, and `DescribeReservedDBInstancesOfferings`, which reports it —
//! must tell a caller the two conditions apart:
//!
//! * a value that is NOT written as a UUID is a caller error in the id it constructed, so it
//!   is refused HTTP 400 `InvalidParameterValue` with the one sentence that states the
//!   member's form, and nothing of the catalogue is consulted;
//! * a WELL-FORMED id that no offering carries is the modelled 404
//!   `ReservedDBInstancesOfferingNotFound` — the answer that legitimately sends a client back
//!   to re-read the catalogue.
//!
//! The table spans what the rule generalises over: the ways a string can fail to be a
//! canonical UUID (wrong length, a non-hexadecimal digit, hyphens in the wrong places, a
//! missing group, the compact 32-digit spelling, the braced and URN wrappers the parser also
//! admits but the member's form does not, a value with no hyphens at all and one with
//! something appended to a real id), each sent to BOTH operations. The accepted rows are the
//! control: an id read straight out of the catalogue succeeds, a well-formed id the catalogue
//! does not carry is the 404, and the same id upper-cased is still WELL FORMED — hexadecimal
//! is case-insensitive — so it reaches the lookup and gets the 404 rather than the format
//! refusal.
//!
//! Every call goes over the wire as a real awsQuery POST through the router, so a handler that
//! validated nothing could not pass these assertions.

use service_com_amazonaws_rds_amazonrdsv19::state::RESERVED_OFFERING_ID_FORMAT_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, text, texts};

/// The two operations that RESOLVE a `ReservedDBInstancesOfferingId` against the published
/// catalogue, so the member's form is a requirement on both.
const RESOLVING_ACTIONS: [&str; 2] = [
    "PurchaseReservedDBInstancesOffering",
    "DescribeReservedDBInstancesOfferings",
];

/// A canonical UUID of the form `ReservedDBInstancesOfferingId`'s own documentation publishes
/// an example of (`438012d3-4052-4cc7-b2e3-8d3372e0e706`) that this service never issued: well
/// formed, so it passes the format check and reaches the catalogue.
const UNISSUED_OFFERING_ID: &str = "438012d3-4052-4cc7-b2e3-8d3372e0e706";

/// Values that are NOT a canonical UUID, each paired with what is wrong with it.
///
/// `uuid` is the maintained crate the handler parses with; these rows name the spellings a
/// caller actually sends, including the two wrapped forms (`urn:uuid:…` and `{…}`) that a UUID
/// parser accepts but this member's 36-character form does not.
const MALFORMED_OFFERING_IDS: [(&str, &str); 10] = [
    ("a word with hyphens and no hexadecimal", "not-an-offering"),
    ("a short decimal id", "12345"),
    (
        "the compact 32-digit spelling",
        "438012d340524cc7b2e38d3372e0e706",
    ),
    (
        "a group's hyphen missing",
        "438012d34052-4cc7-b2e3-8d3372e0e706",
    ),
    (
        "a non-hexadecimal digit in the first group",
        "438012g3-4052-4cc7-b2e3-8d3372e0e706",
    ),
    (
        "36 characters with the hyphens in the wrong places",
        "4380-12d34052-4cc7-b2e3-8d3372e0e706",
    ),
    (
        "the URN wrapper",
        "urn:uuid:438012d3-4052-4cc7-b2e3-8d3372e0e706",
    ),
    (
        "the braced wrapper",
        "{438012d3-4052-4cc7-b2e3-8d3372e0e706}",
    ),
    (
        "a well-formed id with something appended",
        "438012d3-4052-4cc7-b2e3-8d3372e0e706-extra",
    ),
    (
        "a well-formed id with a group too long",
        "438012d3-4052-4cc7-b2e34-8d3372e0e706",
    ),
];

/// The first offering id the published catalogue reports — an id this service really issued, so
/// it is the row that must still be SERVED.
async fn catalogue_offering_id(router: &MultiServiceRouter) -> String {
    let body = expect_ok(
        "the published catalogue",
        call(
            router,
            "DescribeReservedDBInstancesOfferings",
            &[] as &[(&str, &str)],
        )
        .await,
    );
    let ids = texts(&body, "ReservedDBInstancesOfferingId");
    let first = ids
        .first()
        .expect("the published catalogue must report at least one offering id");
    assert_eq!(
        first.len(),
        36,
        "an issued offering id must be a canonical UUID, got {first:?}"
    );
    first.clone()
}

#[tokio::test]
async fn a_malformed_offering_id_is_refused_before_the_catalogue_is_consulted() {
    let router = emulator();

    for action in RESOLVING_ACTIONS {
        for (why, malformed) in MALFORMED_OFFERING_IDS {
            let case = format!("{action} with {why}: {malformed:?}");
            let body = expect_error(
                &case,
                call(
                    &router,
                    action,
                    &[("ReservedDBInstancesOfferingId", malformed)],
                )
                .await,
                400,
                "InvalidParameterValue",
            );
            let message = text(&body, "Message");
            assert_eq!(
                message, RESERVED_OFFERING_ID_FORMAT_MESSAGE,
                "case {case:?}: expected the member's format sentence, got {message:?}"
            );
            assert!(
                !message.contains(malformed),
                "case {case:?}: the format sentence names the member, not the submitted \
                 value, got {message:?}"
            );
            assert_eq!(
                text(&body, "Type"),
                "Sender",
                "case {case:?}: expected a sender fault, got {body}"
            );
        }
    }

    // Nothing was purchased by any of those refusals: the format check runs before the
    // catalogue and before the store.
    let reservations = expect_ok(
        "the reservation report after the refusals",
        call(&router, "DescribeReservedDBInstances", &[] as &[(&str, &str)]).await,
    );
    assert!(
        texts(&reservations, "ReservedDBInstanceId").is_empty(),
        "a refused purchase must persist no reservation, got {reservations}"
    );
}

#[tokio::test]
async fn a_well_formed_offering_id_reaches_the_catalogue() {
    let router = emulator();
    let issued = catalogue_offering_id(&router).await;

    // The 404 class is reserved for a well-formed id no offering carries — including the
    // upper-cased spelling of a real one, which is well formed (hexadecimal is
    // case-insensitive) but is not an id the catalogue publishes.
    let not_found: [(&str, String); 2] = [
        ("an unissued UUID", UNISSUED_OFFERING_ID.to_string()),
        ("an issued id upper-cased", issued.to_ascii_uppercase()),
    ];
    for action in RESOLVING_ACTIONS {
        for (why, well_formed) in &not_found {
            let case = format!("{action} with {why}: {well_formed:?}");
            let body = expect_error(
                &case,
                call(
                    &router,
                    action,
                    &[("ReservedDBInstancesOfferingId", well_formed.as_str())],
                )
                .await,
                404,
                "ReservedDBInstancesOfferingNotFound",
            );
            let message = text(&body, "Message");
            assert_eq!(
                message,
                format!("ReservedDBInstanceOffering {well_formed} not found."),
                "case {case:?}: expected the not-found sentence naming the id, got {message:?}"
            );
        }
    }

    // And the id the catalogue itself published is SERVED by both operations: the format check
    // refuses nothing this service issued.
    let reported = expect_ok(
        "a report of the issued offering",
        call(
            &router,
            "DescribeReservedDBInstancesOfferings",
            &[("ReservedDBInstancesOfferingId", issued.as_str())],
        )
        .await,
    );
    assert_eq!(
        texts(&reported, "ReservedDBInstancesOfferingId"),
        vec![issued.clone()],
        "expected the one issued offering to be reported, got {reported}"
    );

    let purchased = expect_ok(
        "a purchase of the issued offering",
        call(
            &router,
            "PurchaseReservedDBInstancesOffering",
            &[("ReservedDBInstancesOfferingId", issued.as_str())],
        )
        .await,
    );
    assert_eq!(
        text(&purchased, "ReservedDBInstancesOfferingId"),
        issued,
        "expected the purchase to carry the offering it was bought from, got {purchased}"
    );

    // Round trip: the reservation the purchase persisted is the one the report reads back,
    // under the offering id it was bought from.
    let reservation_id = text(&purchased, "ReservedDBInstanceId");
    let read_back = expect_ok(
        "the reservation read back by its offering",
        call(
            &router,
            "DescribeReservedDBInstances",
            &[("ReservedDBInstancesOfferingId", issued.as_str())],
        )
        .await,
    );
    assert!(
        texts(&read_back, "ReservedDBInstanceId").contains(&reservation_id),
        "expected the purchased reservation {reservation_id:?} to be reported, got {read_back}"
    );
}
