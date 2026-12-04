// SPDX-License-Identifier: CC0-1.0

//! A node's command line REALLY MAKES the AWS CLI's Data Catalog reads, as the role its cluster
//! runs as — end to end over the wire.
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation), so a `command-runner.jar` step's arguments are a command line and what that
//! command line does is the step's own work — and a command line reaches a service of the
//! account through the AWS CLI, which "provides direct access to the public APIs of Amazon Web
//! Services" one command at a time. A line that asks the CLI for a Data Catalog read therefore
//! MAKES that call, signed as a session of the role the work runs as ("the Amazon EC2 instances
//! of the cluster assume this role", `RunJobFlow$JobFlowRole` doc), so the catalog authorizes it
//! against the permissions in force on that role with an explicit `Deny` final: the command
//! prints the catalog's own answer on standard output and exits zero, or writes the catalog's
//! own refusal — its error code and its sentence, in the CLI's words for one — on standard ERROR
//! and exits with the status the CLI gives a command whose service answered an error. A command
//! line that redirects those streams and carries the files to Amazon S3 therefore leaves objects
//! holding what the commands really produced, never empty ones.
//!
//! The rows span what the rule generalises over: WHICH read the line asks for (`get-tables`,
//! `get-table`, `get-databases`), WHAT the permissions in force on the instance role say about
//! it (every catalog action granted, every one denied, one action denied by name, no identity
//! policy at all), whether the entity the read names EXISTS, and an invocation of the group this
//! emulator performs nothing of. Two further rows submit the read as the step's whole command
//! line, so the status the CLI exited with is what the STEP itself settles in.
//!
//! Amazon EMR, the Glue Data Catalog, Amazon S3 and IAM are mounted on ONE engine: the catalog
//! is written through `CreateDatabase`/`CreateTable`, each instance profile is built the way a
//! client builds one (`CreateRole`, `PutRolePolicy`, `CreateInstanceProfile`,
//! `AddRoleToInstanceProfile`), and every object a row asserts is read back through Amazon S3's
//! own `GetObject` — so what is asserted is what a client's own reads find, and what the node
//! read is what a client had written into the catalog.
//!
//! Nothing here waits a fixed time: a cluster's phases and its steps' spans are stored due
//! instants, so every wait LOOKS AGAIN until the condition holds or the generous [`DEADLINE`]
//! passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_emr_elasticmapreduce::state::COMMAND_FAILED_REASON;
use smithy_server_runtime::MultiServiceRouter;

// The IAM fixtures an instance-profile row is built with are this crate's one reading of them,
// held by the suite that first needed them (`crate::step_input_read_authorization`): the crate's
// tests are ONE binary, so every suite builds a profile the same way rather than each carrying a
// copy.
use crate::step_input_read_authorization::{
    emr_service_role, iam_ok, policy, statement, trust_policy,
};

/// The Region every service is addressed in: the one whose `CreateBucket` needs no location
/// constraint in its body.
const REGION: &str = "us-east-1";

/// The bucket every row's command line carries its files to.
const BUCKET: &str = "emr-step-catalog-cli";

/// The database the catalog holds, the table in it, and a database nothing ever creates — the
/// one the row that names a missing entity reads.
const DATABASE: &str = "takings_catalog";
const TABLE: &str = "takings";
const ABSENT_DATABASE: &str = "no_such_catalog";

/// The service role every launch names, written in IAM so the resolution a launch's
/// `ServiceRole` gets there finds it.
const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// The release every cluster of this suite runs.
const RELEASE_LABEL: &str = "emr-6.15.0";

/// The error code AWS answers a request the caller's policies deny with, and the clause IAM
/// states an explicit deny with.
const ACCESS_DENIED: &str = "AccessDeniedException";
const EXPLICIT_DENY: &str = "explicit deny";

/// The error code the Data Catalog answers a read of an entity it does not hold with.
const NOT_FOUND: &str = "EntityNotFoundException";

