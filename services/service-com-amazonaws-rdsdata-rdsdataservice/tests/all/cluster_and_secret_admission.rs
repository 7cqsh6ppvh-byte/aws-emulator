// SPDX-License-Identifier: CC0-1.0

//! The three legs of the precondition chain that read what the call's own CLUSTER and
//! SECRET are, driven end to end against the services that own those facts (the `Cloud`
//! harness of `tests/all/call_preconditions.rs`, which mounts Amazon RDS, Secrets Manager,
//! KMS, IAM and STS beside the Data API over one engine).
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one call:
//!
//! * a Data API call is RUN by a DB instance of the cluster, so a cluster the control
//!   plane reports no member for is HTTP 404 `DatabaseNotFoundException` naming the
//!   `resourceArn` the request carried, on every operation, and nothing of the call is
//!   carried out — until a writer is added, when the same call is served
//!   ([`a_cluster_with_no_db_instance_serves_nothing_until_a_writer_is_added`]);
//! * that instance has to be running: once the cluster's stop has completed, every
//!   operation is HTTP 400 `InvalidResourceStateException` naming the member's own
//!   `DbiResourceId` and its state, and the rows a refused batch carried are not written
//!   ([`a_stopped_cluster_refuses_every_call_and_writes_nothing`]);
//! * the secret the call authenticates with has to hold a database login: a value that is
//!   not a JSON document and one missing either of `username` and `password` are HTTP 400
//!   `InvalidSecretException`, each with its own sentence, on every operation
//!   ([`a_secret_that_is_not_a_login_is_refused_on_every_operation`]);
//! * and because that is decided BEFORE the operation acts, a `RollbackTransaction` an
//!   unusable secret refuses leaves the transaction OPEN, so a later call with the
//!   cluster's own secret still commits it
//!   ([`a_transaction_survives_the_calls_an_unusable_secret_refuses`]).

use serde_json::{json, Value};

use crate::call_preconditions::{
    error_code, message, when_cluster_status, Cloud, DATABASE, MASTER_USER,
};

/// The engine every cluster below runs unless a row says otherwise.
const POSTGRESQL: &str = "aurora-postgresql";

/// The password a secret this suite writes carries.
const PASSWORD: &str = "ThePassw0rd!";

/// The status an Amazon RDS DB cluster reports once its stop has completed
/// (`StopDBCluster`, `DBCluster$Status`).
const CLUSTER_STOPPED: &str = "stopped";

/// The status it reports when a change to its configuration — its stop among them — may be
/// applied to it.
const CLUSTER_AVAILABLE: &str = "available";

/// Every operation of the service, by the path it is bound to and the members that make a
/// call of it — the surface each rule below is asserted over, since the chain admits them
/// all. `transaction_id` is the id the two ending operations quote.
fn every_operation(
    resource_arn: &str,
    secret_arn: &str,
    transaction_id: &str,
) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "ExecuteStatement",
            "/Execute",
            json!({
                "resourceArn": resource_arn,
                "secretArn": secret_arn,
                "database": DATABASE,
                "sql": "INSERT INTO entries (id) VALUES (7)",
            }),
        ),
        (
            "BatchExecuteStatement",
            "/BatchExecute",
            json!({
                "resourceArn": resource_arn,
                "secretArn": secret_arn,
                "database": DATABASE,
                "sql": "INSERT INTO entries (id) VALUES (:id)",
                "parameterSets": [
                    [{"name": "id", "value": {"longValue": 8}}],
                    [{"name": "id", "value": {"longValue": 9}}],
                ],
            }),
        ),
        (
            "BeginTransaction",
            "/BeginTransaction",
            json!({
                "resourceArn": resource_arn,
                "secretArn": secret_arn,
                "database": DATABASE,
            }),
        ),
        (
            "CommitTransaction",
            "/CommitTransaction",
            json!({
                "resourceArn": resource_arn,
                "secretArn": secret_arn,
                "transactionId": transaction_id,
            }),
        ),
        (
            "RollbackTransaction",
            "/RollbackTransaction",
            json!({
                "resourceArn": resource_arn,
                "secretArn": secret_arn,
                "transactionId": transaction_id,
            }),
        ),
    ]
}

