// SPDX-License-Identifier: CC0-1.0

//! The GROUPS a cluster's database holds, and what a session they scope reaches.
//!
//! The rule under test: **a Redshift database runs its authorization DDL — the
//! group statements and the `GRANT`/`REVOKE` forms that name a group, a user or
//! `PUBLIC` — against its own catalogue of principals, and that catalogue is
//! what decides access**: a session reaches the objects of a schema only when it
//! holds `USAGE` on that schema (as its owner, as the cluster's admin user, or
//! through a privilege granted to it, to `PUBLIC`, or to a group it belongs to),
//! and reads a relation only when it holds `SELECT` on that relation; anything
//! else is refused `42501` with the sentence a PostgreSQL-derived warehouse
//! words that refusal with.
//!
//! The groups a session belongs to are the ones its credential joined it to —
//! `GetClusterCredentials$DbGroups`, "the names of existing database groups that
//! the user named in DbUser will join for the current session" — and the ones a
//! statement of this endpoint put it in (`ALTER GROUP … ADD USER`), which is what
//! makes a group-scoped credential observable at all.
//!
//! The rows span what the rule generalises over: the principal a privilege is
//! granted to (a group, a user, `PUBLIC`), the object it is granted on (a
//! schema, one relation, every relation of a schema), the session that holds it
//! (the admin user, a member, a non-member), and the statement kind the check
//! gates (a read, a write).

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, PostgresSession, Rows, Transport,
    MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_lifecycle::Emulator;

/// The database every case below runs against.
const DATABASE: &str = "devdb";

/// The group the cases scope a credential to.
const GROUP: &str = "dbg_group";

/// The schema whose objects that group is granted on.
const SCHEMA: &str = "seeded";