/// The status the CLI answers when the service refused the call: "254 -- The command was
/// successfully parsed and a request was made to the specified service but the service returned
/// an error" (AWS CLI return codes).
const SERVICE_ERROR_STATUS: &str = "254";

/// The status a shell gives a command it could not find: "if the search is unsuccessful, the
/// shell shall write an error message and the exit status shall be 127" (POSIX).
const NOT_FOUND_STATUS: &str = "127";

/// What a shell writes for such a command.
const COMMAND_NOT_FOUND: &str = "command not found";

/// How long a poll waits for a condition: both provisioning phases of every row's cluster, the
/// spans of its steps and the calls they make, with room to spare on a loaded host.
const DEADLINE: Duration = Duration::from_secs(180);

/// How long one look-again cycle pauses before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The states a step never leaves (`com.amazonaws.emr#StepState`).
const TERMINAL: [&str; 4] = ["COMPLETED", "CANCELLED", "FAILED", "INTERRUPTED"];

/// Amazon EMR, the Glue Data Catalog, Amazon S3 and IAM on one engine: the cluster, the catalog,
/// the objects and the instance profiles belong to ONE account, and one engine is what makes the
/// four views that account.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_emr_elasticmapreduce::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// One `awsJson1_1` call of `service` that must be served.
async fn json_ok(
    router: &MultiServiceRouter,
    service: &str,
    target: &str,
    operation: &str,
    body: Value,
) -> Value {
    let host = format!("{service}.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20261127/{REGION}/\
                 {service}/aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with {payload}"
    );
    payload
}

/// One Amazon EMR call that must be served.
async fn emr(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    json_ok(router, "elasticmapreduce", "ElasticMapReduce", operation, body).await
}

/// One AWS Glue call that must be served.
async fn glue(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    json_ok(router, "glue", "AWSGlue", operation, body).await
}

/// One path-style Amazon S3 request, answered as `(status, body)`.
async fn s3(router: &MultiServiceRouter, method: &str, uri: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host.clone())
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20261127/{REGION}/s3/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let (parts, answered) = response.into_parts();
    (parts.status.as_u16(), answered.to_vec())
}

/// The object at `key`, or `None` when the store holds none.
async fn object(router: &MultiServiceRouter, key: &str) -> Option<String> {
    let (status, body) = s3(router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
    (200..300)
        .contains(&status)
        .then(|| String::from_utf8_lossy(&body).to_string())
}

/// The bucket every row writes to, and the catalog the node's reads answer out of: one database
/// holding one table, written the way a client writes them.
async fn prepare(router: &MultiServiceRouter) {
    let (status, answered) = s3(router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    glue(
        router,
        "CreateDatabase",
        json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    glue(
        router,
        "CreateTable",
        json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": TABLE,
                "StorageDescriptor": {
                    "Location": format!("s3://{BUCKET}/takings/"),
                    "Columns": [{ "Name": "amount", "Type": "bigint" }],
                },
            },
        }),
    )
    .await;
}

/// What every role grants so that only the catalog statement a row carries decides anything:
/// every action of Amazon S3 over the bucket the command line writes to.
fn object_grant() -> Value {
    statement(
        "Allow",
        "s3:*",
        json!([
            format!("arn:aws:s3:::{BUCKET}"),
            format!("arn:aws:s3:::{BUCKET}/*"),
        ]),
    )
}

/// One Glue ARN of this account in this Region, the form Glue publishes its resources under.
fn glue_arn(resource: &str) -> Value {
    json!(format!(
        "arn:aws:glue:{REGION}:{}:{resource}",
        engine::emulator_account_id()
    ))
}

/// One ROLE a row's cluster runs as: what names it, and the identity policy it carries.
struct Role {
    /// Names the role, its instance profile and its cluster.
    name: &'static str,
    /// The inline identity policy the role carries, or `None` for a role carrying none.
    policy: Option<String>,
}

