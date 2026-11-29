// SPDX-License-Identifier: CC0-1.0

//! WHICH of a step's statements the cluster's step runner resolves itself, reached through the
//! crate's PUBLIC surface.
//!
//! THE RULE this suite covers: the work a step's command submits is read off that command
//! once, and only the statements whose answer follows from the metastore ALONE are the
//! runner's to resolve — a read, and a change to the metastore's own partitions. A statement
//! the cluster's SQL CLIENT performs instead — its own session-configuration command, and one
//! that writes the data of a table the metastore holds — is no work this runner reads at all,
//! because the step performs its command line with that client as one of the session's
//! programs; a statement whose effect this emulator applies nowhere is work it reads and
//! cannot account for.
//!
//! The end-to-end behaviour each class produces is asserted over the wire
//! (`crate::glue_catalog_table_writes` for the writes, `crate::glue_metastore_steps` and
//! `crate::glue_metastore_partition_ddl` for the rest); what this adds is the reading itself,
//! over the statement forms those suites do not each carry.

use service_com_amazonaws_emr_elasticmapreduce::state::read_step_work;

/// The jar whose arguments are a command line.
const COMMAND_RUNNER: &str = "command-runner.jar";

/// The work one statement submits: how many statements it is and whether this runner can
/// account for them, or `None` for a statement the client performs itself.
type ReadWork = Option<(usize, bool)>;

/// The work `statement` submits, as the runner reads it off a bare SQL client invocation.
fn work_of(statement: &str) -> ReadWork {
    let args = [
        "spark-sql".to_string(),
        "-e".to_string(),
        statement.to_string(),
    ];
    read_step_work(COMMAND_RUNNER, &args).map(|work| (work.statements, work.accountable))
}

/// Rows differ along the class the statement falls in: a read, a partition change, a write of
/// a table's own data (in each form the client performs), the client's own `set`, and an
/// effect this emulator applies nowhere.
#[test]
fn only_a_statement_the_metastore_alone_answers_is_the_runners_to_resolve() {
    // (case, the statement, the work the runner reads: (statements, accountable))
    let rows: [(&str, &str, ReadWork); 9] = [
        (
            "a read, which the runner resolves against the metastore",
            "SELECT count(*) FROM db.orders",
            Some((1, true)),
        ),
        (
            "a change to the metastore's own partitions",
            "ALTER TABLE db.orders ADD PARTITION (dt='2026-01-02') LOCATION 's3://b/p/'",
            Some((1, true)),
        ),
        (
            "a VALUES insert, which the client performs against the table's data",
            "INSERT INTO db.orders VALUES (1, 'alpha')",
            None,
        ),
        (
            "an insert from a query over another table",
            "INSERT INTO db.orders SELECT id, label FROM db.staging",
            None,
        ),
        (
            "an insert that overwrites the table's data",
            "INSERT OVERWRITE TABLE db.orders VALUES (9, 'omega')",
            None,
        ),
        (
            "an insert naming the target's columns",
            "INSERT INTO db.orders (label, id) VALUES ('gamma', 3)",
            None,
        ),
        (
            "the client's own session-configuration command",
            "SET hive.exec.parallel=true",
            None,
        ),
        (
            "an effect this emulator applies nowhere",
            "DROP TABLE db.orders",
            Some((1, false)),
        ),
        (
            "a change to the rows a table already holds, which is another of those",
            "UPDATE db.orders SET label = 'beta' WHERE id = 1",
            Some((1, false)),
        ),
    ];
    for (case, statement, expected) in rows {
        let actual = work_of(statement);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}