/// RULE: the Data API's endpoint is the cluster's, but a call of it is RUN by a DB instance
/// of that cluster, so a cluster the control plane reports no member for has nothing to run
/// it: every operation is refused HTTP 404 `DatabaseNotFoundException` with "Cannot find
/// DBInstance in DBCluster " and the `resourceArn` the request carried, nothing of the call
/// is carried out, and the same calls are served once a writer is there.
///
/// The rows differ along the OPERATION called and, for the refusal's wording, along which
/// cluster was addressed and which engine it runs.
#[tokio::test]
async fn a_cluster_with_no_db_instance_serves_nothing_until_a_writer_is_added() {
    let cloud = Cloud::new();
    let (cluster, secret) = cloud
        .create_cluster_without_a_writer("no-member-cluster", POSTGRESQL, true)
        .await;
    // Any id at all: the cluster's own legs are decided BEFORE the `transactionId` a call
    // quotes, so the two ending operations are refused by the member leg whatever they
    // carry.
    let transaction_id = "0123456789abcdef0123456789abcdef".to_string();

    for (operation, path, body) in every_operation(&cluster, &secret, &transaction_id) {
        let (status, answered) = cloud.call(path, body).await;
        assert_eq!(
            status, 404,
            "case {operation} on a cluster with no DB instance: expected HTTP 404, got \
             {status} with {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "DatabaseNotFoundException",
            "case {operation}: expected DatabaseNotFoundException, got {answered}"
        );
        assert_eq!(
            message(&answered),
            format!("Cannot find DBInstance in DBCluster {cluster}."),
            "case {operation}: expected the sentence to name the cluster the request \
             carried, got {answered}"
        );
    }

    // The ARN in the sentence is the REQUEST's, and the engine the cluster runs does not
    // change the answer.
    for (case, identifier, engine) in [
        ("another cluster running PostgreSQL", "no-member-two", POSTGRESQL),
        ("a cluster running MySQL", "no-member-mysql", "aurora-mysql"),
    ] {
        let (other, other_secret) = cloud
            .create_cluster_without_a_writer(identifier, engine, true)
            .await;
        let (status, answered) = cloud
            .execute(json!({
                "resourceArn": other,
                "secretArn": other_secret,
                "database": DATABASE,
                "sql": "SELECT 1",
            }))
            .await;
        assert_eq!(
            (status, error_code(&answered), message(&answered)),
            (
                404,
                "DatabaseNotFoundException",
                format!("Cannot find DBInstance in DBCluster {other}.").as_str()
            ),
            "case {case}: expected the 404 naming {other}, got {status} with {answered}"
        );
    }

    // The writer the cluster was missing is added, and the same cluster serves the call.
    cloud.add_writer("no-member-cluster", POSTGRESQL).await;
    let created = cloud
        .execute(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "CREATE TABLE entries (id BIGINT PRIMARY KEY)",
        }))
        .await;
    assert_eq!(
        created.0, 200,
        "case a cluster that has just been given a writer: expected the statement served, \
         got {} with {}",
        created.0, created.1
    );

    // And not one of the refused calls had run: the table was EMPTY when it was created
    // above, so neither the insert nor the batch of two rows reached the database.
    let counted = cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "SELECT count(*) AS rows FROM entries",
        }))
        .await;
    assert_eq!(
        counted["records"],
        json!([[{"longValue": 0}]]),
        "case after every refusal: expected a table no refused call wrote into, got {counted}"
    );
}

/// RULE: the DB instance that runs the call has to be running, and stopping a cluster stops
/// its members with it: every operation on a cluster whose stop has completed is refused
/// HTTP 400 `InvalidResourceStateException` naming that member's own `DbiResourceId` — read
/// from the control plane, not from the request — and the state it is in, and no row a
/// refused call carried is written.
///
/// The rows differ along the OPERATION called; the control row written before the stop is
/// what shows that the refused batch landed nothing.
#[tokio::test]
async fn a_stopped_cluster_refuses_every_call_and_writes_nothing() {
    let cloud = Cloud::new();
    let identifier = "stoppable-cluster";
    let (cluster, secret) = cloud.create_cluster_running(identifier, POSTGRESQL, true).await;
    cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "CREATE TABLE entries (id BIGINT PRIMARY KEY)",
        }))
        .await;
    cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "INSERT INTO entries (id) VALUES (1)",
        }))
        .await;
    let transaction_id = cloud
        .call(
            "/BeginTransaction",
            json!({
                "resourceArn": cluster,
                "secretArn": secret,
                "database": DATABASE,
            }),
        )
        .await
        .1["transactionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // The id the refusal names is the member's own, read from Amazon RDS.
    let resource_id = writer_resource_id(&cloud, identifier).await;

    // A cluster is stopped from the state a change may be applied in, so the stop waits
    // for the control plane's own clock to settle the create first.
    when_cluster_status(&cloud, identifier, CLUSTER_AVAILABLE).await;
    cloud
        .rds()
        .stop_db_cluster()
        .db_cluster_identifier(identifier)
        .send()
        .await
        .expect("StopDBCluster must be served");
    when_cluster_status(&cloud, identifier, CLUSTER_STOPPED).await;

    for (operation, path, body) in every_operation(&cluster, &secret, &transaction_id) {
        let (status, answered) = cloud.call(path, body).await;
        assert_eq!(
            status, 400,
            "case {operation} on a stopped cluster: expected HTTP 400, got {status} with \
             {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "InvalidResourceStateException",
            "case {operation}: expected InvalidResourceStateException, got {answered}"
        );
        assert_eq!(
            message(&answered),
            format!(
                "The instance {resource_id} is in {CLUSTER_STOPPED} state. Please start the \
                 instance and try again once the instance is available."
            ),
            "case {operation}: expected the sentence to name the stopped member, got \
             {answered}"
        );
    }

    // Once the cluster is started again, the rows are the ones written BEFORE the stop:
    // not one of the refused calls was applied.
    cloud
        .rds()
        .start_db_cluster()
        .db_cluster_identifier(identifier)
        .send()
        .await
        .expect("StartDBCluster must be served");
    let counted = cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "SELECT count(*) AS rows FROM entries",
        }))
        .await;
    assert_eq!(
        counted["records"],
        json!([[{"longValue": 1}]]),
        "case after the restart: expected only the row written before the stop, got {counted}"
    );
}