/// The roles this suite builds.
fn roles() -> Vec<Role> {
    vec![
        Role {
            name: "granted",
            policy: Some(policy(vec![
                statement("Allow", "glue:*", json!("*")),
                object_grant(),
            ])),
        },
        Role {
            name: "denied-all",
            policy: Some(policy(vec![
                statement("Allow", "glue:*", json!("*")),
                object_grant(),
                statement("Deny", "glue:*", json!("*")),
            ])),
        },
        Role {
            name: "denied-table",
            policy: Some(policy(vec![
                statement("Allow", "glue:*", json!("*")),
                object_grant(),
                statement(
                    "Deny",
                    "glue:GetTable",
                    glue_arn(&format!("table/{DATABASE}/{TABLE}")),
                ),
            ])),
        },
        Role {
            name: "no-policy",
            policy: None,
        },
    ]
}

/// What a row's command must come to.
enum Expected {
    /// The catalog answered: the command exited zero, wrote nothing on standard error, and
    /// printed an answer holding these fragments.
    Served(Vec<String>),
    /// The catalog REFUSED: the command exited with the CLI's service-error status, printed
    /// nothing, and wrote a refusal naming these fragments on standard error.
    Refused(Vec<String>),
    /// The CLI performs nothing of this invocation, so the session reports a command it could not
    /// find: that status, and the shell's own diagnostic.
    NotPerformed,
}

/// One row: the read a step's command line asks for, the role it runs as, and what it must come
/// to.
struct Row {
    case: &'static str,
    /// Names the step and the prefix its files are carried to.
    key: &'static str,
    /// The role whose cluster runs it.
    role: &'static str,
    /// The words after `aws` the command line asks the CLI for.
    asks: String,
    expected: Expected,
}

/// The fragments a refusal of `action` on `resource` must name: the code AWS answers such a
/// request with, the action it was asked for, the resource it addressed, the clause IAM states
/// an explicit deny with, and the SESSION of the instance role that asked — a role is never
/// acted as directly, so the principal a refusal blames is a session of it.
fn denial_of(action: &str, resource: String, role: &str) -> Vec<String> {
    vec![
        ACCESS_DENIED.to_string(),
        action.to_string(),
        resource,
        EXPLICIT_DENY.to_string(),
        format!("assumed-role/emr-ec2-{role}/"),
    ]
}

/// One Glue ARN of this account as a refusal spells it.
fn arn_of(resource: &str) -> String {
    format!(
        "arn:aws:glue:{REGION}:{}:{resource}",
        engine::emulator_account_id()
    )
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the table listing of a database, by a role granted the catalog",
            key: "listed",
            role: "granted",
            asks: format!("glue get-tables --database-name {DATABASE}"),
            // The listing answers out of what `CreateTable` wrote, so the table's own name and
            // the location it declares are in what the command printed.
            expected: Expected::Served(vec![TABLE.to_string(), "takings/".to_string()]),
        },
        Row {
            case: "one table's definition, by the same role",
            key: "described",
            role: "granted",
            asks: format!("glue get-table --database-name {DATABASE} --name {TABLE}"),
            expected: Expected::Served(vec![TABLE.to_string(), "bigint".to_string()]),
        },
        Row {
            case: "the database listing, which takes no required member at all",
            key: "databases",
            role: "granted",
            asks: "glue get-databases".to_string(),
            expected: Expected::Served(vec![DATABASE.to_string()]),
        },
        Row {
            case: "one member of the listing selected and printed as text",
            key: "selected",
            role: "granted",
            asks: format!(
                "glue get-tables --database-name {DATABASE} --query TableList[0].Name \
                 --output text"
            ),
            expected: Expected::Served(vec![TABLE.to_string()]),
        },
        Row {
            case: "a database the catalog does not hold, by a role granted everything",
            key: "absent",
            role: "granted",
            asks: format!("glue get-tables --database-name {ABSENT_DATABASE}"),
            expected: Expected::Refused(vec![NOT_FOUND.to_string()]),
        },
        Row {
            case: "the table listing, by a role denied every action of the catalog",
            key: "denied-listing",
            role: "denied-all",
            asks: format!("glue get-tables --database-name {DATABASE}"),
            expected: Expected::Refused(denial_of(
                "glue:GetTables",
                arn_of(&format!("table/{DATABASE}/*")),
                "denied-all",
            )),
        },
        Row {
            case: "the database listing, by that same role",
            key: "denied-databases",
            role: "denied-all",
            asks: "glue get-databases".to_string(),
            expected: Expected::Refused(vec![ACCESS_DENIED.to_string(), EXPLICIT_DENY.to_string()]),
        },
        Row {
            case: "one table's definition, by a role denied that one action on that one table",
            key: "denied-description",
            role: "denied-table",
            asks: format!("glue get-table --database-name {DATABASE} --name {TABLE}"),
            expected: Expected::Refused(denial_of(
                "glue:GetTable",
                arn_of(&format!("table/{DATABASE}/{TABLE}")),
                "denied-table",
            )),
        },
        Row {
            case: "the table LISTING by that role, which is another action and is served",
            key: "allowed-listing",
            role: "denied-table",
            asks: format!("glue get-tables --database-name {DATABASE}"),
            expected: Expected::Served(vec![TABLE.to_string()]),
        },
        Row {
            case: "the table listing by a role carrying no identity policy at all",
            key: "unbounded",
            role: "no-policy",
            asks: format!("glue get-tables --database-name {DATABASE}"),
            expected: Expected::Served(vec![TABLE.to_string()]),
        },
        Row {
            case: "a command of the group this emulator performs nothing of",
            key: "unperformed",
            role: "granted",
            asks: format!("glue create-database --database-input Name={ABSENT_DATABASE}"),
            expected: Expected::NotPerformed,
        },
    ]
}

