// SPDX-License-Identifier: CC0-1.0

//! What a BACKTRACK of an Aurora MySQL DB cluster does to the writes its DATA API door
//! committed.
//!
//! RULE: a DB cluster is one storage behind several doors, so every instant a statement
//! CHANGED the cluster's data is an instant the cluster can be rewound to, whichever door
//! wrote it — `ExecuteStatement` "runs a SQL statement against a database" of the cluster the
//! call addresses. `BacktrackDBCluster` "rewinds the DB cluster to the time you specify", and
//! "if the specified time isn't a consistent time for the DB cluster, Aurora automatically
//! chooses the nearest possible consistent time", so after a backtrack the cluster holds
//! exactly what was committed AT OR BEFORE the instant asked for: a table created before it
//! is still there with the rows it held then, and everything committed after it is gone. The
//! backtrack reports a TERMINAL status for that rewind, and the report of the backtracks
//! performed on the cluster states the time it was taken back to.
//!
//! Only a cross-service suite can pin this: the cluster, its backtrack window and the rewind
//! are Amazon RDS's, the door the writes go through is the RDS Data API's, and the credential
//! those calls authenticate with is the one RDS asked Secrets Manager to manage — three
//! services over ONE engine, exactly as `core/router/src/lib.rs` mounts them.
//!
//! The rows span what the rule generalises over: WHERE in the cluster's history the instant
//! asked for falls — before the table existed at all, after the schema change and before the
//! rows that followed it, between two rows, and after every write — each asserted on the
//! SCHEMA as well as on the rows, because the two are rewound together. They walk the history
//! BACKWARDS on one cluster, so each row is also a second backtrack of a cluster that has
//! already taken one.
//!
//! Every instant the table names is the ENGINE's own clock, read through the Data API
//! (`UTC_TIMESTAMP(6)`, which MySQL renders with a space between the date and the time), which
//! is what a client that means to undo its last change reads. Nothing here waits out a span of
//! wall clock: each wait is a loop over the CONDITION it needs under a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, element, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The `DatabaseName` the cluster is created with, which every statement runs against.
const DATABASE: &str = "rewounddb";

/// The master user the cluster is created with; its password is the one RDS manages.
const MASTER_USER: &str = "clusteradmin";

/// The cluster this suite drives.
const CLUSTER: &str = "emu-xsvc-backtrack-dataapi";

/// The `BacktrackWindow` the cluster is created with, in seconds: a day, well past the span of
/// one test, so no instant it records ages out of the window.
const BACKTRACK_WINDOW: &str = "86400";

/// The status a backtrack reports once it has been applied, which is the terminal status a
/// client polling for the rewind to settle waits for.
const COMPLETED: &str = "COMPLETED";

/// How often a poll looks again, and how long it keeps looking: what a poll waits for is owed
/// by the CLOCK, so it looks for the condition under a generous deadline rather than waiting
/// out a span.
const LOOK: Duration = Duration::from_millis(50);
const DEADLINE: Duration = Duration::from_secs(60);

/// How far apart an instant the table names and the next write have to be for the consistent
/// point a backtrack picks to be decided by their ORDER alone: twice the millisecond Amazon
/// RDS's emulated control plane compares a target with a consistent point at. Two writes
/// closer together than that are one consistent time as far as the API is concerned, which is
/// what "the nearest possible consistent time" allows.
const POINT_RESOLUTION: Duration = Duration::from_millis(2);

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