/// The `DbiResourceId` the control plane reports for the cluster's writer — the id a
/// refusal about the instance names it by, which is the owner's fact and not the request's.
async fn writer_resource_id(cloud: &Cloud, identifier: &str) -> String {
    let member = format!("{identifier}-writer");
    let described = cloud
        .rds()
        .describe_db_instances()
        .db_instance_identifier(&member)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!(
                "DescribeDBInstances {member} must be served: {}",
                aws_smithy_types::error::display::DisplayErrorContext(&error)
            )
        });
    let resource_id = described
        .db_instances()
        .first()
        .and_then(aws_sdk_rds::types::DbInstance::dbi_resource_id)
        .unwrap_or_else(|| panic!("the member {member} reports its DbiResourceId"))
        .to_string();
    // "db-" and 26 upper-case alphanumerics is the form Amazon RDS mints a resource id in,
    // which is what makes the id usable in the sentence above.
    assert!(
        resource_id.starts_with("db-")
            && resource_id.len() == "db-".len() + 26
            && resource_id[3..]
                .chars()
                .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit()),
        "case the writer of {identifier}: expected a minted DbiResourceId, got \
         {resource_id:?}"
    );
    resource_id
}

/// RULE: the Data API authenticates through the secret the call names, so the value it
/// holds has to be a JSON document carrying BOTH `username` and `password`: a value that is
/// not JSON is refused HTTP 400 `InvalidSecretException` "The secret retrieved isn't valid
/// JSON.", one missing either entry with "The secret retrieved is missing the username or
/// password.", and a document carrying both is served. The secret is read before the
/// operation acts, so a refused call changes nothing.
///
/// The rows differ along WHAT the secret holds: plain text, a truncated document, a
/// document with only one of the two entries, one with neither, and one with both.
#[tokio::test]
async fn a_secret_that_is_not_a_login_is_refused_on_every_operation() {
    let cloud = Cloud::new();
    let (cluster, secret) = cloud
        .create_cluster_running("secret-checked-cluster", POSTGRESQL, true)
        .await;
    cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "CREATE TABLE entries (id BIGINT PRIMARY KEY)",
        }))
        .await;

    const NOT_JSON: &str = "The secret retrieved isn't valid JSON.";
    const MISSING_HALF: &str = "The secret retrieved is missing the username or password.";
    // (case, the name of the secret, what its SecretString holds, the sentence it is
    // refused with — `None` for a secret that is a login)
    let rows: Vec<(&str, &str, String, Option<&str>)> = vec![
        (
            "plain text of the form user:password",
            "plain-text",
            format!("{MASTER_USER}:{PASSWORD}"),
            Some(NOT_JSON),
        ),
        (
            "a document that was truncated",
            "truncated",
            format!("{{\"username\": \"{MASTER_USER}\""),
            Some(NOT_JSON),
        ),
        (
            "a bare word",
            "bare-word",
            PASSWORD.to_string(),
            Some(NOT_JSON),
        ),
        (
            "a document holding only the user name",
            "username-only",
            json!({"username": MASTER_USER}).to_string(),
            Some(MISSING_HALF),
        ),
        (
            "a document holding only the password",
            "password-only",
            json!({"password": PASSWORD}).to_string(),
            Some(MISSING_HALF),
        ),
        (
            "a document holding neither",
            "neither-entry",
            json!({"engine": "postgres", "host": "db.example"}).to_string(),
            Some(MISSING_HALF),
        ),
        (
            "an empty document",
            "empty-document",
            json!({}).to_string(),
            Some(MISSING_HALF),
        ),
        (
            "a document holding both entries",
            "a-whole-login",
            json!({"username": MASTER_USER, "password": PASSWORD}).to_string(),
            None,
        ),
    ];
    for (case, name, held, expected) in rows {
        let unusable = cloud.create_secret_holding(name, &held).await;
        let (status, answered) = cloud
            .execute(json!({
                "resourceArn": cluster,
                "secretArn": unusable,
                "database": DATABASE,
                "sql": "INSERT INTO entries (id) VALUES (2)",
            }))
            .await;
        match expected {
            None => assert_eq!(
                status, 200,
                "case {case}: expected the call served, got {status} with {answered}"
            ),
            Some(sentence) => {
                assert_eq!(
                    (status, error_code(&answered), message(&answered)),
                    (400, "InvalidSecretException", sentence),
                    "case {case}: expected the 400 and {sentence:?}, got {status} with \
                     {answered}"
                );
            }
        }
    }

    // Every operation reads the secret, not only the two that carry a statement.
    let not_a_login = cloud
        .create_secret_holding("rotated-away", &json!({"username": MASTER_USER}).to_string())
        .await;
    let transaction_id = cloud
        .call(
            "/BeginTransaction",
            json!({
                "resourceArn": cluster,
                "secretArn": secret,
                "database": DATABASE,
            }),
        )
        .await
        .1["transactionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    for (operation, path, body) in every_operation(&cluster, &not_a_login, &transaction_id) {
        let (status, answered) = cloud.call(path, body).await;
        assert_eq!(
            (status, error_code(&answered), message(&answered)),
            (400, "InvalidSecretException", MISSING_HALF),
            "case {operation} with a secret that is not a login: expected the 400 and \
             {MISSING_HALF:?}, got {status} with {answered}"
        );
    }
}

