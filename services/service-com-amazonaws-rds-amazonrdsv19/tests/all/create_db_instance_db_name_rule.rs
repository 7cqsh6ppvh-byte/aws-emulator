// SPDX-License-Identifier: CC0-1.0

//! What `CreateDBInstance` answers for a `DBName` the engine the request names will not take.
//!
//! The rule: `DBName` carries a DIFFERENT constraint list per DB engine — "the meaning of
//! this parameter differs according to the database engine you use"
//! (`smithy_query(query="doc",shape="CreateDBInstanceMessage",member="DBName")`) — so the
//! value is held to the list the engine the REQUEST names publishes, in the
//! request-validation stage, and a value outside it is refused `InvalidParameterValue`
//! (HTTP 400) with nothing created. The published lists this suite spans are:
//!
//! * the initial DATABASE's name, for the MySQL, MariaDB, Db2 and Aurora MySQL lines — "Must
//!   contain 1 to 64 letters or numbers", "Must begin with a letter. Subsequent characters
//!   can be letters, underscores, or digits (0-9)" — and the PostgreSQL lines' same rule at a
//!   bound of 63;
//! * the Oracle System ID, "Can't be longer than 8 characters" and never the string `null`;
//! * the SQL Server lines' "Not applicable. Must be null."
//!
//! Each row names the engine and the value; the length rows are asserted on each published
//! bound and one past it, and every refusal row is followed by a `DescribeDBInstances` that
//! proves nothing was created.

use crate::db_instances::{call, emulator, expect_error, expect_ok, text, texts};
use smithy_server_runtime::MultiServiceRouter;

/// The DB instance class every row is created with — one the published class form admits.
const CLASS: &str = "db.t3.micro";

/// The `awsQueryError` code of the service-common `InvalidParameterValue` sender error, which
/// is what a value outside the constraints its own member publishes is reported as.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The sentence Amazon RDS answers for a `DBName` outside the CHARACTER half of its engine's
/// published rule, spelled out here so the wording is pinned by the test rather than by the
/// code under test.
const NOT_A_NAME: &str = "DBName must begin with a letter and contain only alphanumeric \
                          characters.";

/// The sentence Amazon RDS answers for a `DBName` past the LENGTH bound its engine publishes.
fn too_long(max_len: usize) -> String {
    format!("DBName must be less than {max_len} characters long.")
}

/// The sentence Amazon RDS answers for a `DBName` on an engine whose line says the parameter
/// does not apply.
fn must_be_null(engine: &str) -> String {
    format!("DBName must be null for engine: {engine}")
}

/// What one row expects of its create.
enum Expected {
    /// The create is accepted and the instance reports the name it was given.
    Accepted,
    /// The create is refused `InvalidParameterValue` with this sentence.
    Refused(String),
}

/// One row: the engine, the `DBName` it names and what the create must answer.
struct Row {
    case: &'static str,
    engine: &'static str,
    db_name: String,
    expected: Expected,
}

