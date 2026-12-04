// SPDX-License-Identifier: CC0-1.0

//! The SCHEMAS a Data API database holds: what `CREATE SCHEMA` brings into being, what a name
//! qualified by one resolves to, and what a reference to a relation nothing put in scope is
//! refused with.
//!
//! RULE: the Data API serves Aurora PostgreSQL, and a PostgreSQL database holds its stored
//! objects in named SCHEMAS: `CREATE SCHEMA` defines one, a name qualified by a schema names
//! that schema's own object — so the same object name in two schemas is two relations — and
//! `DROP SCHEMA` removes one, taking its objects with it only when the statement says CASCADE.
//! A schema a statement names and the database does not hold is refused as that (SQLSTATE
//! 3F000), one it already holds is refused as a duplicate (42P06), and a relation of a schema
//! nothing created is the undefined relation it is (42P01).
//!
//! RULE: a column reference a statement QUALIFIES is resolved against the relations that
//! statement's own clauses make visible — a `FROM` item under the name it is known by, which
//! is its alias where it has one. A qualifier none of them answers to is PostgreSQL's missing
//! `FROM`-clause entry for that qualifier (SQLSTATE 42P01, naming the QUALIFIER), and a
//! qualifier they do answer to leaves the column as the fault, named as PostgreSQL names a
//! qualified reference (42703). An unqualified name nothing declares stays the undefined
//! column it is.
//!
//! The suite lives beside the router because the Data API's preconditions are other services'
//! facts: Amazon RDS holds the cluster whose `resourceArn` a call names and whether its HTTP
//! endpoint is on, and Secrets Manager holds the credentials the call authenticates with. A
//! crate-local suite can only ever see one side of it.
//!
//! The rows differ along what the rules generalise over: which statement names the schema (a
//! definition, a read, an insert, an update, a delete, a column reference), whether the schema
//! is one `CREATE SCHEMA` defined, one the database was created with or one nothing created,
//! whether a schema is empty or holds relations when it is dropped, and — for the second rule
//! — whether the qualifier is a relation of the `FROM` clause, its alias, the table an alias
//! hides, a relation of a schema or a relation the statement never names, and which clause the
//! reference is written in.
//!
//! Sources: `smithy_query(query="operation", operation="ExecuteStatement")` on the rdsdata
//! model for the call's own members; PostgreSQL's "Schemas" chapter for the namespace and its
//! "Error Codes" appendix for each SQLSTATE below.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, element, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The database the cluster is created with and every statement below runs against.
const DATABASE: &str = "appdb";

/// The master user the cluster is created with.
const MASTER_USER: &str = "appadmin";

/// How often a poll looks again, and how long it keeps looking: what the poll below waits for
/// is owed by the CLOCK, so it waits for the condition under a generous deadline rather than
/// for a fixed span.
const LOOK: Duration = Duration::from_millis(50);
const DEADLINE: Duration = Duration::from_secs(60);

/// The SQLSTATEs PostgreSQL's "Error Codes" appendix gives the conditions these cases reach:
/// a relation the database does not hold (`undefined_table`, which is also what a missing
/// `FROM`-clause entry carries), a column nothing resolved (`undefined_column`), a schema that
/// is already there (`duplicate_schema`), a name no schema answers to (`invalid_schema_name`),
/// a schema whose objects a plain drop cannot take (`dependent_objects_still_exist`) and an
/// object that is not the caller's (`insufficient_privilege`).
const SQLSTATE_UNDEFINED_TABLE: &str = "42P01";
const SQLSTATE_UNDEFINED_COLUMN: &str = "42703";
const SQLSTATE_DUPLICATE_SCHEMA: &str = "42P06";
const SQLSTATE_INVALID_SCHEMA_NAME: &str = "3F000";
const SQLSTATE_DEPENDENT_OBJECTS_REMAIN: &str = "2BP01";
const SQLSTATE_INSUFFICIENT_PRIVILEGE: &str = "42501";

