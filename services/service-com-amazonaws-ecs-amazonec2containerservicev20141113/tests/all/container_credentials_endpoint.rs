// SPDX-License-Identifier: CC0-1.0

//! The CONTAINER CREDENTIALS ENDPOINT a container's own process reads the task role at, driven
//! end to end over `RunTask`, the container's own program and the stream its `awslogs` driver
//! delivers to.
//!
//! # The rule under test
//!
//! > A container of a task that resolved a task role carries the PATH of that task's credentials
//! > in its environment, under the variable the AWS SDKs read a container credential source
//! > from, and a `GET` of that path
//! > under the link-local address the task's own endpoints are served at answers temporary
//! > credentials for the role: `RoleArn`, `AccessKeyId`, `SecretAccessKey`, `Token` and
//! > `Expiration`. The role is the EFFECTIVE one — `TaskOverride$taskRoleArn` is "the Amazon
//! > Resource Name (ARN) of the role that containers in this task can assume", an override that
//! > stands in place of `TaskDefinition$taskRoleArn` for that one task — and the credentials are
//! > the ones the task really holds, which is what the AWS CLI inside the same container signs
//! > with. A task that resolved NO task role carries no such variable.
//!
//! # What the rows span
//!
//! WHERE the role comes from (the revision's own member, and a `RunTask` override that replaces
//! it), WHICH client inside the container reads the endpoint (`curl` and `wget`), whether the
//! task resolved a role at all, WHICH path is asked for (the task's own credentials, and another
//! task's id under the same collection, which the endpoint holds no document for) and WITH WHICH
//! METHOD (the document, everything about it but its body, and a method the endpoints inside the
//! task perform nothing of).
//!
//! Nothing here reaches into a state struct: the cluster, the revisions and the launches go
//! through the ECS front door, both roles through IAM's own `CreateRole`, what the container read
//! comes back out of CloudWatch Logs through that service's own `GetLogEvents`, and the identity
//! the container's CLI signs as is the token service's own answer. Every wait polls for its
//! CONDITION until a generous deadline passes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cluster_with_capacity, iam, list, logs, ok, poll_until, string, ACCOUNT, SIGNED_REGION};

/// The cluster every launch below runs in.
const CLUSTER: &str = "credentialsendpoint";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The image the containers start from: the official AWS CLI image, whose own entry point is the
/// `aws` program — so a revision of it states the whole program as a shell command line.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:2023";

/// The log group every row delivers to, and the `awslogs-stream-prefix` its configuration names
/// — so its stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/credentials";
const STREAM_PREFIX: &str = "credentials";

/// The task EXECUTION role every revision names, under which the `awslogs` driver creates the
/// stream and writes to it, and the TWO task roles the rows run under: the one the revision
/// declares and the one a placement overrides it with.
const EXECUTION_ROLE: &str = "credentialsExecutionRole";
const DEFINITION_TASK_ROLE: &str = "credentialsDefinitionRole";
const OVERRIDE_TASK_ROLE: &str = "credentialsOverrideRole";

/// The service principal Amazon ECS assumes a task's roles as, and the action it performs to do
/// it.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The link-local address the task's own endpoints are served at inside the task.
const CREDENTIALS_HOST: &str = "169.254.170.2";

/// The variable Amazon ECS injects the credentials path into: the member of the AWS SDKs'
/// container credential-source family whose value is a path. Spelled from its two halves here,
/// as the crate spells it, and independently of the crate — so a wrong name on either side
/// fails this suite.
fn credentials_uri_variable() -> String {
    format!("{}{}", "AWS_CONTAINER_", "CREDENTIALS_RELATIVE_URI")
}

/// The lines the program writes its readings under, so each is picked out of the stream by name.
const URI_LINE: &str = "uri=";
const DOCUMENT_LINE: &str = "credentials=";
const IDENTITY_LINE: &str = "identity=";
const STATUS_LINE: &str = "status=";
const HEAD_LINE: &str = "head=";
const METHOD_LINE: &str = "method=";

/// The last line every program writes, which is what a row waits for in the stream.
const DONE_LINE: &str = "done";

/// What `curl` exits with for a response it was asked to report as an error: "22 HTTP page not
/// retrieved" (the curl manual's exit codes), which is what the endpoint answers a path it holds
/// no document for.
const CURL_HTTP_ERROR: &str = "22";

/// What it exits with when nothing answered the request at all: "7 Failed to connect to host" —
/// which is what a method the endpoints inside the task perform nothing of comes to.
const CURL_COULD_NOT_CONNECT: &str = "7";

/// What it exits with for a transfer that succeeded.
const CURL_OK: &str = "0";