/// One Amazon RDS call that must be served, answered with its XML body.
async fn served(router: &MultiServiceRouter, case: &str, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = rds(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must be served, got {status} with {body}"
    );
    body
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

/// The cluster both services address: its own identifier, its ARN and the ARN of the secret
/// RDS manages its master credential in, which every statement authenticates with.
struct Cluster {
    arn: String,
    secret_arn: String,
}

impl Cluster {
    /// Create the Aurora MySQL cluster with its Data API HTTP endpoint on and a backtrack
    /// window, and wait until the secret RDS minted for it is usable — which is when a
    /// statement can authenticate.
    async fn create(router: &MultiServiceRouter) -> Self {
        let created = served(
            router,
            "setup",
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", CLUSTER),
                ("Engine", "aurora-mysql"),
                ("MasterUsername", MASTER_USER),
                ("ManageMasterUserPassword", "true"),
                ("DatabaseName", DATABASE),
                ("EnableHttpEndpoint", "true"),
                ("BacktrackWindow", BACKTRACK_WINDOW),
            ],
        )
        .await;
        let secret = block_of(&created, "MasterUserSecret")
            .unwrap_or_else(|| panic!("setup: a managed-password cluster reports its secret: {created}"));
        // A Data API call is RUN by a DB instance of the cluster, so the cluster is given
        // the writer AWS needs before any statement is sent: `db.serverless` is the class
        // an Aurora Serverless v2 member is created with
        // (`CreateDBInstance$DBInstanceClass`).
        served(
            router,
            "setup",
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", &format!("{CLUSTER}-writer")),
                ("DBClusterIdentifier", CLUSTER),
                ("Engine", "aurora-mysql"),
                ("DBInstanceClass", "db.serverless"),
            ],
        )
        .await;
        let held = Self {
            arn: element(&created, "DBClusterArn"),
            secret_arn: element(secret, "SecretArn"),
        };
        // The window the create asked for is what makes this cluster backtrackable at all.
        assert_eq!(
            element(&created, "BacktrackWindow"),
            BACKTRACK_WINDOW,
            "setup: the cluster must keep the backtrack window asked for, got {created}"
        );
        held.await_available(router).await;
        held
    }

    /// Poll the cluster until it reports `available` and the secret RDS minted for it reports
    /// `active`: both are owed by the clock, so this looks again until they hold.
    async fn await_available(&self, router: &MultiServiceRouter) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let read = served(
                router,
                "setup",
                "DescribeDBClusters",
                &[("DBClusterIdentifier", CLUSTER)],
            )
            .await;
            let secret_status = block_of(&read, "MasterUserSecret")
                .and_then(|secret| opt_element(secret, "SecretStatus"))
                .unwrap_or_default();
            if element(&read, "Status") == "available" && secret_status == "active" {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "setup: the cluster and its managed secret must become usable, last answer was \
                 {read}"
            );
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Run `sql` through the Data API, answered with the HTTP status and the parsed body.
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

    /// Run `sql` through the Data API, which must be served, and answer the parsed body.
    async fn served(&self, router: &MultiServiceRouter, case: &str, sql: &str) -> Value {
        let (status, answered) = self.statement(router, sql).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {sql:?} must be served, got {status} with {answered}"
        );
        answered
    }

    /// The ONE string value a Data API statement answered with.
    async fn value(&self, router: &MultiServiceRouter, case: &str, sql: &str) -> String {
        let answered = self.served(router, case, sql).await;
        let records = answered["records"].as_array().cloned().unwrap_or_default();
        let field = records
            .first()
            .and_then(|record| record.as_array())
            .and_then(|fields| fields.first())
            .and_then(|field| field.get("stringValue"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: {sql:?} answers one string value, got {answered}")
            });
        field.to_string()
    }

    /// The values of the first column of a Data API result set, in the order it reported them.
    async fn column(&self, router: &MultiServiceRouter, case: &str, sql: &str) -> Vec<String> {
        let answered = self.served(router, case, sql).await;
        answered["records"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|record| {
                record
                    .as_array()
                    .and_then(|fields| fields.first())
                    .and_then(|field| field.get("stringValue"))
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: every record carries its column, got {answered}")
                    })
                    .to_string()
            })
            .collect()
    }

    /// The ENGINE's own clock, in the form `BacktrackTo` takes ("must contain a valid ISO 8601
    /// timestamp"): the engine renders a date and time with a space between the two, which an
    /// ISO 8601 timestamp writes as `T`, and the reading is UTC.
    async fn clock(&self, router: &MultiServiceRouter, case: &str) -> String {
        let read = self.value(router, case, "SELECT UTC_TIMESTAMP(6)").await;
        assert_eq!(
            read.len(),
            "0000-00-00 00:00:00.000000".len(),
            "case {case:?}: the engine's clock answers a date and time to microseconds, got \
             {read:?}"
        );
        format!("{}Z", read.replace(' ', "T"))
    }

    /// Drive the engine with READS until the clock has left `noted` behind by more than
    /// [`POINT_RESOLUTION`], so the next write lands at an instant the API tells apart from it.
    ///
    /// A loop over a CONDITION — the clock having advanced — and never a sleep: each turn runs
    /// a statement the engine really serves, and a read changes nothing, so the cluster's
    /// history is exactly the writes this suite makes.
    async fn past_the_point_resolution(&self, router: &MultiServiceRouter, case: &str) {
        let noted = SystemTime::now();
        let deadline = Instant::now() + DEADLINE;
        while SystemTime::now()
            .duration_since(noted)
            .unwrap_or_default()
            <= POINT_RESOLUTION
        {
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the clock must advance past {POINT_RESOLUTION:?}"
            );
            self.served(router, case, "SELECT 1").await;
        }
    }
}

