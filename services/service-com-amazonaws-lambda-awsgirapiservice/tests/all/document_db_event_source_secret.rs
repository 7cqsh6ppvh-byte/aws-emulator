// SPDX-License-Identifier: CC0-1.0

//! Whether the SECRET an Amazon DocumentDB event source mapping authenticates with is one
//! Lambda could read, which is what `CreateEventSourceMapping` holds such a mapping to.
//!
//! RULE: a mapping onto an Amazon DocumentDB change stream connects to its cluster with the
//! credentials held in the Secrets Manager secret its `BASIC_AUTH` source access configuration
//! names, and Lambda reads that secret as the invoked function's execution role — so the call
//! that wires the pair together is refused with the modelled `InvalidParameterValueException`
//! (HTTP 400), persisting nothing, when the policies in force on that role withhold
//! `secretsmanager:GetSecretValue` on the named secret, and then again when the service that
//! OWNS secrets does not hold the secret the value names. Each refusal is the one fixed
//! sentence AWS words for its own case, and the pair is decided in the order the read happens:
//! the grant first, then the secret itself.
//!
//! Every row drives real HTTP requests through the production `MultiServiceRouter` with IAM
//! and Secrets Manager mounted beside Lambda on ONE engine: each role is created through the
//! real `CreateRole`/`PutRolePolicy`, so the gate reads the document IAM persisted, and each
//! secret through the real `CreateSecret`, so a secret exists here exactly when that service
//! holds it. The outcome is read back through `ListEventSourceMappings`, so a mapping that was
//! refused but still stored fails here.
//!
//! The rows differ along what the rule generalises over: WHETHER the role is granted the read
//! and HOW (not at all, another action of the same service, the same action on another
//! secret's ARN, the action exactly, a namespace wildcard, a grant an explicit deny stands
//! beside), WHETHER the named secret exists, and WHICH form of the secret's identifier the
//! configuration carries (its full ARN and the partial ARN a caller that never saw the full one
//! can still build). The second test pins the ORDER — the member the request left out is
//! refused before any access check — and the SCOPE: a mapping on a source that is no DocumentDB
//! cluster is not held to the secret at all. The third reads the rule over TIME: the request
//! refused while nothing held the secret is accepted once that service holds it.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{create_function_as, given_role};
use crate::event_source_mappings::{
    create_mapping, create_request, list_mappings, refusal_message, router_on, KINESIS_SOURCE,
};
// The ONE wire these suites write a secret over, so this one does not carry a second spelling
// of the Secrets Manager call.
use crate::handler_secret_relayed_to_queue::secrets;

/// The Region every resource of this suite lives in.
const REGION: &str = "us-east-1";

/// The account this emulator answers for, which every ARN it mints carries.
const ACCOUNT: &str = "000000000000";

/// The wire code of the modelled 400 every refusal here is carried by.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The Amazon DocumentDB change stream every row maps: "Amazon DocumentDB – The ARN of the
/// DocumentDB change stream", which is an Amazon RDS cluster.
const DOCDB_SOURCE: &str = "arn:aws:rds:us-east-1:000000000000:cluster:docdb-secret-suite";

/// How AWS words the refusal of a role that may not read the named secret: fixed text naming
/// the grant a reader of such a secret is written, and nothing of the role or the secret.
const SECRET_ACCESS_DENIED: &str = "Cannot access secret manager, please ensure the role can \
                                    perform the 'secretsmanager:GetSecretValue' action on your \
                                    cluster in IAM.";

/// How it words the refusal of a secret that does not exist: the answer the service that owns
/// secrets gave the read, propagated.
const SECRET_ABSENT: &str = "Lambda received ResourceNotFoundException from Secrets Manager.";

/// The `DocumentDBEventSourceConfig` every row that gets past the request's own requirements
/// states: "the name of the database to consume within the DocumentDB cluster".
fn document_db_config() -> Value {
    json!({ "DatabaseName": "orders", "CollectionName": "intake" })
}

