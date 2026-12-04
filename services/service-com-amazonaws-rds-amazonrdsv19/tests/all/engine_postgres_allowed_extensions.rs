// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the GUARDRAIL an Amazon RDS for PostgreSQL instance's
//! `rds.allowed_extensions` parameter is on its engine.
//!
//! The rule under test: the parameter "specifies the extensions that can be installed on the DB
//! instance" (Amazon RDS User Guide, "Restricting installation of PostgreSQL extensions"), so a
//! `CREATE EXTENSION` naming an extension the parameter does not list is refused by the engine —
//! the privilege condition, SQLSTATE `42501` and `permission denied to create extension
//! "<name>"` — however many control files the instance ships, while the parameter's own default
//! (`*`) admits every one of them.
//!
//! The table spans what the rule generalises over: whether the parameter is set at all, the
//! value it is set to (a list, the default `*`, a list written with other spacing and case), the
//! extension named (one in the list, one left out, one the instance has no control file for),
//! and the `CASCADE` path, where the requirement an extension pulls in is held to the same
//! list.
//!
//! Nothing here waits out a span: the instance is brought to `available` by polling a reporting
//! call, through the helper the engine-endpoint suites share.

use crate::db_instance_engine_endpoint::{
    available_instance, parameter_group, postgres_login, PostgresSession, Refusal, Transport,
};
use crate::db_instances::emulator;

/// The master user every instance here is created with, and its test password.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";
/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// The engine version and the matching DB parameter group family every instance here is
/// created with.
const POSTGRES_VERSION: &str = "16.4";
const POSTGRES_FAMILY: &str = "postgres16";

/// The parameter under test.
const ALLOWED_EXTENSIONS: &str = "rds.allowed_extensions";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// An instance whose parameter group sets `rds.allowed_extensions` to `allowed` (or that runs
/// on the default group, where `allowed` is `None`), with a session open on its endpoint.
async fn session_on(
    identifier: &str,
    allowed: Option<&str>,
) -> (smithy_server_runtime::MultiServiceRouter, PostgresSession) {
    let router = emulator();
    let mut create: Vec<(&str, String)> = params!["EngineVersion" => POSTGRES_VERSION].to_vec();
    if let Some(allowed) = allowed {
        let group = format!("{identifier}-group");
        parameter_group(&router, &group, POSTGRES_FAMILY, ALLOWED_EXTENSIONS, allowed).await;
        create.push(("DBParameterGroupName", group));
    }
    let (address, port) = available_instance(&router, identifier, "postgres", &create).await;
    let session = postgres_login(
        &address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    (router, session)
}

/// One row of the default table: the case, the value the group sets, the statement, and whether
/// it is admitted.
type DefaultRow<'a> = (&'a str, Option<&'a str>, &'a str, bool);

/// What a statement the parameter keeps out is refused with: the SQLSTATE a client branches on
/// and the sentence naming the extension it asked for.
fn not_supported(name: &str) -> Refusal {
    Refusal {
        code: "42501".to_string(),
        message: format!("permission denied to create extension \"{name}\""),
    }
}

