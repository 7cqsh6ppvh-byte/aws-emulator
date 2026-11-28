// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHOSE wording an identifier refusal carries on this one Query front
//! door, which serves Amazon RDS and the two sibling control planes (`src/service.rs`).
//!
//! The rule under test: a value a create OFFERS as the identifier of the resource it creates
//! is held to the one identifier rule its member publishes ("Must contain from 1 to N
//! letters, numbers, or hyphens. First character must be a letter. Can't end with a hyphen
//! or contain two consecutive hyphens"), and the refusal is worded by the CONTROL PLANE whose
//! engine the request names: the Amazon DocumentDB control plane states the whole rule and
//! names the member at fault, echoing nothing, while Amazon RDS and Amazon Neptune word it by
//! the subject that member carries — `Invalid database cluster identifier:  <value>` for a DB
//! cluster, with the rejected value exactly as the request spelled it (the two spaces after
//! the colon are part of that wording). Both are the Query API's `InvalidParameterValue` at
//! HTTP 400, and neither creates anything.
//!
//! The tables span what the rule generalises over: the ENGINE (both sibling control planes,
//! both Aurora engines and a Multi-AZ one) crossed with WHICH clause the value breaks and the
//! shape of the value (a character outside the alphabet, punctuation, upper case, non-ASCII,
//! a leading digit, a leading hyphen, a trailing hyphen, two consecutive hyphens, a value
//! past every engine's length bound, and a value with a space in it). A second table pins the
//! other side: an identifier INSIDE the rule is created and read back for each engine.
//!
//! Every call goes over the wire through the harness in `db_instances.rs`, so each assertion
//! reads the XML this emulator itself answered with.

use crate::db_instances::{call, emulator, expect_error, expect_ok, text};

/// The Query API error code every refusal below carries.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The sentence pair the Amazon DocumentDB control plane words every identifier refusal with:
/// it names the member at fault, states the whole rule and echoes nothing of the value.
/// Written out here rather than read from the crate, so a drift in it fails this test.
fn states_the_rule(member: &str) -> String {
    format!(
        "The parameter {member} is not a valid identifier. Identifiers must begin with a \
         letter; must contain only ASCII letters, digits, and hyphens; and must not end with \
         a hyphen or contain two consecutive hyphens."
    )
}

/// The subject wording: the subject the member is named by, then the rejected value as the
/// request spelled it. The two spaces after the colon are part of it.
fn names_the_subject(subject: &str, value: &str) -> String {
    format!("Invalid {subject}:  {value}")
}

/// One engine this front door creates clusters for: whether its control plane states the rule
/// rather than naming the member's subject.
struct EngineRow {
    case: &'static str,
    engine: &'static str,
    states_the_rule: bool,
}

/// Every engine `CreateDBClusterMessage$Engine` and the two sibling control planes publish a
/// cluster form for: `docdb` (Amazon DocumentDB), `neptune` (Amazon Neptune), the two Aurora
/// engines and `mysql` (a Multi-AZ DB cluster).
const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "the Amazon DocumentDB control plane",
        engine: "docdb",
        states_the_rule: true,
    },
    EngineRow {
        case: "the Amazon Neptune control plane",
        engine: "neptune",
        states_the_rule: false,
    },
    EngineRow {
        case: "an Aurora MySQL cluster",
        engine: "aurora-mysql",
        states_the_rule: false,
    },
    EngineRow {
        case: "an Aurora PostgreSQL cluster",
        engine: "aurora-postgresql",
        states_the_rule: false,
    },
    EngineRow {
        case: "a Multi-AZ DB cluster",
        engine: "mysql",
        states_the_rule: false,
    },
];

/// The subject this front door names a DB cluster's identifier by.
const CLUSTER_SUBJECT: &str = "database cluster identifier";

/// The subject it names a DB instance's identifier by — one word apart from the cluster's.
const INSTANCE_SUBJECT: &str = "database identifier";

/// Values outside the identifier rule, spanning the clauses it states and the shapes a value
/// can break them in. 64 characters is past the longest bound any engine's cluster identifier
/// carries ("from 1 to 63 (for Aurora DB clusters) or 1 to 52 (for Multi-AZ DB clusters)"),
/// so one row covers the length clause for every engine.
fn rejected_values() -> Vec<(&'static str, String)> {
    vec![
        ("an underscore", "emu_cpw_cl".to_string()),
        ("upper case and punctuation", "Emu_CPW_Cl!".to_string()),
        ("a dot", "emu.cpw.cl".to_string()),
        ("a space", "emu cpw cl".to_string()),
        ("a non-ASCII letter", "emu-cpw-clé".to_string()),
        ("a leading digit", "9emu-cpw-cl".to_string()),
        ("a leading hyphen", "-emu-cpw-cl".to_string()),
        ("a trailing hyphen", "emu-cpw-cl-".to_string()),
        ("two consecutive hyphens", "emu--cpw-cl".to_string()),
        (
            "one character past every engine's length bound",
            format!("e{}", "a".repeat(63)),
        ),
    ]
}