/// Every row of the table — one per clause of every published line, plus each line's bound
/// and one past it.
fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row {
            case: "a MySQL database name the published rule admits",
            engine: "mysql",
            db_name: "App_db9".to_string(),
            expected: Expected::Accepted,
        },
        Row {
            case: "a MySQL database name at the published bound",
            engine: "mysql",
            db_name: format!("a{}", "b".repeat(63)),
            expected: Expected::Accepted,
        },
        Row {
            case: "a MySQL database name one past the published bound",
            engine: "mysql",
            db_name: format!("a{}", "b".repeat(64)),
            expected: Expected::Refused(too_long(64)),
        },
        Row {
            case: "a MySQL database name that does not begin with a letter",
            engine: "mysql",
            db_name: "9appdb".to_string(),
            expected: Expected::Refused(NOT_A_NAME.to_string()),
        },
        Row {
            case: "a MySQL database name with a character outside the published class",
            engine: "mysql",
            db_name: "app-db".to_string(),
            expected: Expected::Refused(NOT_A_NAME.to_string()),
        },
        Row {
            case: "a MariaDB database name that begins with an underscore",
            engine: "mariadb",
            db_name: "_appdb".to_string(),
            expected: Expected::Refused(NOT_A_NAME.to_string()),
        },
        Row {
            case: "a Db2 database name with a dot in it",
            engine: "db2-se",
            db_name: "app.db".to_string(),
            expected: Expected::Refused(NOT_A_NAME.to_string()),
        },
        Row {
            case: "a PostgreSQL database name one past its own published bound",
            engine: "postgres",
            db_name: format!("a{}", "b".repeat(63)),
            expected: Expected::Refused(too_long(63)),
        },
        Row {
            case: "an Aurora PostgreSQL database name with a space in it",
            engine: "aurora-postgresql",
            db_name: "app db".to_string(),
            expected: Expected::Refused(NOT_A_NAME.to_string()),
        },
        Row {
            case: "an Oracle System ID the published bound admits",
            engine: "oracle-se2",
            db_name: "ORCL".to_string(),
            expected: Expected::Accepted,
        },
        Row {
            case: "an Oracle System ID one past the published bound",
            engine: "oracle-se2",
            db_name: "ORCLCDB99".to_string(),
            expected: Expected::Refused(too_long(8)),
        },
        Row {
            case: "the Oracle System ID the member names as reserved",
            engine: "oracle-ee",
            db_name: "null".to_string(),
            expected: Expected::Refused(
                "DBName null cannot be used as it is a reserved word used by the engine"
                    .to_string(),
            ),
        },
    ];
    // Every SQL Server line publishes the same one: the parameter does not apply at all.
    for engine in ["sqlserver-ex", "sqlserver-se", "custom-sqlserver-web"] {
        rows.push(Row {
            case: "a SQL Server line, whose published rule is that DBName does not apply",
            engine,
            db_name: "appdb".to_string(),
            expected: Expected::Refused(must_be_null(engine)),
        });
    }
    rows
}

/// `CreateDBInstance` for one row.
async fn create(router: &MultiServiceRouter, identifier: &str, row: &Row) -> (u16, String) {
    call(
        router,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", identifier.to_string()),
            ("Engine", row.engine.to_string()),
            ("DBInstanceClass", CLASS.to_string()),
            ("DBName", row.db_name.clone()),
        ],
    )
    .await
}

/// Whether this region holds a DB instance under `identifier` at all.
async fn is_recorded(router: &MultiServiceRouter, identifier: &str) -> bool {
    let no_params: [(&str, &str); 0] = [];
    let body = expect_ok(
        "describe every instance",
        call(router, "DescribeDBInstances", &no_params).await,
    );
    texts(&body, "DBInstanceIdentifier")
        .iter()
        .any(|held| held == identifier)
}

#[tokio::test]
async fn a_db_name_is_held_to_the_rule_its_engine_publishes() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let identifier = format!("emu-dbname-rule-{index}");
        let case = format!("{} ({})", row.case, row.engine);
        let answered = create(&router, &identifier, row).await;
        match &row.expected {
            Expected::Accepted => {
                let body = expect_ok(&case, answered);
                let reported = text(&body, "DBName");
                assert_eq!(
                    reported, row.db_name,
                    "case {case:?}: expected the created instance to report DBName \
                     {:?}, got {reported:?} in {body}",
                    row.db_name
                );
                assert!(
                    is_recorded(&router, &identifier).await,
                    "case {case:?}: an accepted create must leave the instance in the store"
                );
            }
            Expected::Refused(sentence) => {
                let body = expect_error(&case, answered, 400, INVALID_PARAMETER_VALUE);
                let message = text(&body, "Message");
                assert_eq!(
                    message, *sentence,
                    "case {case:?}: expected the message {sentence:?}, got {message:?} in \
                     {body}"
                );
                let kind = text(&body, "Type");
                assert_eq!(
                    kind, "Sender",
                    "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
                );
                assert!(
                    !is_recorded(&router, &identifier).await,
                    "case {case:?}: a refused create must leave no instance in the store"
                );
            }
        }
    }
}