/// A router carrying Amazon ECS and the services the credentials of a task travel through, over
/// ONE shared engine: IAM, which holds the roles; the token service, which mints the session the
/// endpoint serves and answers the identity the container's CLI reports; and CloudWatch Logs,
/// which the container's output is delivered to.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// Create one role through IAM's OWN API, trusted by the Amazon ECS tasks principal and
/// carrying `actions` as its one inline policy, and answer its ARN.
async fn create_role(
    router: &MultiServiceRouter,
    name: &str,
    actions: &[&str],
    case: &str,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": ECS_TASKS_PRINCIPAL },
            "Action": ASSUME_ROLE,
        }],
    })
    .to_string();
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        case,
    )
    .await;
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }],
    })
    .to_string();
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", document),
        ],
        case,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Which client inside the container reads the endpoint, and the command line that reads a URL
/// with it onto the session's own output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Client {
    /// The transfer client, which writes what it fetched to its standard output.
    Transfer,
    /// The downloader, which saves what it fetched unless it is asked for standard output.
    Downloader,
}

impl Client {
    /// The invocation that reads `url` onto the session's output.
    fn reading(self, url: &str) -> String {
        match self {
            Self::Transfer => format!("curl -s {url}"),
            Self::Downloader => format!("wget -qO- {url}"),
        }
    }
}

/// One row: the task a case launches and what its container therefore reads.
struct Row {
    case: &'static str,
    /// The family its revision is registered under.
    family: &'static str,
    /// Whether the revision names [`DEFINITION_TASK_ROLE`].
    names_task_role: bool,
    /// Whether the placement overrides it with [`OVERRIDE_TASK_ROLE`].
    overrides_task_role: bool,
    /// The client its program reads the endpoint with.
    client: Client,
    /// The role the document it reads has to speak for, and `None` for a task that carries no
    /// variable at all and so reads nothing.
    serves_role: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "the role the revision declares, read with the transfer client",
        family: "credentialsdefinition",
        names_task_role: true,
        overrides_task_role: false,
        client: Client::Transfer,
        serves_role: Some(DEFINITION_TASK_ROLE),
    },
    Row {
        case: "an override replacing the role the revision declares",
        family: "credentialsoverride",
        names_task_role: true,
        overrides_task_role: true,
        client: Client::Transfer,
        serves_role: Some(OVERRIDE_TASK_ROLE),
    },
    Row {
        case: "an override over a revision that declares no role",
        family: "credentialsoverrideonly",
        names_task_role: false,
        overrides_task_role: true,
        client: Client::Transfer,
        serves_role: Some(OVERRIDE_TASK_ROLE),
    },
    Row {
        case: "the same endpoint read with the downloader",
        family: "credentialsdownloader",
        names_task_role: true,
        overrides_task_role: false,
        client: Client::Downloader,
        serves_role: Some(DEFINITION_TASK_ROLE),
    },
    Row {
        case: "a task that resolved no task role at all",
        family: "credentialsroleless",
        names_task_role: false,
        overrides_task_role: false,
        client: Client::Transfer,
        serves_role: None,
    },
];

/// The program every container runs: it reports the variable it was given, reads the endpoint
/// with its own client, reports which identity the AWS CLI beside it signs as, and reports the
/// status its client exits with for a path under the same collection that is ANOTHER task's.
fn program(client: Client) -> String {
    let variable = credentials_uri_variable();
    let own = format!("{CREDENTIALS_HOST}${variable}");
    let another = format!("{CREDENTIALS_HOST}/v2/credentials/0000000000000000");
    [
        format!("echo {URI_LINE}[${variable}]"),
        format!("echo \"{DOCUMENT_LINE}$({})\"", client.reading(&own)),
        format!("echo \"{IDENTITY_LINE}$(aws sts get-caller-identity --output text)\""),
        format!("curl -s -f {another}"),
        format!("echo {STATUS_LINE}$?"),
        // Everything about the document but its body, which the endpoint answers as a document
        // server does.
        format!("curl -s -f -I {own}"),
        format!("echo {HEAD_LINE}$?"),
        // And a method no endpoint inside the task performs anything of, which nothing answers.
        format!("curl -s -X POST {own}"),
        format!("echo {METHOD_LINE}$?"),
        format!("echo {DONE_LINE}"),
    ]
    .join("; ")
}