/// The command line one row submits: the read, with its two streams redirected to files of the
/// node and its status captured, and each of those files carried to Amazon S3 — the shape a
/// script that reports what a node's call came to is written in.
fn command_line(row: &Row) -> String {
    let key = row.key;
    format!(
        "aws {} >/tmp/{key}-out.txt 2>/tmp/{key}-err.txt; echo $? >/tmp/{key}-rc.txt; \
         aws s3 cp /tmp/{key}-rc.txt s3://{BUCKET}/{key}/rc.txt; \
         aws s3 cp /tmp/{key}-err.txt s3://{BUCKET}/{key}/err.txt; \
         aws s3 cp /tmp/{key}-out.txt s3://{BUCKET}/{key}/out.txt",
        row.asks
    )
}

/// One step of a row's cluster: the command line above, wrapped in a shell program the way the
/// CLI's `--steps` writes one.
fn step_config(row: &Row) -> Value {
    json!({
        "Name": row.key,
        "ActionOnFailure": "CONTINUE",
        "HadoopJarStep": {
            "Jar": "command-runner.jar",
            "Args": ["bash", "-c", command_line(row)],
        },
    })
}

/// The step whose WHOLE command line is the read, with no shell and no later stage: the status
/// the CLI exited with is the step's own end.
fn bare_step(name: &str, database: &str) -> Value {
    json!({
        "Name": name,
        "ActionOnFailure": "CONTINUE",
        "HadoopJarStep": {
            "Jar": "command-runner.jar",
            "Args": ["aws", "glue", "get-tables", "--database-name", database],
        },
    })
}

/// Build the instance profile one role's cluster runs as, the way a client builds one, and
/// answer the name the launch names it by.
async fn instance_profile(router: &MultiServiceRouter, role: &Role) -> String {
    let name = format!("emr-ec2-{}", role.name);
    iam_ok(
        router,
        role.name,
        "CreateRole",
        &[
            ("RoleName", name.clone()),
            ("AssumeRolePolicyDocument", trust_policy()),
        ],
    )
    .await;
    if let Some(document) = role.policy.as_ref() {
        iam_ok(
            router,
            role.name,
            "PutRolePolicy",
            &[
                ("RoleName", name.clone()),
                ("PolicyName", "catalog-access".to_string()),
                ("PolicyDocument", document.clone()),
            ],
        )
        .await;
    }
    iam_ok(
        router,
        role.name,
        "CreateInstanceProfile",
        &[("InstanceProfileName", name.clone())],
    )
    .await;
    iam_ok(
        router,
        role.name,
        "AddRoleToInstanceProfile",
        &[
            ("InstanceProfileName", name.clone()),
            ("RoleName", name.clone()),
        ],
    )
    .await;
    name
}