#[tokio::test]
async fn an_extension_the_parameter_does_not_list_is_refused() {
    let (_router, mut session) =
        session_on("emu-pg-allowed-ext", Some("pgcrypto,vector")).await;
    // (case, the statement, the refusal it takes — or none, for one the list admits)
    let cases: &[(&str, &str, Option<Refusal>)] = &[
        (
            "an extension the list carries",
            "CREATE EXTENSION pgcrypto",
            None,
        ),
        (
            "another extension the list carries, named in quotes",
            "CREATE EXTENSION \"vector\"",
            None,
        ),
        (
            "an extension the list leaves out",
            "CREATE EXTENSION \"hstore\"",
            Some(not_supported("hstore")),
        ),
        (
            "the same extension named without quotes",
            "CREATE EXTENSION citext",
            Some(not_supported("citext")),
        ),
        (
            // The guardrail is in front of the control files: an extension the instance
            // ships nothing for is kept out by the list first, as a managed engine does.
            "an extension the instance has no control file for",
            "CREATE EXTENSION nonesuch",
            Some(not_supported("nonesuch")),
        ),
        (
            // `IF NOT EXISTS` is not a way past it either: the extension is not installed.
            "an extension the list leaves out, under IF NOT EXISTS",
            "CREATE EXTENSION IF NOT EXISTS hstore",
            Some(not_supported("hstore")),
        ),
        (
            // The extension itself is held to the list before anything it requires.
            "an extension the list leaves out, asking for CASCADE",
            "CREATE EXTENSION aws_s3 CASCADE",
            Some(not_supported("aws_s3")),
        ),
    ];
    for (case, sql, expected) in cases {
        let answer = session.query(sql).await;
        match expected {
            Some(expected) => {
                let refusal = answer
                    .err()
                    .unwrap_or_else(|| panic!("case {case:?}: {sql:?} must be refused"));
                assert_eq!(
                    &refusal, expected,
                    "case {case:?}: expected {expected:?}, got {refusal:?}"
                );
            }
            None => {
                if let Err(refusal) = answer {
                    panic!("case {case:?}: {sql:?} must run, got {refusal:?}");
                }
            }
        }
    }
    // What the instance HOLDS is what the list admitted: the catalog carries the two
    // extensions that were installed and neither of the ones that were refused.
    let installed = session
        .query("SELECT extname FROM pg_extension ORDER BY extname")
        .await
        .expect("the catalog must be readable");
    let names: Vec<String> = installed
        .rows
        .iter()
        .map(|row| row.first().cloned().flatten().unwrap_or_default())
        .collect();
    assert_eq!(
        names,
        vec![
            "pgcrypto".to_string(),
            "plpgsql".to_string(),
            "vector".to_string()
        ],
        "expected only the extensions the list admitted, got {names:?}"
    );
}

#[tokio::test]
async fn the_parameters_own_default_admits_every_extension_the_instance_ships() {
    // (case, the value the group sets, the statement, whether it is admitted)
    let rows: &[DefaultRow<'_>] = &[
        (
            "an instance whose group sets no such parameter",
            None,
            "CREATE EXTENSION \"hstore\"",
            true,
        ),
        (
            "an instance whose parameter carries the default",
            Some("*"),
            "CREATE EXTENSION \"hstore\"",
            true,
        ),
        (
            // The entries are read however the caller spelled them, as PostgreSQL resolves
            // an extension name against its own control files.
            "a list written with spaces and in another case",
            Some(" HSTORE , pgcrypto "),
            "CREATE EXTENSION \"hstore\"",
            true,
        ),
        (
            "a list of one extension, which keeps the rest out",
            Some("hstore"),
            "CREATE EXTENSION citext",
            false,
        ),
    ];
    for (index, (case, allowed, sql, admitted)) in rows.iter().enumerate() {
        let (_router, mut session) =
            session_on(&format!("emu-pg-allowed-default-{index}"), *allowed).await;
        let answer = session.query(sql).await;
        assert_eq!(
            answer.is_ok(),
            *admitted,
            "case {case:?}: expected admitted={admitted}, got {answer:?}"
        );
    }
    // And an extension no instance ships is still the condition PostgreSQL answers for one,
    // where no list keeps it out first.
    let (_router, mut session) = session_on("emu-pg-allowed-missing", None).await;
    let refusal = session
        .query("CREATE EXTENSION nonesuch")
        .await
        .expect_err("an extension the instance ships nothing for must be refused");
    assert_eq!(
        refusal.message, "extension \"nonesuch\" is not available",
        "expected PostgreSQL's own condition for a missing control file, got {refusal:?}"
    );
    // A requirement `CASCADE` would install is held to the same list as the extension that
    // pulls it in: the list admits `aws_s3`, and the `aws_commons` it requires is kept out.
    let (_router, mut session) = session_on("emu-pg-allowed-cascade", Some("aws_s3")).await;
    let refusal = session
        .query("CREATE EXTENSION aws_s3 CASCADE")
        .await
        .expect_err("a requirement the list leaves out must be refused");
    assert_eq!(
        refusal,
        not_supported("aws_commons"),
        "expected the requirement to be refused by the same guardrail, got {refusal:?}"
    );
    // ... and with both of them listed the install goes through, which is what makes the
    // refusal above the list's doing.
    let (_router, mut session) =
        session_on("emu-pg-allowed-cascade-both", Some("aws_s3,aws_commons")).await;
    if let Err(refusal) = session.query("CREATE EXTENSION aws_s3 CASCADE").await {
        panic!("a list carrying both must admit the install, got {refusal:?}");
    }
}