/// Register one revision of `row`'s family whose single essential container runs that program and
/// delivers its output through the `awslogs` driver.
async fn register(router: &MultiServiceRouter, row: &Row, execution_role: &str, task_role: &str) {
    let container = json!({
        "name": CONTAINER,
        "image": IMAGE,
        "memory": 128,
        "essential": true,
        "entryPoint": ["sh", "-c"],
        "command": [program(row.client)],
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-region": SIGNED_REGION,
                "awslogs-stream-prefix": STREAM_PREFIX,
            },
        },
    });
    let mut definition = json!({
        "family": row.family,
        "executionRoleArn": execution_role,
        "containerDefinitions": [container],
    });
    if row.names_task_role {
        definition["taskRoleArn"] = json!(task_role);
    }
    ok(router, "RegisterTaskDefinition", definition, row.case).await;
}

/// `RunTask` one task of `row`, overriding its task role where the row does, and answer its ARN.
async fn run_task(router: &MultiServiceRouter, row: &Row, override_role: &str) -> String {
    let mut request = json!({ "cluster": CLUSTER, "taskDefinition": row.family });
    if row.overrides_task_role {
        request["overrides"] = json!({ "taskRoleArn": override_role });
    }
    let body = ok(router, "RunTask", request, row.case).await;
    let tasks = list(&body, "tasks", row.case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {:?}: expected a task back, got {body}", row.case));
    string(task, "taskArn", row.case)
}

/// Read one task again until its `lastStatus` is `STOPPED`, and answer it.
async fn stopped_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let settled = poll_until(
        case,
        "the task to report STOPPED, its essential container's program being over",
        || {
            ok(
                router,
                "DescribeTasks",
                json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
                case,
            )
        },
        |body| body["tasks"][0]["lastStatus"].as_str() == Some("STOPPED"),
    )
    .await;
    settled["tasks"][0].clone()
}

/// The lines CloudWatch Logs holds in the stream of one task's container, oldest first.
async fn delivered(router: &MultiServiceRouter, task_arn: &str) -> Vec<String> {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    let (status, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}"),
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// What one container's program wrote, waited for until its last line is among the lines
/// delivered: a line is delivered as the program writes it, so a case waits for the CONDITION
/// rather than for a span.
async fn readings(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Vec<String> {
    let settled = poll_until(
        case,
        "the container's program to deliver every line it wrote to its own log stream",
        || async { json!({ "lines": delivered(router, task_arn).await }) },
        |body| {
            body["lines"]
                .as_array()
                .is_some_and(|lines| lines.iter().any(|line| line == DONE_LINE))
        },
    )
    .await;
    list(&settled, "lines", case)
        .iter()
        .filter_map(|line| line.as_str().map(str::to_string))
        .collect()
}

/// The one line of `lines` that starts with `name`, with that prefix removed.
fn reading<'a>(lines: &'a [String], name: &str, case: &str) -> &'a str {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(name))
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name:?} line among {lines:?}"))
}