/// Lambda over the SAME engine as IAM and Secrets Manager, so the gate resolves the execution
/// role in the service that owns roles and the secret in the service that owns secrets —
/// exactly what `core/router` assembles.
fn router_with_iam_and_secrets() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// Create the secret `name` through Secrets Manager's own `CreateSecret` and answer the ARN
/// that service minted for it — which is what makes the secret exist here.
async fn given_secret(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = secrets(
        router,
        case,
        "CreateSecret",
        &json!({
            "Name": name,
            // "you must generate a ClientRequestToken and include it in the request"
            // (`CreateSecretRequest$ClientRequestToken`), which an SDK fills in for a caller.
            "ClientRequestToken": format!("{name:0>36}"),
            "SecretString": json!({ "username": "docdb", "password": "not-a-real-secret" })
                .to_string(),
        }),
    )
    .await;
    created["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateSecret reported no ARN in {created}"))
        .to_string()
}

/// A secret ARN of the shape that service mints, for a secret nothing created: the six
/// characters Secrets Manager appends belong to a secret it holds, and this one names none.
fn absent_secret_arn(name: &str) -> String {
    format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:{name}-AbCdEf")
}

/// The ARN with the hyphen and six characters taken off — the "partial ARN" a caller that
/// never saw the full one can still build, which a `SecretId` also names the secret by.
fn partial_arn(arn: &str) -> String {
    match arn.len().checked_sub(7) {
        Some(cut) if arn.as_bytes().get(cut) == Some(&b'-') => arn[..cut].to_string(),
        _ => arn.to_string(),
    }
}

/// A `CreateEventSourceMapping` body for the DocumentDB source, authenticating with `secret`.
fn docdb_request(function: &str, secret: &str) -> Value {
    create_request(
        function,
        Some(DOCDB_SOURCE),
        &json!({
            "StartingPosition": "LATEST",
            "DocumentDBEventSourceConfig": document_db_config(),
            "SourceAccessConfigurations": [{ "Type": "BASIC_AUTH", "URI": secret }],
        }),
    )
}

/// One statement granting `actions` on `resources`.
fn allow(actions: Value, resources: Value) -> Value {
    json!([{ "Effect": "Allow", "Action": actions, "Resource": resources }])
}