/// The writes the cluster takes through its Data API door, in order: a schema change and then
/// one row at a time. The instant AFTER each of them is noted, so a row below can name any
/// instant of this history.
const WRITES: &[&str] = &[
    "CREATE TABLE rewound (label VARCHAR(32) NOT NULL)",
    "INSERT INTO rewound (label) VALUES ('first')",
    "INSERT INTO rewound (label) VALUES ('second')",
];

/// What a read of the table answers for a table the rewind took away: MySQL's own
/// missing-table error, which the Data API passes through as its database error.
const MISSING_TABLE: &str = "rewound";

/// One row of the rewind table: which instant of the cluster's history the backtrack names,
/// and what the cluster holds afterwards.
struct Row {
    case: &'static str,
    /// How many of [`WRITES`] had been committed when the instant this row names was noted: 0
    /// is the instant before the table existed at all.
    committed_by_then: usize,
    /// Whether the table exists after the rewind.
    table_exists: bool,
    /// The labels it holds then.
    labels: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "an instant after every write",
        committed_by_then: 3,
        table_exists: true,
        labels: &["first", "second"],
    },
    Row {
        case: "an instant between the two rows",
        committed_by_then: 2,
        table_exists: true,
        labels: &["first"],
    },
    Row {
        case: "an instant after the schema change and before the rows",
        committed_by_then: 1,
        table_exists: true,
        labels: &[],
    },
    Row {
        case: "an instant before the first write of all",
        committed_by_then: 0,
        table_exists: false,
        labels: &[],
    },
];

#[tokio::test]
async fn a_backtrack_rewinds_the_writes_a_data_api_statement_committed() {
    let router = build_router();
    let cluster = Cluster::create(&router).await;

    // The history: every write is committed on its own through the Data API, and the engine's
    // clock is read after each one, exactly as a client that means to undo its last change
    // reads it.
    let mut noted: Vec<String> = vec![cluster.clock(&router, "the history").await];
    cluster.past_the_point_resolution(&router, "the history").await;
    for statement in WRITES {
        cluster.served(&router, "the history", statement).await;
        noted.push(cluster.clock(&router, "the history").await);
        cluster.past_the_point_resolution(&router, "the history").await;
    }

    for row in ROWS {
        let case = row.case;
        let target = noted[row.committed_by_then].clone();

        let backtracked = served(
            &router,
            case,
            "BacktrackDBCluster",
            &[
                ("DBClusterIdentifier", CLUSTER),
                ("BacktrackTo", &target),
                // "Specifies whether to force the DB cluster to backtrack when binary logging
                // is enabled", which a client undoing a write asks for.
                ("Force", "true"),
            ],
        )
        .await;
        assert_eq!(
            element(&backtracked, "Status"),
            COMPLETED,
            "case {case:?}: the backtrack must report the status of the rewind it applied, got \
             {backtracked}"
        );
        let identifier = element(&backtracked, "BacktrackIdentifier");

        // The report of the backtracks performed on the cluster carries that same rewind, in
        // the same status vocabulary, and states the instant it took the cluster back to —
        // which is the instant asked for, stated to the second.
        let reported = served(
            &router,
            case,
            "DescribeDBClusterBacktracks",
            &[
                ("DBClusterIdentifier", CLUSTER),
                ("BacktrackIdentifier", &identifier),
            ],
        )
        .await;
        assert_eq!(
            element(&reported, "Status"),
            COMPLETED,
            "case {case:?}: the report must carry the settled status of the rewind, got {reported}"
        );
        let to_the_second = format!("{}Z", &target[.."0000-00-00T00:00:00".len()]);
        assert_eq!(
            element(&reported, "BacktrackTo"),
            to_the_second,
            "case {case:?}: the report must state the instant asked for to the second, got \
             {reported}"
        );

        // And the cluster now holds what its Data API door had committed at or before that
        // instant: a table the rewind took away is answered by the engine's own missing-table
        // error, which is what a client sees for a table that is not there.
        let read = format!("SELECT label FROM {MISSING_TABLE} ORDER BY label");
        if !row.table_exists {
            let (status, refused) = cluster.statement(&router, &read).await;
            assert_eq!(
                status, 400,
                "case {case:?}: the table was created after {target}, so the rewind takes it \
                 away, got {status} with {refused}"
            );
            let message = refused["message"].as_str().unwrap_or_default();
            assert!(
                message.contains(MISSING_TABLE),
                "case {case:?}: the refusal must name the table that is not there, got {refused}"
            );
            continue;
        }
        let labels = cluster.column(&router, case, &read).await;
        assert_eq!(
            labels,
            row.labels
                .iter()
                .map(|label| (*label).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected the rows committed at or before {target}, got {labels:?}"
        );
    }
}