/// Launch the cluster of one role with `steps`, every step running alongside the others.
async fn launch(router: &MultiServiceRouter, role: &str, profile: &str, steps: Vec<Value>) -> String {
    let concurrency = steps.len().max(1);
    let launched = emr(
        router,
        "RunJobFlow",
        json!({
            "Name": format!("catalog-cli-{role}"),
            "ReleaseLabel": RELEASE_LABEL,
            "JobFlowRole": profile,
            "ServiceRole": SERVICE_ROLE,
            "Applications": [{ "Name": "Hadoop" }],
            "StepConcurrencyLevel": concurrency,
            "Steps": steps,
            "Instances": {
                "InstanceCount": 1,
                "MasterInstanceType": "m5.xlarge",
                "KeepJobFlowAliveWhenNoSteps": true,
            },
        }),
    )
    .await;
    launched["JobFlowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {role:?}: RunJobFlow answers a JobFlowId"))
        .to_string()
}

/// Poll `ListSteps` until every step of `cluster_id` is terminal, answering them by name.
async fn drained(case: &str, router: &MultiServiceRouter, cluster_id: &str) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = emr(router, "ListSteps", json!({ "ClusterId": cluster_id })).await;
        let steps: Vec<Value> = listed["Steps"].as_array().cloned().unwrap_or_default();
        let states: Vec<String> = steps
            .iter()
            .map(|step| {
                step["Status"]["State"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        if !states.is_empty() && states.iter().all(|state| TERMINAL.contains(&state.as_str())) {
            return steps;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected every step to reach a terminal state, got {states:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The step of `steps` named `name`.
fn step_named<'a>(case: &str, steps: &'a [Value], name: &str) -> &'a Value {
    steps
        .iter()
        .find(|step| step["Name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("case {case:?}: expected the step {name:?} back, got {steps:?}"))
}

/// Every row: the read the command line asked for was really made as the role the cluster runs
/// as, and the files it carried to Amazon S3 hold what the commands produced — the catalog's own
/// answer, or the catalog's own refusal.
#[tokio::test]
async fn a_command_lines_catalog_read_is_made_as_the_role_the_cluster_runs_as() {
    let router = emulator();
    emr_service_role(&router, SERVICE_ROLE).await;
    prepare(&router).await;

    let roles = roles();
    let rows = rows();

    // Every cluster is launched first, so the rows settle alongside each other rather than one
    // after the next.
    let mut launched: Vec<(&'static str, String)> = Vec::new();
    for role in &roles {
        let profile = instance_profile(&router, role).await;
        let steps: Vec<Value> = rows
            .iter()
            .filter(|row| row.role == role.name)
            .map(step_config)
            .collect();
        launched.push((role.name, launch(&router, role.name, &profile, steps).await));
    }

    for (role, cluster_id) in &launched {
        let steps = drained(role, &router, cluster_id).await;
        for row in rows.iter().filter(|row| &row.role == role) {
            let case = row.case;
            // Every row's line carries its files whatever the read came to, so each step ends
            // with the status of its last transfer: COMPLETED.
            let step = step_named(case, &steps, row.key);
            assert_eq!(
                step["Status"]["State"].as_str(),
                Some("COMPLETED"),
                "case {case:?}: the command line's last stage exited zero, got {step}"
            );
            let rc = object(&router, &format!("{}/rc.txt", row.key))
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the status file to have been carried")
                });
            let errors = object(&router, &format!("{}/err.txt", row.key))
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the error file to have been carried")
                });
            let printed = object(&router, &format!("{}/out.txt", row.key))
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the output file to have been carried")
                });
            match &row.expected {
                Expected::Served(fragments) => {
                    assert_eq!(
                        rc.trim(),
                        "0",
                        "case {case:?}: a read the catalog answered exits zero, got {rc:?} with \
                         {errors:?}"
                    );
                    assert!(
                        errors.trim().is_empty(),
                        "case {case:?}: a read the catalog answered writes no diagnostic, got \
                         {errors:?}"
                    );
                    for fragment in fragments {
                        assert!(
                            printed.contains(fragment.as_str()),
                            "case {case:?}: expected the printed answer to carry {fragment:?}, \
                             got {printed:?}"
                        );
                    }
                }
                Expected::Refused(fragments) => {
                    assert_eq!(
                        rc.trim(),
                        SERVICE_ERROR_STATUS,
                        "case {case:?}: a read the service refused exits with the CLI's \
                         service-error status, got {rc:?} with {errors:?}"
                    );
                    for fragment in fragments {
                        assert!(
                            errors.contains(fragment.as_str()),
                            "case {case:?}: expected the refusal to name {fragment:?}, got \
                             {errors:?}"
                        );
                    }
                    assert!(
                        printed.trim().is_empty(),
                        "case {case:?}: a refused read prints no answer, got {printed:?}"
                    );
                }
                Expected::NotPerformed => {
                    assert_eq!(
                        rc.trim(),
                        NOT_FOUND_STATUS,
                        "case {case:?}: an invocation this emulator performs nothing of answers \
                         the status of a command that could not be found, got {rc:?} with \
                         {errors:?}"
                    );
                    assert!(
                        errors.contains(COMMAND_NOT_FOUND),
                        "case {case:?}: expected the shell's own diagnostic, got {errors:?}"
                    );
                    assert!(
                        printed.trim().is_empty(),
                        "case {case:?}: a command that did not run prints nothing, got \
                         {printed:?}"
                    );
                }
            }
        }
    }
}