/// What one row expects of the call: the mapping is accepted, or refused with this sentence.
enum Expected {
    Accepted,
    Refused(&'static str),
}

/// RULE: the mapping is wired only when the role may read the named secret AND that secret
/// exists; each refusal is its own fixed sentence, and a refused call stores nothing.
#[tokio::test]
async fn a_documentdb_mapping_takes_a_readable_secret_that_exists() {
    let router = router_with_iam_and_secrets();
    // The ONE secret this suite's rows read, created through the service that owns secrets.
    let held = given_secret(&router, "the held secret", "docdb-secret-held").await;
    let absent = absent_secret_arn("docdb-secret-absent");
    let other = given_secret(&router, "another secret", "docdb-secret-other").await;

    // (case, the role's inline statements, the secret the configuration names, the outcome)
    let rows: Vec<(&str, Option<Value>, String, Expected)> = vec![
        (
            "a role granted nothing at all",
            None,
            held.clone(),
            Expected::Refused(SECRET_ACCESS_DENIED),
        ),
        (
            "a role granted another action of the same service on the secret",
            Some(allow(json!("secretsmanager:DescribeSecret"), json!(&held))),
            held.clone(),
            Expected::Refused(SECRET_ACCESS_DENIED),
        ),
        (
            "a role granted the read on another secret's arn",
            Some(allow(json!("secretsmanager:GetSecretValue"), json!(&other))),
            held.clone(),
            Expected::Refused(SECRET_ACCESS_DENIED),
        ),
        (
            "a role granted the read, beside an explicit deny of it",
            Some(json!([
                { "Effect": "Allow", "Action": "secretsmanager:GetSecretValue", "Resource": "*" },
                { "Effect": "Deny", "Action": "secretsmanager:GetSecretValue", "Resource": &held },
            ])),
            held.clone(),
            Expected::Refused(SECRET_ACCESS_DENIED),
        ),
        (
            "a role granted the read on every resource, naming a secret nothing created",
            Some(allow(json!("secretsmanager:GetSecretValue"), json!("*"))),
            absent.clone(),
            Expected::Refused(SECRET_ABSENT),
        ),
        (
            "a role granted the read on that absent secret alone",
            Some(allow(json!("secretsmanager:GetSecretValue"), json!(&absent))),
            absent.clone(),
            Expected::Refused(SECRET_ABSENT),
        ),
        (
            "a role granted the read on the secret it names",
            Some(allow(json!("secretsmanager:GetSecretValue"), json!(&held))),
            held.clone(),
            Expected::Accepted,
        ),
        (
            "a role granted the service's actions through a namespace wildcard",
            Some(allow(json!("secretsmanager:*"), json!("*"))),
            held.clone(),
            Expected::Accepted,
        ),
        (
            "the same secret named by its partial arn",
            Some(allow(json!("secretsmanager:GetSecretValue"), json!("*"))),
            partial_arn(&held),
            Expected::Accepted,
        ),
    ];

    for (index, (case, statements, secret, expected)) in rows.into_iter().enumerate() {
        // One role and one function per row, so each row is judged on the documents of its own
        // role and lists only the mappings of its own function.
        let role_name = format!("docdb-secret-role-{index}");
        let function = format!("docdb-secret-fn-{index}");
        let role_arn = given_role(&router, case, &role_name, statements).await;
        create_function_as(&router, case, &function, &role_arn).await;

        let answered = create_mapping(&router, &docdb_request(&function, &secret)).await;
        match expected {
            Expected::Accepted => {
                assert_eq!(
                    answered.status,
                    202,
                    "case {case:?}: the secret {secret} is readable, so the create must be \
                     accepted, got {} {}",
                    answered.status,
                    answered.text()
                );
                let uuid = answered
                    .string("UUID")
                    .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", answered.text()));
                let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
                assert_eq!(
                    (listed.status, listed.listed_uuids()),
                    (200, vec![uuid]),
                    "case {case:?}: the accepted mapping must be listed for its function, got \
                     {} {}",
                    listed.status,
                    listed.text()
                );
            }
            Expected::Refused(message) => {
                assert_eq!(
                    (answered.status, answered.error_code().contains(INVALID_PARAMETER)),
                    (400, true),
                    "case {case:?}: the secret {secret} cannot be read, so the create must \
                     answer the modelled 400, got {} {}",
                    answered.status,
                    answered.text()
                );
                assert_eq!(
                    refusal_message(&answered).as_deref(),
                    Some(message),
                    "case {case:?}: expected the sentence AWS words for this case, got {}",
                    answered.text()
                );
                // Nothing was stored: a refused attempt leaves no mapping behind.
                let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
                assert_eq!(
                    (listed.status, listed.listed_uuids()),
                    (200, Vec::new()),
                    "case {case:?}: the refused function must list no mapping, got {} {}",
                    listed.status,
                    listed.text()
                );
            }
        }
    }
}

/// RULE, the order and the scope: the member the REQUEST left out is refused before anything
/// is asked about the role or the secret, and a mapping onto a source that is no DocumentDB
/// cluster is not held to a secret at all.
#[tokio::test]
async fn the_request_is_judged_before_the_secret_and_only_for_a_documentdb_source() {
    const CASE: &str = "the order and the scope";
    const FUNCTION: &str = "docdb-secret-order-fn";

    let router = router_with_iam_and_secrets();
    // A role granted the reads of a Kinesis data stream and NOTHING of the secret service, so
    // the control row below is refused for nothing else.
    let role_arn = given_role(
        &router,
        CASE,
        "docdb-secret-order-role",
        Some(allow(json!("kinesis:*"), json!("*"))),
    )
    .await;
    create_function_as(&router, CASE, FUNCTION, &role_arn).await;
    let absent = absent_secret_arn("docdb-secret-order-absent");

    // (a) The structure's own required member is a statement about the REQUEST, so it is
    // refused before the role is asked about at all — with the parameters that are wrong.
    let without_database = create_mapping(
        &router,
        &create_request(
            FUNCTION,
            Some(DOCDB_SOURCE),
            &json!({
                "StartingPosition": "LATEST",
                "SourceAccessConfigurations": [{ "Type": "BASIC_AUTH", "URI": &absent }],
            }),
        ),
    )
    .await;
    assert_eq!(
        (
            without_database.status,
            refusal_message(&without_database).as_deref().map(str::to_string),
        ),
        (
            400,
            Some("Invalid parameters: documentDBEventSourceConfig, databaseName".to_string()),
        ),
        "case {CASE:?}: the request states no database, so it is refused on that before any \
         access check, got {} {}",
        without_database.status,
        without_database.text()
    );

    // (b) The same secret, on a source that is no DocumentDB cluster: nothing of this gate
    // applies, so the mapping is wired.
    let other_source = create_mapping(
        &router,
        &create_request(
            FUNCTION,
            Some(KINESIS_SOURCE),
            &json!({
                "StartingPosition": "LATEST",
                "SourceAccessConfigurations": [{ "Type": "BASIC_AUTH", "URI": &absent }],
            }),
        ),
    )
    .await;
    assert_eq!(
        other_source.status,
        202,
        "case {CASE:?}: a source that is no DocumentDB cluster is not held to the secret, so \
         the create must be accepted, got {} {}",
        other_source.status,
        other_source.text()
    );
}

/// RULE, read over time: the answer follows the SECRET STORE as it stands at the time of the
/// call — the very request refused while nothing held the secret is accepted once Secrets
/// Manager holds it.
#[tokio::test]
async fn the_secret_store_at_the_time_of_the_call_decides() {
    const CASE: &str = "the secret created later";
    const FUNCTION: &str = "docdb-secret-later-fn";
    const SECRET_NAME: &str = "docdb-secret-later";

    let router = router_with_iam_and_secrets();
    let role_arn = given_role(
        &router,
        CASE,
        "docdb-secret-later-role",
        Some(allow(json!("secretsmanager:GetSecretValue"), json!("*"))),
    )
    .await;
    create_function_as(&router, CASE, FUNCTION, &role_arn).await;

    let named = absent_secret_arn(SECRET_NAME);
    let before = create_mapping(&router, &docdb_request(FUNCTION, &named)).await;
    assert_eq!(
        (
            before.status,
            refusal_message(&before).as_deref().map(str::to_string),
        ),
        (400, Some(SECRET_ABSENT.to_string())),
        "case {CASE:?}: no secret of that name exists yet, so the create must be refused, got \
         {} {}",
        before.status,
        before.text()
    );

    // The same NAME, now held by the service that owns secrets: the create is the same call.
    let created = given_secret(&router, CASE, SECRET_NAME).await;
    let after = create_mapping(&router, &docdb_request(FUNCTION, &created)).await;
    assert_eq!(
        after.status,
        202,
        "case {CASE:?}: the secret exists now, so the same mapping must be accepted, got {} {}",
        after.status,
        after.text()
    );
    let uuid = after
        .string("UUID")
        .unwrap_or_else(|| panic!("case {CASE:?}: no UUID in {}", after.text()));
    let listed = list_mappings(&router, &format!("FunctionName={FUNCTION}")).await;
    assert_eq!(
        (listed.status, listed.listed_uuids()),
        (200, vec![uuid]),
        "case {CASE:?}: the accepted mapping must be listed for its function, got {} {}",
        listed.status,
        listed.text()
    );
}