#[tokio::test]
async fn a_cluster_identifier_refusal_is_worded_by_the_control_plane_the_engine_names() {
    let router = emulator();

    for engine_row in ENGINES {
        for (value_case, value) in rejected_values() {
            let case = format!("{}, {value_case}", engine_row.case);
            let body = expect_error(
                &case,
                call(
                    &router,
                    "CreateDBCluster",
                    &[
                        ("DBClusterIdentifier", value.as_str()),
                        ("Engine", engine_row.engine),
                    ],
                )
                .await,
                400,
                INVALID_PARAMETER_VALUE,
            );
            let message = text(&body, "Message");
            if engine_row.states_the_rule {
                let expected = states_the_rule("DBClusterIdentifier");
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
                assert!(
                    !message.contains(value.as_str()),
                    "case {case:?}: this wording echoes nothing the request carried, got \
                     {message:?}"
                );
            } else {
                let expected = names_the_subject(CLUSTER_SUBJECT, &value);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
            }

            // Either way the create stored nothing: the identifier it named resolves to no
            // cluster.
            let (status, described) = call(
                &router,
                "DescribeDBClusters",
                &[("DBClusterIdentifier", value.as_str())],
            )
            .await;
            assert_ne!(
                status, 200,
                "case {case:?}: a refused create leaves nothing to describe, got {described}"
            );
        }
    }
}

#[tokio::test]
async fn an_instance_identifier_refusal_is_worded_by_the_control_plane_the_engine_names() {
    let router = emulator();

    // The DB INSTANCE identifier, whose wording splits on the clause for this front door's
    // own API — the subject for a value that is no identifier TOKEN of the member at all, the
    // rule for a token breaking one of the two hyphen rules — while the control plane that
    // states the rule carries that one sentence for either clause.
    for engine_row in [
        ("the Amazon DocumentDB control plane", "docdb", true),
        ("the Amazon Neptune control plane", "neptune", false),
        ("an Amazon RDS engine", "postgres", false),
    ] {
        let (case_prefix, engine, states_the_rule_for_every_clause) = engine_row;
        for (value_case, value, breaks_a_hyphen_rule) in [
            ("an underscore", "emu_cpw_db", false),
            ("a leading digit", "9emu-cpw-db", false),
            ("a trailing hyphen", "emu-cpw-db-", true),
            ("two consecutive hyphens", "emu--cpw-db", true),
        ] {
            let case = format!("{case_prefix}, {value_case}");
            let body = expect_error(
                &case,
                call(
                    &router,
                    "CreateDBInstance",
                    &[
                        ("DBInstanceIdentifier", value),
                        ("Engine", engine),
                        ("DBInstanceClass", "db.m5.large"),
                    ],
                )
                .await,
                400,
                INVALID_PARAMETER_VALUE,
            );
            let message = text(&body, "Message");
            let expected = if states_the_rule_for_every_clause || breaks_a_hyphen_rule {
                states_the_rule("DBInstanceIdentifier")
            } else {
                names_the_subject(INSTANCE_SUBJECT, value)
            };
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_identifier_inside_the_rule_is_created_on_every_control_planes_engine() {
    let router = emulator();

    // Aurora-style clusters, one per control plane: a Multi-AZ cluster needs members of its
    // own and is created in the suites that cover that cluster type.
    for (case, engine) in [
        ("the Amazon DocumentDB control plane", "docdb"),
        ("the Amazon Neptune control plane", "neptune"),
        ("an Aurora MySQL cluster", "aurora-mysql"),
        ("an Aurora PostgreSQL cluster", "aurora-postgresql"),
    ] {
        // Mixed case: "This parameter is stored as a lowercase string", so the identifier is
        // read back folded.
        let requested = format!("EMU-CPW-Ok-{engine}");
        let stored = requested.to_ascii_lowercase();
        expect_ok(
            case,
            call(
                &router,
                "CreateDBCluster",
                &[
                    ("DBClusterIdentifier", requested.as_str()),
                    ("Engine", engine),
                ],
            )
            .await,
        );
        let described = expect_ok(
            case,
            call(
                &router,
                "DescribeDBClusters",
                &[("DBClusterIdentifier", stored.as_str())],
            )
            .await,
        );
        let read_back = text(&described, "DBClusterIdentifier");
        assert_eq!(
            read_back, stored,
            "case {case:?}: expected the cluster to be stored as {stored:?}, got \
             {read_back:?} in {described}"
        );
    }
}