/// A step whose WHOLE command line is the read: the status the CLI exited with is the status the
/// step settles in, so a cluster whose instance role is denied the action reports a FAILED step
/// carrying that status and one that may make the call completes.
#[tokio::test]
async fn a_bare_catalog_read_settles_its_step_in_the_status_the_cli_exited_with() {
    let router = emulator();
    emr_service_role(&router, SERVICE_ROLE).await;
    prepare(&router).await;

    // (case, the role, the state the step must settle in)
    let cases: [(&str, &str, &str); 2] = [
        (
            "a role granted every action of the catalog",
            "granted",
            "COMPLETED",
        ),
        (
            "a role denied every action of the catalog",
            "denied-all",
            "FAILED",
        ),
    ];
    let roles = roles();
    let mut launched: Vec<(usize, String)> = Vec::new();
    for (index, (_, name, _)) in cases.iter().enumerate() {
        let role = roles
            .iter()
            .find(|role| &role.name == name)
            .expect("the suite holds that role");
        let profile = instance_profile(&router, role).await;
        launched.push((
            index,
            launch(
                &router,
                role.name,
                &profile,
                vec![bare_step("bare", DATABASE)],
            )
            .await,
        ));
    }

    for (index, cluster_id) in &launched {
        let (case, _, expected) = cases[*index];
        let steps = drained(case, &router, cluster_id).await;
        let step = step_named(case, &steps, "bare");
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some(expected),
            "case {case:?}: expected the step to settle {expected}, got {step}"
        );
        if expected == "FAILED" {
            let details = &step["Status"]["FailureDetails"];
            assert_eq!(
                details["Reason"].as_str(),
                Some(COMMAND_FAILED_REASON),
                "case {case:?}: expected the command's own failure reason, got {step}"
            );
            let message = details["Message"].as_str().unwrap_or_default();
            assert!(
                message.contains(SERVICE_ERROR_STATUS),
                "case {case:?}: expected the status the CLI exited with in the failure, got \
                 {message:?}"
            );
        } else {
            assert!(
                step["Status"]["FailureDetails"].is_null(),
                "case {case:?}: a completed step reports no failure, got {step}"
            );
        }
    }
}