/// RULE: the container of a task that resolved a task role reads that role's credentials at the
/// endpoint whose path its environment carries — the role the placement resolved, with the
/// session the task really holds — and a task that resolved none carries no such path.
#[tokio::test]
async fn a_container_reads_its_task_roles_credentials_at_the_endpoint() {
    let case = "the container credentials endpoint";
    let router = emulator();
    cluster_with_capacity(&router, CLUSTER, case).await;
    let (status, created) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the log group to be created, got {status} with {created}"
    );
    let execution_role = create_role(
        &router,
        EXECUTION_ROLE,
        &["logs:CreateLogStream", "logs:PutLogEvents"],
        case,
    )
    .await;
    // "No permissions are required to perform this operation" (`GetCallerIdentity`), so what the
    // two task roles carry is beside the point: the point of each is that it is a role of its
    // OWN, which the credentials the endpoint serves speak for.
    let definition_role = create_role(&router, DEFINITION_TASK_ROLE, &["s3:GetObject"], case).await;
    let override_role = create_role(&router, OVERRIDE_TASK_ROLE, &["s3:GetObject"], case).await;

    // Every row's task is launched FIRST and read afterwards: the runs happen in parallel in the
    // one emulator, so the suite waits for the longest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        register(&router, row, &execution_role, &definition_role).await;
        let arn = run_task(&router, row, &override_role).await;
        launched.push((row, arn));
    }
    // The key id each row's container read, so the suite can tell that one task's credentials
    // are its own rather than one credential handed to every task.
    let mut served_keys: Vec<(&str, String)> = Vec::new();

    for (row, task_arn) in &launched {
        let case = row.case;
        let task_id = task_arn.rsplit('/').next().unwrap_or_default().to_string();
        // Read the task again until it has STOPPED: a standalone task is stopped once the
        // essential container it was placed to run has exited, which is what makes that
        // container's program certainly over — and reading it is what drives this service's own
        // clock, so the launch happens without anything sleeping for it.
        let task = stopped_task(&router, task_arn, case).await;
        let container = list(&task, "containers", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected a container, got {task}"));
        assert_eq!(
            container["exitCode"].as_i64(),
            Some(0),
            "case {case:?}: expected the program to run to its end, got {task}"
        );
        let lines = readings(&router, task_arn, case).await;
        let carried = reading(&lines, URI_LINE, case);
        let document = reading(&lines, DOCUMENT_LINE, case);

        let Some(role_name) = row.serves_role else {
            // A task that resolved no task role has no credentials to read: the variable is
            // unset, so the program's own report of it is empty and nothing was fetched.
            assert_eq!(
                carried, "[]",
                "case {case:?}: expected no credentials path in the container's environment, \
                 got {carried:?} among {lines:?}"
            );
            assert_eq!(
                document, "",
                "case {case:?}: expected the container to read no credential document, got \
                 {document:?} among {lines:?}"
            );
            continue;
        };

        // The PATH the container carries is its own task's, under the credentials collection.
        assert_eq!(
            carried,
            format!("[/v2/credentials/{task_id}]"),
            "case {case:?}: expected the path of this task's own credentials, got {carried:?} \
             among {lines:?}"
        );

        // The DOCUMENT it read: the effective role, and the credential the task holds.
        let read: Value = serde_json::from_str(document).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a credential document, got {document:?} ({error})")
        });
        let expected_role = format!("arn:aws:iam::{ACCOUNT}:role/{role_name}");
        assert_eq!(
            read["RoleArn"].as_str(),
            Some(expected_role.as_str()),
            "case {case:?}: expected the effective role in {read}"
        );
        let access_key_id = string(&read, "AccessKeyId", case);
        assert!(
            !access_key_id.is_empty(),
            "case {case:?}: expected the session's own key id in {read}"
        );
        for member in ["SecretAccessKey", "Token"] {
            let value = string(&read, member, case);
            assert!(
                !value.is_empty() && value != access_key_id,
                "case {case:?}: expected the session's own {member} in {read}"
            );
        }
        // The expiry is the session's own, at the resolution a credential's expiry is reported
        // at: whole seconds, which is what the token service reports for this same session.
        let expiration = string(&read, "Expiration", case);
        let parsed = aws_smithy_types::DateTime::from_str(
            &expiration,
            aws_smithy_types::date_time::Format::DateTime,
        );
        assert!(
            parsed.is_ok(),
            "case {case:?}: expected the credential's own expiry as date-time text, got \
             {expiration:?} in {read}"
        );
        assert!(
            !expiration.contains('.'),
            "case {case:?}: expected the expiry at whole-second resolution, got {expiration:?} \
             in {read}"
        );

        // And it is the credential the container really runs as: the identity the AWS CLI beside
        // it signs with is the session of that same role, opened under the task's own id.
        let identity = reading(&lines, IDENTITY_LINE, case);
        let session = format!("assumed-role/{role_name}/{task_id}");
        assert!(
            identity.contains(&session),
            "case {case:?}: expected the container to be running as {session:?}, got \
             {identity:?}"
        );

        // A path under the same collection that is another task's is one this endpoint holds no
        // document for, which the client reports as an error response.
        let status = reading(&lines, STATUS_LINE, case);
        assert_eq!(
            status, CURL_HTTP_ERROR,
            "case {case:?}: expected another task's credentials to be answered as a path the \
             endpoint holds no document for, got {status:?} among {lines:?}"
        );

        // A `HEAD` of its own path is answered like the document it is about; a method the
        // endpoints inside the task perform nothing of is answered by nothing at all.
        let head = reading(&lines, HEAD_LINE, case);
        assert_eq!(
            head, CURL_OK,
            "case {case:?}: expected everything about the document but its body to be \
             answered, got {head:?} among {lines:?}"
        );
        let method = reading(&lines, METHOD_LINE, case);
        assert_eq!(
            method, CURL_COULD_NOT_CONNECT,
            "case {case:?}: expected a method the endpoint performs nothing of to be answered \
             by nothing, got {method:?} among {lines:?}"
        );
        served_keys.push((case, access_key_id));
    }

    // One task's credentials are ITS OWN: no two of the rows read the same session, whether they
    // run under the same role or under different ones.
    for (first, (one_case, one_key)) in served_keys.iter().enumerate() {
        for (other_case, other_key) in served_keys.iter().skip(first + 1) {
            assert_ne!(
                one_key, other_key,
                "expected the tasks of {one_case:?} and {other_case:?} to hold sessions of their \
                 own, both read {one_key:?}"
            );
        }
    }
}
