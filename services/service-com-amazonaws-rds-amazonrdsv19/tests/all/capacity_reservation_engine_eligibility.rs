// SPDX-License-Identifier: CC0-1.0

//! How `CreateDBCapacityReservation` resolves the `Engine` a request names.
//!
//! RULE: `Engine` is "the database engine to reserve capacity for" and publishes its own
//! value list, so its VALUE is a request parameter resolved against that list before any
//! configuration or capacity question is asked: every value outside the list — an engine of
//! another control plane this front door serves, a custom engine, a published name in another
//! case, a name that is no engine at all — is refused with HTTP 400 and
//! `InvalidParameterValue`, carrying the sentence that names the rejected value and then the
//! engines capacity CAN be reserved for, and nothing is stored; every value inside it is
//! accepted and reserves capacity for that engine.
//!
//! The rows span what the rule generalises over: EVERY engine the member's value list
//! publishes (read off the service's own table, so a drift in it fails here), and the kinds of
//! value that fall outside the list — a sibling control plane's engine, two custom engines, a
//! published name whose case the list does not publish, and a value that names no database
//! engine anywhere. The name-pattern leg of the same validation stage rides along, because the
//! member's own `@pattern` refusal has to keep answering the constraint report it answers now.
//!
//! Source: `smithy_query(query="doc", shape="CreateDBCapacityReservationRequest",
//! member="Engine")` for the value list, and
//! `smithy_query(query="shape", shape="DBCapacityReservationName")` for the pattern.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, each request is a real awsQuery form POST, and every
//! assertion reads the XML the emulator answered with.

use service_com_amazonaws_rds_amazonrdsv19::state::DB_CAPACITY_RESERVATION_ENGINES;

use crate::db_capacity_reservations::{create_in, read_reservation};
use crate::db_instances::{emulator, expect_error, expect_ok, text, REGION};

/// The error code Amazon RDS answers a parameter value its member does not take with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The fault a lookup answers for a reservation nothing answers to.
const NOT_FOUND: &str = "DBCapacityReservationNotFound";

/// The DB instance class every create below reserves, which every published engine is offered
/// in: the only subject under test is the engine.
const CLASS: &str = "db.m5.large";

/// The create one row makes: the four members every reservation needs, with `engine` and the
/// reservation's own name.
fn create_members(name: &str, engine: &str) -> Vec<(String, String)> {
    vec![
        ("DBCapacityReservationName".to_string(), name.to_string()),
        ("Engine".to_string(), engine.to_string()),
        ("DBInstanceClass".to_string(), CLASS.to_string()),
        ("CapacityPerAvailabilityZone".to_string(), "1".to_string()),
        (
            "AvailabilityZones.AvailabilityZone.1".to_string(),
            format!("{REGION}a"),
        ),
    ]
}

/// The sentence a request naming an engine outside the published list is refused with.
fn expected_refusal(engine: &str) -> String {
    format!(
        "Unsupported engine type: {engine}. Supported types are: {}.",
        DB_CAPACITY_RESERVATION_ENGINES.join(", ")
    )
}

/// RULE: every engine the member's value list publishes is accepted, and the reservation is
/// read back reserving capacity for exactly that engine.
#[tokio::test]
async fn every_engine_the_member_publishes_reserves_capacity() {
    let router = emulator();

    for (index, engine) in DB_CAPACITY_RESERVATION_ENGINES.iter().enumerate() {
        let case = format!("the published engine {engine}");
        let name = format!("emu-cre-ok-{index}");
        let created = expect_ok(
            &case,
            create_in(&router, REGION, &create_members(&name, engine)).await,
        );
        let reported = text(&created, "Engine");
        assert_eq!(
            reported, *engine,
            "case {case:?}: expected the created reservation to reserve capacity for \
             {engine:?}, got {reported:?}"
        );

        // ...and the STORE agrees: the engine is read back through the report.
        let read = expect_ok(&case, read_reservation(&router, REGION, &name).await);
        let stored = text(&read, "Engine");
        assert_eq!(
            stored, *engine,
            "case {case:?}: expected the stored reservation to carry {engine:?}, got \
             {stored:?}"
        );
    }
}