/// RULE: the secret is read BEFORE the operation acts, so a call it refuses performs
/// nothing: a `RollbackTransaction` or `CommitTransaction` an unusable secret refuses
/// leaves the transaction OPEN, and a later call carrying the cluster's own secret still
/// ends it — the row the transaction wrote is there after the commit.
#[tokio::test]
async fn a_transaction_survives_the_calls_an_unusable_secret_refuses() {
    let cloud = Cloud::new();
    let (cluster, secret) = cloud
        .create_cluster_running("surviving-transaction", POSTGRESQL, true)
        .await;
    cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "CREATE TABLE entries (id BIGINT PRIMARY KEY)",
        }))
        .await;
    let (status, opened) = cloud
        .call(
            "/BeginTransaction",
            json!({
                "resourceArn": cluster,
                "secretArn": secret,
                "database": DATABASE,
            }),
        )
        .await;
    assert_eq!(status, 200, "setup: BeginTransaction must be served, got {opened}");
    let transaction_id = opened["transactionId"]
        .as_str()
        .expect("an opened transaction reports its id")
        .to_string();
    cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "INSERT INTO entries (id) VALUES (3)",
            "transactionId": transaction_id,
        }))
        .await;

    // The two ways to END a transaction, each refused by a secret that is not a login and
    // each leaving the transaction where it was.
    for (case, path, held) in [
        (
            "a rollback with a secret holding no password",
            "/RollbackTransaction",
            json!({"username": MASTER_USER}).to_string(),
        ),
        (
            "a commit with a secret that is not JSON",
            "/CommitTransaction",
            format!("{MASTER_USER}:{PASSWORD}"),
        ),
    ] {
        let unusable = cloud
            .create_secret_holding(&format!("unusable-{}", path.trim_start_matches('/')), &held)
            .await;
        let (status, answered) = cloud
            .call(
                path,
                json!({
                    "resourceArn": cluster,
                    "secretArn": unusable,
                    "transactionId": transaction_id,
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answered)),
            (400, "InvalidSecretException"),
            "case {case}: expected the call refused, got {status} with {answered}"
        );
    }

    // The transaction is still open, so the cluster's own secret commits it — and the row
    // it wrote is in the database afterwards.
    let (status, committed) = cloud
        .call(
            "/CommitTransaction",
            json!({
                "resourceArn": cluster,
                "secretArn": secret,
                "transactionId": transaction_id,
            }),
        )
        .await;
    assert_eq!(
        (status, committed["transactionStatus"].as_str()),
        (200, Some("Transaction Committed")),
        "case the commit after the refusals: expected the transaction still open, got \
         {status} with {committed}"
    );
    let counted = cloud
        .run(json!({
            "resourceArn": cluster,
            "secretArn": secret,
            "database": DATABASE,
            "sql": "SELECT count(*) AS rows FROM entries",
        }))
        .await;
    assert_eq!(
        counted["records"],
        json!([[{"longValue": 1}]]),
        "case after the commit: expected the transaction's own row, got {counted}"
    );
}