/// The emulator as it is ASSEMBLED, on one engine: the hops the Data API makes to Amazon RDS
/// and to Secrets Manager are dispatched back into this same router.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One Amazon RDS awsQuery call, answered with the HTTP status and the XML body.
async fn rds(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2014-10-31");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("rds.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("rds"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One Data API `ExecuteStatement`, answered with the HTTP status and the parsed body.
async fn execute(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/Execute")
        .header("host", format!("rds-data.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("rds-data"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The cluster a Data API caller addresses: its ARN and the ARN of the secret holding the
/// credentials a call authenticates with.
struct Cluster {
    arn: String,
    secret_arn: String,
}

impl Cluster {
    /// Create one Aurora PostgreSQL cluster with the Data API turned on and RDS managing the
    /// master user password, waiting until the secret it minted can be used — which is the
    /// credential every statement below authenticates with.
    async fn create(router: &MultiServiceRouter, identifier: &str) -> Self {
        let (status, created) = rds(
            router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", identifier),
                ("Engine", "aurora-postgresql"),
                ("MasterUsername", MASTER_USER),
                ("ManageMasterUserPassword", "true"),
                ("DatabaseName", DATABASE),
                ("EnableHttpEndpoint", "true"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: CreateDBCluster({identifier:?}) must succeed, got {status} with {created}"
        );
        // A Data API call is RUN by a DB instance of the cluster, so the cluster is given
        // the writer AWS needs before any statement is sent: `db.serverless` is the class
        // an Aurora Serverless v2 member is created with
        // (`CreateDBInstance$DBInstanceClass`).
        let member = format!("{identifier}-writer");
        let (status, joined) = rds(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", member.as_str()),
                ("DBClusterIdentifier", identifier),
                ("Engine", "aurora-postgresql"),
                ("DBInstanceClass", "db.serverless"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: CreateDBInstance({member:?}) must succeed, got {status} with {joined}"
        );
        let secret = block_of(&created, "MasterUserSecret").unwrap_or_else(|| {
            panic!("setup: a managed-password cluster reports its secret: {created}")
        });
        let held = Self {
            arn: element(&created, "DBClusterArn"),
            secret_arn: element(secret, "SecretArn"),
        };
        held.await_usable_secret(router, identifier).await;
        held
    }

    /// Poll the cluster until the secret RDS minted for it reports `active`: the credentials
    /// are being created when the call that asked for them answers, and only the clock
    /// settles them.
    async fn await_usable_secret(&self, router: &MultiServiceRouter, identifier: &str) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let (status, read) = rds(
                router,
                "DescribeDBClusters",
                &[("DBClusterIdentifier", identifier)],
            )
            .await;
            assert_eq!(
                status, 200,
                "setup: DescribeDBClusters({identifier:?}) must succeed, got {status} with {read}"
            );
            let reported = block_of(&read, "MasterUserSecret")
                .and_then(|secret| opt_element(secret, "SecretStatus"))
                .unwrap_or_default();
            if reported == "active" {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "setup: the managed secret of {identifier:?} must become usable, last reported \
                 {reported:?} in {read}"
            );
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Run `sql` and answer the parsed response, which must be served.
    async fn run(&self, router: &MultiServiceRouter, case: &str, sql: &str) -> Value {
        let (status, answered) = self.statement(router, sql).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {sql} must be served, got {status} with {answered}"
        );
        answered
    }

    /// Run `sql` and answer the HTTP status and the parsed response, whatever it is.
    async fn statement(&self, router: &MultiServiceRouter, sql: &str) -> (u16, Value) {
        execute(
            router,
            &json!({
                "resourceArn": self.arn,
                "secretArn": self.secret_arn,
                "database": DATABASE,
                "sql": sql,
            }),
        )
        .await
    }

    /// Run `sql`, which must be REFUSED, and answer the message the refusal carries.
    async fn refusal(&self, router: &MultiServiceRouter, case: &str, sql: &str) -> String {
        let (status, refused) = self.statement(router, sql).await;
        assert_eq!(
            status, 400,
            "case {case:?}: {sql} must be refused, got {status} with {refused}"
        );
        refused
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The records of a served answer, each as the list of its column values rendered as text.
fn rows(answered: &Value) -> Vec<Vec<String>> {
    answered
        .get("records")
        .and_then(Value::as_array)
        .map(|records| {
            records
                .iter()
                .map(|record| {
                    record
                        .as_array()
                        .map(|fields| fields.iter().map(field_text).collect())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One `Field` of a record as text, whichever member of that union carries it.
fn field_text(field: &Value) -> String {
    for member in ["stringValue", "longValue", "doubleValue", "booleanValue"] {
        if let Some(value) = field.get(member) {
            return match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
        }
    }
    String::new()
}

/// The first column of every record, in the order the answer reports them.
fn first_column(answered: &Value) -> Vec<String> {
    rows(answered)
        .into_iter()
        .map(|record| record.into_iter().next().unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn a_named_schema_holds_relations_of_its_own() {
    let router = build_router();
    let cluster = Cluster::create(&router, "emu-xsvc-schemas").await;

    // Two schemas a caller defined, beside the one the database was created with, and a
    // relation of the SAME name in each: which rows a statement reads is then decided by the
    // schema it names.
    for (case, ddl) in [
        ("the vault schema", "CREATE SCHEMA vault"),
        ("the archive schema", "CREATE SCHEMA archive"),
        (
            "a table of the default schema",
            "CREATE TABLE widgets (id int PRIMARY KEY, label text NOT NULL)",
        ),
        (
            "a table of the vault schema",
            "CREATE TABLE vault.widgets (id int PRIMARY KEY, label text NOT NULL)",
        ),
        (
            "a table of the archive schema",
            "CREATE TABLE archive.widgets (id int PRIMARY KEY, label text NOT NULL)",
        ),
        (
            // A DELIMITED name holds whatever the caller put between the quotes, the quote
            // itself included: the whole of it is one name of the schema it is qualified by.
            "a table whose own name is delimited",
            "CREATE TABLE vault.\"odd\"\"name\" (id int PRIMARY KEY, label text NOT NULL)",
        ),
    ] {
        let answered = cluster.run(&router, case, ddl).await;
        assert_eq!(
            answered.get("records"),
            None,
            "case {case:?}: a definition returns no result set, got {answered}"
        );
    }
    for (case, insert) in [
        (
            "a row of the default schema",
            "INSERT INTO widgets (id, label) VALUES (1, 'public-one')",
        ),
        (
            "a row of the vault schema",
            "INSERT INTO vault.widgets (id, label) VALUES (1, 'vault-one')",
        ),
        (
            "a row of the archive schema",
            "INSERT INTO archive.widgets (id, label) VALUES (1, 'archive-one')",
        ),
        (
            "a row of the delimited relation",
            "INSERT INTO vault.\"odd\"\"name\" (id, label) VALUES (1, 'odd-one')",
        ),
    ] {
        cluster.run(&router, case, insert).await;
    }

    /// One row: a statement naming a relation through a schema, and the first column of every
    /// record it must answer with.
    struct Row {
        case: &'static str,
        sql: &'static str,
        expected: &'static [&'static str],
    }
    let reads: &[Row] = &[
        Row {
            case: "the bare name reads the default schema",
            sql: "SELECT label FROM widgets",
            expected: &["public-one"],
        },
        Row {
            case: "a qualified name reads that schema",
            sql: "SELECT label FROM vault.widgets",
            expected: &["vault-one"],
        },
        Row {
            case: "a delimited name holds what the caller put between the quotes",
            sql: "SELECT label FROM vault.\"odd\"\"name\"",
            expected: &["odd-one"],
        },
        Row {
            case: "the catalog names that relation as the caller delimited it",
            sql: "SELECT table_name FROM information_schema.tables \
                  WHERE table_schema = 'vault' ORDER BY table_name",
            expected: &["odd\"name", "widgets"],
        },
        Row {
            case: "another schema's relation of the same name is another relation",
            sql: "SELECT label FROM archive.widgets",
            expected: &["archive-one"],
        },
        Row {
            case: "a column reference qualified by the schema and the relation",
            sql: "SELECT vault.widgets.label FROM vault.widgets",
            expected: &["vault-one"],
        },
        Row {
            case: "a qualified relation under an alias",
            sql: "SELECT held.label FROM vault.widgets AS held",
            expected: &["vault-one"],
        },
        Row {
            case: "two schemas joined on the key they share",
            sql: "SELECT vault.widgets.label FROM vault.widgets \
                  JOIN archive.widgets ON archive.widgets.id = vault.widgets.id",
            expected: &["vault-one"],
        },
        Row {
            case: "a qualified relation inside a subquery",
            sql: "SELECT label FROM widgets \
                  WHERE id IN (SELECT id FROM vault.widgets)",
            expected: &["public-one"],
        },
        Row {
            case: "the catalog reports the relation under the schema that holds it",
            sql: "SELECT table_schema FROM information_schema.tables \
                  WHERE table_name = 'widgets' ORDER BY table_schema",
            expected: &["archive", "public", "vault"],
        },
        Row {
            case: "the catalog names the relation without its schema",
            sql: "SELECT table_name FROM information_schema.tables \
                  WHERE table_schema = 'vault' AND table_name = 'widgets'",
            expected: &["widgets"],
        },
        Row {
            case: "the catalog reports the columns of a relation of a schema",
            sql: "SELECT column_name FROM information_schema.columns \
                  WHERE table_schema = 'vault' AND table_name = 'widgets' \
                  ORDER BY ordinal_position",
            expected: &["id", "label"],
        },
        Row {
            case: "a schema holds no relation nothing created in it",
            sql: "SELECT table_name FROM information_schema.tables \
                  WHERE table_schema = 'vault' AND table_name = 'gadgets'",
            expected: &[],
        },
    ];
    for row in reads {
        let answered = cluster.run(&router, row.case, row.sql).await;
        let reported = first_column(&answered);
        assert_eq!(
            reported, row.expected,
            "case {:?}: expected {:?}, got {reported:?} from {}",
            row.case, row.expected, row.sql
        );
    }

    // The statements that WRITE through a qualification: each changes the relation of that
    // schema and no other, which the three reads after it show.
    for (case, sql) in [
        (
            "an insert into a schema's relation",
            "INSERT INTO vault.widgets (id, label) VALUES (2, 'vault-two')",
        ),
        (
            "an update of a schema's relation",
            "UPDATE vault.widgets SET label = 'vault-renamed' WHERE id = 1",
        ),
        (
            "a delete from a schema's relation",
            "DELETE FROM vault.widgets WHERE id = 2",
        ),
    ] {
        cluster.run(&router, case, sql).await;
    }
    for (case, sql, expected) in [
        (
            "the schema's relation carries the writes",
            "SELECT label FROM vault.widgets ORDER BY id",
            vec!["vault-renamed".to_string()],
        ),
        (
            "the default schema's relation is untouched",
            "SELECT label FROM widgets ORDER BY id",
            vec!["public-one".to_string()],
        ),
        (
            "the other schema's relation is untouched",
            "SELECT label FROM archive.widgets ORDER BY id",
            vec!["archive-one".to_string()],
        ),
    ] {
        let answered = cluster.run(&router, case, sql).await;
        let reported = first_column(&answered);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?} from {sql}"
        );
    }
}

#[tokio::test]
async fn a_statement_about_a_schema_is_answered_as_postgresql_answers_it() {
    let router = build_router();
    let cluster = Cluster::create(&router, "emu-xsvc-schema-classes").await;

    cluster.run(&router, "the schema", "CREATE SCHEMA vault").await;

    /// One row: a statement about a schema the database does or does not hold, and what the
    /// refusal it earns must name — or nothing at all, for one that is served.
    struct Row {
        case: &'static str,
        sql: &'static str,
        /// The parts of PostgreSQL's own diagnostic, or none for a served statement.
        refused: Option<(&'static str, &'static str)>,
    }
    let rows: &[Row] = &[
        Row {
            case: "a schema the database already holds",
            sql: "CREATE SCHEMA vault",
            refused: Some((
                "schema \"vault\" already exists",
                SQLSTATE_DUPLICATE_SCHEMA,
            )),
        },
        Row {
            case: "a schema the database was created with",
            sql: "CREATE SCHEMA public",
            refused: Some((
                "schema \"public\" already exists",
                SQLSTATE_DUPLICATE_SCHEMA,
            )),
        },
        Row {
            case: "a catalog schema of the database",
            sql: "CREATE SCHEMA information_schema",
            refused: Some((
                "schema \"information_schema\" already exists",
                SQLSTATE_DUPLICATE_SCHEMA,
            )),
        },
        Row {
            case: "a definition that says the schema need not be new",
            sql: "CREATE SCHEMA IF NOT EXISTS vault",
            refused: None,
        },
        Row {
            case: "a second schema of its own",
            sql: "CREATE SCHEMA ledger",
            refused: None,
        },
        Row {
            case: "a relation defined in a schema nothing created",
            sql: "CREATE TABLE ghost.widgets (id int)",
            refused: Some((
                "schema \"ghost\" does not exist",
                SQLSTATE_INVALID_SCHEMA_NAME,
            )),
        },
        Row {
            case: "a view defined in a schema nothing created",
            sql: "CREATE VIEW ghost.names AS SELECT 1 AS one",
            refused: Some((
                "schema \"ghost\" does not exist",
                SQLSTATE_INVALID_SCHEMA_NAME,
            )),
        },
        Row {
            case: "a read of a relation of a schema nothing created",
            sql: "SELECT id FROM ghost.widgets",
            refused: Some((
                "relation \"ghost.widgets\" does not exist",
                SQLSTATE_UNDEFINED_TABLE,
            )),
        },
        Row {
            case: "a read of a relation a schema does not hold",
            sql: "SELECT id FROM vault.gadgets",
            refused: Some((
                "relation \"vault.gadgets\" does not exist",
                SQLSTATE_UNDEFINED_TABLE,
            )),
        },
        Row {
            case: "a drop of a schema nothing created",
            sql: "DROP SCHEMA ghost",
            refused: Some((
                "schema \"ghost\" does not exist",
                SQLSTATE_INVALID_SCHEMA_NAME,
            )),
        },
        Row {
            case: "a drop that says the schema need not be there",
            sql: "DROP SCHEMA IF EXISTS ghost",
            refused: None,
        },
        Row {
            case: "a drop of a schema the database was created with",
            sql: "DROP SCHEMA public",
            refused: Some(("must be owner of schema public", SQLSTATE_INSUFFICIENT_PRIVILEGE)),
        },
        Row {
            case: "a drop of an empty schema of its own",
            sql: "DROP SCHEMA ledger",
            refused: None,
        },
        Row {
            case: "a relation defined in a schema that has just been dropped",
            sql: "CREATE TABLE ledger.entries (id int)",
            refused: Some((
                "schema \"ledger\" does not exist",
                SQLSTATE_INVALID_SCHEMA_NAME,
            )),
        },
    ];
    for row in rows {
        match row.refused {
            None => {
                cluster.run(&router, row.case, row.sql).await;
            }
            Some((sentence, sqlstate)) => {
                let message = cluster.refusal(&router, row.case, row.sql).await;
                assert!(
                    message.contains(sentence) && message.contains(sqlstate),
                    "case {:?}: expected a refusal carrying {sentence:?} and {sqlstate}, \
                     got {message:?} from {}",
                    row.case,
                    row.sql
                );
            }
        }
    }

    // A schema that HOLDS relations is not dropped by a statement that does not say so, and
    // the relations it holds are still there afterwards; the one that says CASCADE takes them
    // with it.
    cluster
        .run(
            &router,
            "a relation of the schema",
            "CREATE TABLE vault.widgets (id int PRIMARY KEY)",
        )
        .await;
    cluster
        .run(
            &router,
            "a second relation of the schema",
            "CREATE TABLE vault.gadgets (id int PRIMARY KEY)",
        )
        .await;
    let case = "a drop of a schema that still holds relations";
    let message = cluster.refusal(&router, case, "DROP SCHEMA vault").await;
    assert!(
        message.contains("cannot drop schema vault because other objects depend on it")
            && message.contains(SQLSTATE_DEPENDENT_OBJECTS_REMAIN),
        "case {case:?}: expected the dependency refusal, got {message:?}"
    );
    let answered = cluster
        .run(&router, case, "SELECT count(*) FROM vault.widgets")
        .await;
    assert_eq!(
        first_column(&answered),
        vec!["0".to_string()],
        "case {case:?}: a refused drop leaves the schema's relations where they were"
    );
    let case = "a drop that takes the schema's relations with it";
    cluster.run(&router, case, "DROP SCHEMA vault CASCADE").await;
    for relation in ["vault.widgets", "vault.gadgets"] {
        let message = cluster
            .refusal(&router, case, &format!("SELECT id FROM {relation}"))
            .await;
        assert!(
            message.contains(&format!("relation \"{relation}\" does not exist"))
                && message.contains(SQLSTATE_UNDEFINED_TABLE),
            "case {case:?}: expected {relation} to be gone with its schema, got {message:?}"
        );
    }
    let case = "a definition in the schema a cascading drop removed";
    let message = cluster
        .refusal(&router, case, "CREATE TABLE vault.widgets (id int)")
        .await;
    assert!(
        message.contains("schema \"vault\" does not exist")
            && message.contains(SQLSTATE_INVALID_SCHEMA_NAME),
        "case {case:?}: expected the schema itself to be gone, got {message:?}"
    );
    // And the relation of the DEFAULT schema that shares its name is untouched by all of it.
    cluster
        .run(
            &router,
            "the default schema is its own namespace",
            "CREATE TABLE widgets (id int PRIMARY KEY)",
        )
        .await;
}

#[tokio::test]
async fn a_qualified_reference_is_resolved_against_the_relations_in_scope() {
    let router = build_router();
    let cluster = Cluster::create(&router, "emu-xsvc-qualifiers").await;

    for (case, ddl) in [
        (
            "the table every reference below is written against",
            "CREATE TABLE things (id int PRIMARY KEY, label text)",
        ),
        ("a schema", "CREATE SCHEMA vault"),
        (
            "a relation of that schema",
            "CREATE TABLE vault.things (id int PRIMARY KEY, label text)",
        ),
        (
            "a table nothing below reads from",
            "CREATE TABLE widgets (id int PRIMARY KEY, label text)",
        ),
    ] {
        cluster.run(&router, case, ddl).await;
    }

    /// One row: a statement carrying a reference the database cannot resolve, the sentence it
    /// must be refused with, the SQLSTATE that sentence carries and the TEXT in the statement
    /// the diagnostic's own `Position` must point at — the reference, as the statement writes
    /// it.
    struct Row {
        case: &'static str,
        sql: &'static str,
        sentence: &'static str,
        sqlstate: &'static str,
        points_at: &'static str,
    }
    let rows: &[Row] = &[
        Row {
            case: "a column qualified by a relation the statement does not read",
            sql: "SELECT widgets.label FROM things",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "widgets.label",
        },
        Row {
            case: "a column qualified by a relation the database does not hold either",
            sql: "SELECT ghosts.label FROM things",
            sentence: "missing FROM-clause entry for table \"ghosts\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "ghosts.label",
        },
        Row {
            case: "a qualifier an alias hides",
            sql: "SELECT things.label FROM things AS held",
            sentence: "missing FROM-clause entry for table \"things\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "things.label",
        },
        Row {
            case: "a qualifier in the condition rather than the projection",
            sql: "SELECT label FROM things WHERE widgets.id = 1",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "widgets.id",
        },
        Row {
            case: "a qualifier in the ordering",
            sql: "SELECT label FROM things ORDER BY widgets.id",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "widgets.id",
        },
        Row {
            case: "a qualifier in an update's condition",
            sql: "UPDATE things SET label = 'x' WHERE widgets.id = 1",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "widgets.id",
        },
        Row {
            case: "a qualifier in a delete's condition",
            sql: "DELETE FROM things WHERE widgets.id = 1",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "widgets.id",
        },
        Row {
            case: "a relation of a schema the statement does not read",
            sql: "SELECT vault.things.label FROM things",
            sentence: "missing FROM-clause entry for table \"things\"",
            sqlstate: SQLSTATE_UNDEFINED_TABLE,
            points_at: "vault.things.label",
        },
        Row {
            case: "a column the relation the statement READS does not declare",
            sql: "SELECT things.missing FROM things",
            sentence: "column things.missing does not exist",
            sqlstate: SQLSTATE_UNDEFINED_COLUMN,
            points_at: "things.missing",
        },
        Row {
            case: "the same, qualified by the alias the statement gave it",
            sql: "SELECT held.missing FROM things AS held",
            sentence: "column held.missing does not exist",
            sqlstate: SQLSTATE_UNDEFINED_COLUMN,
            points_at: "held.missing",
        },
        Row {
            case: "the same, on a relation of a schema the statement reads",
            sql: "SELECT vault.things.missing FROM vault.things",
            sentence: "column things.missing does not exist",
            sqlstate: SQLSTATE_UNDEFINED_COLUMN,
            points_at: "vault.things.missing",
        },
        Row {
            case: "the same, named without the schema that holds the relation",
            sql: "SELECT things.missing FROM vault.things",
            sentence: "column things.missing does not exist",
            sqlstate: SQLSTATE_UNDEFINED_COLUMN,
            points_at: "things.missing",
        },
        Row {
            case: "an unqualified column nothing declares",
            sql: "SELECT missing FROM things",
            sentence: "column \"missing\" does not exist",
            sqlstate: SQLSTATE_UNDEFINED_COLUMN,
            points_at: "missing",
        },
    ];
    for row in rows {
        let message = cluster.refusal(&router, row.case, row.sql).await;
        // PostgreSQL reports a reference it could not resolve with the place that reference
        // starts at in the submitted statement, between the sentence and the SQLSTATE.
        let written_at = row.sql.find(row.points_at).unwrap_or_else(|| {
            panic!(
                "case {:?}: {} is not written in {}",
                row.case, row.points_at, row.sql
            )
        }) + 1;
        assert_eq!(
            message,
            format!(
                "ERROR: {}; Position: {written_at}; SQLState: {}",
                row.sentence, row.sqlstate
            ),
            "case {:?}: expected the diagnostic {:?} under {}, pointing at {}, got {message:?} \
             from {}",
            row.case,
            row.sentence,
            row.sqlstate,
            row.points_at,
            row.sql
        );
    }

    // And a reference the statement CAN resolve is answered with the row, through every
    // qualification the relations in scope answer to.
    cluster
        .run(
            &router,
            "a row to read back",
            "INSERT INTO things (id, label) VALUES (1, 'thing-one')",
        )
        .await;
    for (case, sql) in [
        ("the relation's own name", "SELECT things.label FROM things"),
        (
            "the alias it was given",
            "SELECT held.label FROM things AS held",
        ),
        (
            "the relation of a schema, joined to the one in the default schema",
            "SELECT things.label FROM things LEFT JOIN vault.things \
             ON vault.things.id = things.id",
        ),
    ] {
        let answered = cluster.run(&router, case, sql).await;
        assert_eq!(
            first_column(&answered),
            vec!["thing-one".to_string()],
            "case {case:?}: expected the stored row from {sql}"
        );
    }
}