/// One value outside the published list, and what it is.
struct IneligibleRow {
    case: &'static str,
    engine: &'static str,
}

/// The kinds of value the list does not carry.
const INELIGIBLE: &[IneligibleRow] = &[
    IneligibleRow {
        case: "an engine of a sibling control plane this front door serves",
        engine: "docdb",
    },
    IneligibleRow {
        case: "another sibling control plane's engine",
        engine: "neptune",
    },
    IneligibleRow {
        case: "a custom engine of an engine family the list does carry",
        engine: "custom-oracle-ee",
    },
    IneligibleRow {
        case: "a custom engine of another family",
        engine: "custom-sqlserver-se",
    },
    IneligibleRow {
        case: "a published engine name in a case the list does not publish",
        engine: "MySQL",
    },
    IneligibleRow {
        case: "a value that names no database engine at all",
        engine: "not-an-engine",
    },
];

/// RULE: a value outside the published list is refused as the parameter value it is, with the
/// sentence that names the rejected engine and the engines capacity can be reserved for, and
/// nothing is stored.
#[tokio::test]
async fn an_engine_outside_the_published_list_is_refused_as_a_parameter_value() {
    let router = emulator();

    for (index, row) in INELIGIBLE.iter().enumerate() {
        let case = row.case;
        // The service's own table and this suite agree on which engines are reservable: a
        // row that drifted into the published list would fail here rather than quietly
        // assert the refusal of an engine that is offered.
        assert!(
            !DB_CAPACITY_RESERVATION_ENGINES.contains(&row.engine),
            "case {case:?}: {:?} must sit outside the published list",
            row.engine
        );

        let name = format!("emu-cre-bad-{index}");
        let refused = expect_error(
            case,
            create_in(&router, REGION, &create_members(&name, row.engine)).await,
            400,
            INVALID_PARAMETER_VALUE,
        );
        let message = text(&refused, "Message");
        let expected = expected_refusal(row.engine);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal {expected:?}, got {message:?}"
        );
        // The list is the only place the caller learns which engines can be reserved, so
        // every one of them is in the sentence.
        for engine in DB_CAPACITY_RESERVATION_ENGINES {
            assert!(
                message.contains(engine),
                "case {case:?}: expected the refusal to name the reservable engine \
                 {engine:?}, got {message:?}"
            );
        }

        // Nothing was stored for the refused create, so its name still answers to nothing.
        expect_error(
            case,
            read_reservation(&router, REGION, &name).await,
            404,
            NOT_FOUND,
        );
    }
}

/// RULE: the member's own `@pattern` is still refused at the boundary with the service's
/// constraint report — the engine gate above replaced no other leg of this validation stage.
#[tokio::test]
async fn a_name_outside_the_members_pattern_is_still_the_constraint_report() {
    let router = emulator();

    // The rows differ in HOW the name leaves the pattern: a capital letter, a trailing
    // hyphen, a leading digit, and two consecutive hyphens.
    for (case, name) in [
        ("a capital letter", "Emu-Bad-Name"),
        ("a trailing hyphen", "emu-bad-name-"),
        ("a leading digit", "1emu-bad-name"),
        ("two consecutive hyphens", "emu--bad-name"),
    ] {
        let refused = expect_error(
            case,
            create_in(&router, REGION, &create_members(name, "mysql")).await,
            400,
            INVALID_PARAMETER_VALUE,
        );
        let message = text(&refused, "Message");
        let expected = format!(
            "1 validation error detected: Value '{name}' at 'dBCapacityReservationName' \
             failed to satisfy constraint: Member must satisfy regular expression pattern: \
             [a-z](?:-?[a-z0-9]+){{0,15}}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the constraint report {expected:?}, got {message:?}"
        );
    }
}