/// Open a session on a serving cluster's published endpoint as the ADMIN user,
/// and answer the session beside the endpoint it is on.
async fn admin_session(emulator: &Emulator, identifier: &str) -> (PostgresSession, String, u16) {
    let described = available_cluster(
        emulator,
        identifier,
        &[("ClusterType", "single-node"), ("DBName", DATABASE)],
    )
    .await;
    let (address, port) = endpoint_of(identifier, &described);
    let session = postgres_login(
        identifier,
        emulator,
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .unwrap_or_else(|refusal| {
        panic!("case {identifier}: the admin user must be admitted, got {refusal:?}")
    });
    (session, address, port)
}

/// Run a statement that must be served.
async fn run(session: &mut PostgresSession, case: &str, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must be served, got {refusal:?}"))
}

/// Mint a temporary credential for `db_user`, joined to `groups`, and open a
/// session with it.
async fn session_for(
    emulator: &Emulator,
    case: &str,
    identifier: &str,
    address: &str,
    port: u16,
    db_user: &str,
    groups: &[&str],
) -> PostgresSession {
    let mut params: Vec<(String, String)> = vec![
        ("ClusterIdentifier".to_string(), identifier.to_string()),
        ("DbUser".to_string(), db_user.to_string()),
        ("DbName".to_string(), DATABASE.to_string()),
        ("AutoCreate".to_string(), "true".to_string()),
    ];
    for (position, group) in groups.iter().enumerate() {
        params.push((
            format!("DbGroups.DbGroup.{}", position + 1),
            (*group).to_string(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let answer = emulator.call("GetClusterCredentials", &borrowed).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the credential to be issued, got {} with body {}",
        answer.status, answer.body
    );
    let user = answer
        .text("DbUser")
        .unwrap_or_else(|| panic!("case {case:?}: expected a DbUser, got {}", answer.body));
    let password = answer
        .text("DbPassword")
        .unwrap_or_else(|| panic!("case {case:?}: expected a DbPassword, got {}", answer.body));
    postgres_login(
        case,
        emulator,
        address,
        port,
        Transport::Plaintext,
        &user,
        &password,
        Some(DATABASE),
    )
    .await
    .unwrap_or_else(|refusal| {
        panic!("case {case:?}: the minted credential must be admitted, got {refusal:?}")
    })
}

/// RULE: every statement of the group family is served on a cluster's endpoint
/// and applied to the database's own catalogue of principals, and the catalogue
/// it wrote is what the next statement of the family reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_group_family_is_served_and_read_back() {
    let emulator = Emulator::new();
    let (mut session, _address, _port) = admin_session(&emulator, "group-ddl").await;
    for (case, sql) in [
        ("a group of no members", format!("CREATE GROUP {GROUP}")),
        (
            "a group created with its members",
            format!("CREATE GROUP loaders WITH USER {MASTER_USER}"),
        ),
        ("the schema the grants name", format!("CREATE SCHEMA {SCHEMA}")),
        (
            "a table of that schema",
            format!("CREATE TABLE {SCHEMA}.rows_held (id INT, note VARCHAR(16))"),
        ),
        (
            "usage on the schema",
            format!("GRANT USAGE ON SCHEMA {SCHEMA} TO GROUP {GROUP}"),
        ),
        (
            "select on its relation",
            format!("GRANT SELECT ON {SCHEMA}.rows_held TO GROUP {GROUP}"),
        ),
        (
            "select on every relation of it",
            format!("GRANT SELECT ON ALL TABLES IN SCHEMA {SCHEMA} TO GROUP loaders"),
        ),
        (
            "a membership",
            format!("ALTER GROUP {GROUP} ADD USER {MASTER_USER}"),
        ),
        (
            "a membership withdrawn",
            format!("ALTER GROUP {GROUP} DROP USER {MASTER_USER}"),
        ),
        ("a group renamed", "ALTER GROUP loaders RENAME TO bulk".to_string()),
        ("a group dropped", "DROP GROUP bulk".to_string()),
    ] {
        run(&mut session, case, &sql).await;
    }
    // The catalogue answers for what it holds: the group that is there, the one
    // that is not, the user that is not, and the schema that is not — each in
    // the warehouse's own words and under its own condition code.
    for (case, sql, code, message) in [
        (
            "a group the database already holds",
            format!("CREATE GROUP {GROUP}"),
            "42710",
            format!("group \"{GROUP}\" already exists"),
        ),
        (
            "a group that was dropped",
            "DROP GROUP bulk".to_string(),
            "42704",
            "group \"bulk\" does not exist".to_string(),
        ),
        (
            "a grant to a group that is not there",
            format!("GRANT USAGE ON SCHEMA {SCHEMA} TO GROUP bulk"),
            "42704",
            "group \"bulk\" does not exist".to_string(),
        ),
        (
            "a membership for a user the database does not hold",
            format!("ALTER GROUP {GROUP} ADD USER nosuchuser"),
            "42704",
            "user \"nosuchuser\" does not exist".to_string(),
        ),
        (
            "a grant on a schema the database does not hold",
            format!("GRANT USAGE ON SCHEMA nowhere TO GROUP {GROUP}"),
            "42P01",
            "schema \"nowhere\" does not exist".to_string(),
        ),
        (
            "a grant on a relation the database does not hold",
            format!("GRANT SELECT ON {SCHEMA}.missing TO GROUP {GROUP}"),
            "42P01",
            format!("relation \"{SCHEMA}.missing\" does not exist"),
        ),
    ] {
        let refusal = session
            .query(&sql)
            .await
            .expect_err(&format!("case {case:?}: {sql:?} must be refused"));
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            (code, message.as_str()),
            "case {case:?}: expected {code} {message:?}, got {refusal:?}"
        );
    }
}

/// RULE: a session reaches a schema's objects only through a privilege it holds
/// — and a credential scoped to a group holds exactly what that group was
/// granted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_group_scoped_credential_holds_what_its_group_was_granted() {
    let emulator = Emulator::new();
    let identifier = "group-privileges";
    let (mut admin, address, port) = admin_session(&emulator, identifier).await;
    for (case, sql) in [
        ("the group", format!("CREATE GROUP {GROUP}")),
        ("the schema", format!("CREATE SCHEMA {SCHEMA}")),
        (
            "the table",
            format!("CREATE TABLE {SCHEMA}.rows_held (id INT, note VARCHAR(16))"),
        ),
        (
            "the seeded row",
            format!("INSERT INTO {SCHEMA}.rows_held (id, note) VALUES (1, 'seed')"),
        ),
        (
            "usage on the schema",
            format!("GRANT USAGE ON SCHEMA {SCHEMA} TO GROUP {GROUP}"),
        ),
        (
            "select on the table",
            format!("GRANT SELECT ON {SCHEMA}.rows_held TO GROUP {GROUP}"),
        ),
    ] {
        run(&mut admin, case, &sql).await;
    }
    // The admin user owns the schema it created, so it reads its own table
    // without holding any grant.
    let owned = run(
        &mut admin,
        "the owner's own read",
        &format!("SELECT note FROM {SCHEMA}.rows_held"),
    )
    .await;
    assert_eq!(
        owned.only(),
        Some("seed"),
        "case the owner's own read: expected the seeded row, got {owned:?}"
    );

    // A credential scoped to the group reads the seeded row.
    let mut inside = session_for(
        &emulator,
        "a credential inside the group",
        identifier,
        &address,
        port,
        "inuser",
        &[GROUP],
    )
    .await;
    let read = run(
        &mut inside,
        "a credential inside the group",
        &format!("SELECT note FROM {SCHEMA}.rows_held"),
    )
    .await;
    assert_eq!(
        read.only(),
        Some("seed"),
        "case a credential inside the group: expected the seeded row, got {read:?}"
    );

    // A credential scoped to NO group is refused at the schema, in the
    // warehouse's own words.
    let mut outside = session_for(
        &emulator,
        "a credential outside the group",
        identifier,
        &address,
        port,
        "outuser",
        &[],
    )
    .await;
    for (case, sql) in [
        (
            "a read outside the group",
            format!("SELECT note FROM {SCHEMA}.rows_held"),
        ),
        (
            "a write outside the group",
            format!("INSERT INTO {SCHEMA}.rows_held (id, note) VALUES (2, 'no')"),
        ),
        (
            "a read of a relation of that schema that is not there",
            format!("SELECT note FROM {SCHEMA}.other"),
        ),
    ] {
        let refusal = outside
            .query(&sql)
            .await
            .expect_err(&format!("case {case:?}: {sql:?} must be refused"));
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            ("42501", format!("permission denied for schema {SCHEMA}").as_str()),
            "case {case:?}: expected the insufficient-privilege refusal, got {refusal:?}"
        );
    }

    // A membership the database records reaches the same session: the user
    // outside the group is put in it, and from then on it reads.
    run(
        &mut admin,
        "the membership that restores the read",
        &format!("ALTER GROUP {GROUP} ADD USER outuser"),
    )
    .await;
    let restored = run(
        &mut outside,
        "the read a membership restores",
        &format!("SELECT note FROM {SCHEMA}.rows_held"),
    )
    .await;
    assert_eq!(
        restored.only(),
        Some("seed"),
        "case the read a membership restores: expected the seeded row, got {restored:?}"
    );

    // And a privilege the group loses is a privilege the session loses with it.
    run(
        &mut admin,
        "the privilege revoked",
        &format!("REVOKE USAGE ON SCHEMA {SCHEMA} FROM GROUP {GROUP}"),
    )
    .await;
    let revoked = inside
        .query(&format!("SELECT note FROM {SCHEMA}.rows_held"))
        .await
        .expect_err("case the revoked privilege: the read must be refused");
    assert_eq!(
        revoked.code, "42501",
        "case the revoked privilege: expected the insufficient-privilege class, got {revoked:?}"
    );
}
