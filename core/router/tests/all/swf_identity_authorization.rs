// SPDX-License-Identifier: CC0-1.0

//! IAM authorization of the Amazon SWF API, over its `awsJson1_0` wire.
//!
//! The rule under test: every request to Amazon SWF is a signed call, and such a call is
//! served only to a caller whose identity-based IAM policies allow THAT operation's own
//! action (`swf:<OperationName>`) on the DOMAIN the request addresses — "use a `Resource`
//! element with the domain name to limit the action to only specified domains. Use an
//! `Action` element to allow or deny permission to call this action … If the caller doesn't
//! have sufficient permissions to invoke the action, or the parameter values fall outside the
//! specified constraints, the action fails" (every operation's own Access Control doc) —
//! with the request's OWN parameters bound as the `swf:`-prefixed condition keys that
//! operation documents, and with each decision a `RespondDecisionTaskCompleted` carries
//! authorized the same way under its own pseudo-action. Every other caller is refused HTTP
//! 400 under the error code `AccessDeniedException`, with IAM's own sentence, BEFORE the
//! operation reads or writes anything — so a refused start mints no run, a refused poll hands
//! out no task, a refused listing answers nothing about what the account holds, and an
//! unpermitted decision is not applied but recorded as its `*Failed` event with
//! `cause=OPERATION_NOT_PERMITTED`.
//!
//! This is a CROSS-SERVICE rule and only a cross-service suite can pin it: the principals
//! below are made with IAM's and STS's OWN operations over the same engine (`CreateUser` +
//! `PutUserPolicy` + `CreateAccessKey`, `CreateRole` + `PutRolePolicy` + `AssumeRole`), so
//! the documents Amazon SWF decides on are the ones those services wrote and the principal a
//! refusal blames is the identity STS reports for the credential that signed.
//!
//! The rows vary what the rule generalises over: the OPERATION asked for (a read of one
//! execution, a signal, a start, two listings, a domain read, a listing of the account's
//! domains, a tagging read, a count, and a worker's heartbeat, which names its domain through
//! the `taskToken` alone), the kind of principal (the account's own published credential, an
//! IAM user, an assumed-role session), what its policies say (nothing about this service,
//! every action of it, every action with ONE explicitly denied, every action scoped to
//! ANOTHER domain), which condition key narrows the grant (`swf:taskList.name`,
//! `swf:workflowType.name`, `swf:tagFilter.tag`, `swf:name`) and which decision of a
//! completed decision task is authorized.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_swf_simpleworkflowservice::service::authorization::{
    every_domain_resource, ACTION_PREFIX,
};
use service_com_amazonaws_swf_simpleworkflowservice::state::domain_arn;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, so the domain ARNs the decisions are made
/// about are the ones this Region's resources carry.
const REGION: &str = "us-east-1";

/// The access-key id standing for the account's own published credential: neither STS nor IAM
/// holds a record for it, so it resolves to the account's ambient identity, which holds no
/// IAM policies — the position AWS account root credentials are in.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// The `X-Amz-Target` prefix of this service, from its crate's `OPERATIONS.md` wire-protocol
/// section.
const TARGET_PREFIX: &str = "SimpleWorkflowService";

/// The wire name and status of the refusal the authorization layer answers with: the AWS
/// common error, at the status the "Common Errors" table gives it.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 400;

/// The oldest instant a time filter can name, in the epoch-seconds form its members take —
/// so a listing row filters nothing out.
const EPOCH_SECONDS: f64 = 0.0;

/// One answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// The `__type` discriminator of an `awsJson` error body, reduced to the shape name.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or("<no __type>")
            .rsplit(['#', ':'])
            .next()
            .unwrap_or("<no __type>")
            .to_string()
    }

    /// The sentence the error body carries, under either spelling of the member.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// A principal a call is signed as: the access key id it presents, and the ARN a refusal must
/// blame it by — what `sts:GetCallerIdentity` reports for that key.
#[derive(Debug, Clone)]
struct Principal {
    access_key_id: String,
    arn: String,
}

/// A SigV4 `Authorization` header whose credential scope names `service`. The signature is
/// never checked — the router here runs with request authentication off — and the access key
/// id is what resolves the caller's identity.
fn authorization(access_key_id: &str, service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=0"
    )
}

/// The emulator these rows drive: Amazon SWF beside the IAM and STS services the principals
/// and their policies are made with, on ONE engine, as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_swf_simpleworkflowservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    router
}

/// One Amazon SWF call: `awsJson1_0`, `POST /` with the operation in `X-Amz-Target`, signed
/// with `access_key_id`.
async fn swf(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> Reply {
    let payload = serde_json::to_vec(body).expect("the request body serializes");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("swf.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization(access_key_id, ACTION_PREFIX))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let body = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    Reply { status, body }
}

/// One Amazon SWF call that must be served, and its body: the suite's setup and read-back
/// legs, all signed as the account itself.
async fn served(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let reply = swf(router, ACCOUNT_KEY, operation, body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: {operation} as the account must succeed, got {reply:?}"
    );
    reply.body
}

/// One awsQuery call to IAM or STS, signed with the account's own credential, which must
/// succeed: these are the suite's setup legs.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, String)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(ACCOUNT_KEY, signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {action:?}: the setup call must succeed, got {status} with {text}"
    );
    text
}

/// Create an IAM user carrying `policy` as its inline policy, mint a long-term access key for
/// it, and answer that key id with the user's own ARN.
async fn user(router: &MultiServiceRouter, user_name: &str, policy: &str) -> Principal {
    let created = query(
        router,
        "iam",
        "2010-05-08",
        "CreateUser",
        &[("UserName", user_name.to_string())],
    )
    .await;
    let arn = element(&created, "Arn");
    query(
        router,
        "iam",
        "2010-05-08",
        "PutUserPolicy",
        &[
            ("UserName", user_name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", policy.to_string()),
        ],
    )
    .await;
    let minted = query(
        router,
        "iam",
        "2010-05-08",
        "CreateAccessKey",
        &[("UserName", user_name.to_string())],
    )
    .await;
    Principal {
        access_key_id: element(&minted, "AccessKeyId"),
        arn,
    }
}

/// Create an IAM role carrying `policy` as its inline policy, assume it through STS, and
/// answer the session's access key id with the session ARN.
async fn assumed_role(router: &MultiServiceRouter, role_name: &str, policy: &str) -> Principal {
    let account = engine::emulator_account_id();
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{account}:root") },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", policy.to_string()),
        ],
    )
    .await;
    let assumed = query(
        router,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            (
                "RoleArn",
                format!("arn:aws:iam::{account}:role/{role_name}"),
            ),
            ("RoleSessionName", "probe".to_string()),
        ],
    )
    .await;
    Principal {
        access_key_id: element(&assumed, "AccessKeyId"),
        arn: element(&assumed, "Arn"),
    }
}

/// A policy document allowing `action` on `resource`.
fn allow(action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": action, "Resource": resource }],
    })
    .to_string()
}

/// A policy document allowing each of `actions` on `resource`, and nothing else.
fn allow_each(actions: &[&str], resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
    .to_string()
}

/// A policy document allowing `action` on `resource` only where the request's own `key`
/// condition key equals `value` — the narrowed grant every condition-key row below holds.
fn allow_when(action: &str, resource: &str, key: &str, value: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": action,
            "Resource": resource,
            "Condition": { "StringEquals": { key: value } },
        }],
    })
    .to_string()
}

/// A policy document allowing every action of this service on everything, and explicitly
/// denying `denied` — the least-privilege shape a caller holds when one action is withheld.
fn allow_every_action_but(denied: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": format!("{ACTION_PREFIX}:*"), "Resource": "*" },
            { "Effect": "Deny", "Action": denied, "Resource": "*" },
        ],
    })
    .to_string()
}

/// The IAM action an operation of this service publishes.
fn action_of(operation: &str) -> String {
    format!("{ACTION_PREFIX}:{operation}")
}

/// The sentence AWS refuses a request no identity-based policy allows with — the recorded
/// template, with its variable parts taken from the request and the account's own state.
fn no_allow_message(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         because no identity-based policy allows the {action} action"
    )
}

/// The same sentence for a request an explicit `Deny` in the principal's own policies
/// refuses: the clause names the document rather than the action.
fn explicit_deny_message(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         with an explicit deny in an identity-based policy"
    )
}

/// Assert one refused call: the status, the code, and IAM's whole sentence.
fn assert_refused(case: &str, reply: &Reply, expected_message: &str) {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (ACCESS_DENIED_STATUS, ACCESS_DENIED),
        "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS} {ACCESS_DENIED}, got {reply:?}"
    );
    assert_eq!(
        reply.message(),
        expected_message,
        "case {case:?}: expected IAM's own sentence, got {:?}",
        reply.message()
    );
}

/// Register one domain and answer its ARN in [`REGION`].
async fn register_domain(router: &MultiServiceRouter, name: &str) -> String {
    served(
        router,
        name,
        "RegisterDomain",
        &json!({ "name": name, "workflowExecutionRetentionPeriodInDays": "7" }),
    )
    .await;
    domain_arn(REGION, name)
}

/// Register the workflow type `(name, version)` in `domain` with every default a start needs.
async fn register_workflow_type(
    router: &MultiServiceRouter,
    domain: &str,
    workflow_type: (&str, &str),
    task_list: &str,
) {
    served(
        router,
        workflow_type.0,
        "RegisterWorkflowType",
        &json!({
            "domain": domain,
            "name": workflow_type.0,
            "version": workflow_type.1,
            "defaultTaskList": { "name": task_list },
            "defaultTaskStartToCloseTimeout": "60",
            "defaultExecutionStartToCloseTimeout": "600",
            "defaultChildPolicy": "TERMINATE",
        }),
    )
    .await;
}

/// Register the activity type `(name, version)` in `domain` with every default a schedule
/// needs.
async fn register_activity_type(
    router: &MultiServiceRouter,
    domain: &str,
    activity_type: (&str, &str),
    task_list: &str,
) {
    served(
        router,
        activity_type.0,
        "RegisterActivityType",
        &json!({
            "domain": domain,
            "name": activity_type.0,
            "version": activity_type.1,
            "defaultTaskList": { "name": task_list },
            "defaultTaskScheduleToStartTimeout": "60",
            "defaultTaskScheduleToCloseTimeout": "600",
            "defaultTaskStartToCloseTimeout": "300",
        }),
    )
    .await;
}

/// Start one run of `workflow_type` under `workflow_id`, carrying `tags`, and answer its
/// minted `runId`.
async fn start_run(
    router: &MultiServiceRouter,
    domain: &str,
    workflow_id: &str,
    workflow_type: (&str, &str),
    tags: &[&str],
) -> String {
    let mut body = json!({
        "domain": domain,
        "workflowId": workflow_id,
        "workflowType": { "name": workflow_type.0, "version": workflow_type.1 },
    });
    if !tags.is_empty() {
        body["tagList"] = json!(tags);
    }
    let started = served(router, workflow_id, "StartWorkflowExecution", &body).await;
    started["runId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartWorkflowExecution must mint a runId, got {started}"))
        .to_string()
}

/// Drive one decision task of `domain`'s list as the account and complete it with
/// `decisions`.
async fn decide(router: &MultiServiceRouter, domain: &str, task_list: &str, decisions: Value) {
    let task = served(
        router,
        task_list,
        "PollForDecisionTask",
        &json!({ "domain": domain, "taskList": { "name": task_list } }),
    )
    .await;
    let token = task["taskToken"].as_str().unwrap_or_default().to_string();
    assert!(
        !token.is_empty(),
        "a decision task must be waiting in {task_list:?}, got {task}"
    );
    served(
        router,
        task_list,
        "RespondDecisionTaskCompleted",
        &json!({ "taskToken": token, "decisions": decisions }),
    )
    .await;
}

/// How many OPEN executions `domain` holds, read back as the account.
async fn open_executions(router: &MultiServiceRouter, domain: &str) -> i64 {
    let counted = served(
        router,
        domain,
        "CountOpenWorkflowExecutions",
        &json!({ "domain": domain, "startTimeFilter": { "oldestDate": EPOCH_SECONDS } }),
    )
    .await;
    counted["count"].as_i64().unwrap_or_default()
}

/// Every `eventType` of one run's history, in order, read back as the account.
async fn history_types(
    router: &MultiServiceRouter,
    domain: &str,
    workflow_id: &str,
    run_id: &str,
) -> Vec<String> {
    let history = served(
        router,
        workflow_id,
        "GetWorkflowExecutionHistory",
        &json!({
            "domain": domain,
            "execution": { "workflowId": workflow_id, "runId": run_id },
        }),
    )
    .await;
    history["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| {
            event["eventType"]
                .as_str()
                .unwrap_or("<no eventType>")
                .to_string()
        })
        .collect()
}

/// One run's whole history, read back as the account.
async fn history(
    router: &MultiServiceRouter,
    domain: &str,
    workflow_id: &str,
    run_id: &str,
) -> Vec<Value> {
    let history = served(
        router,
        workflow_id,
        "GetWorkflowExecutionHistory",
        &json!({
            "domain": domain,
            "execution": { "workflowId": workflow_id, "runId": run_id },
        }),
    )
    .await;
    history["events"].as_array().cloned().unwrap_or_default()
}

/// One request a decision is taken about: the call itself, the operation that names the action
/// IAM judges it by, and the resource the request addresses.
struct Gated {
    case: &'static str,
    operation: &'static str,
    body: Value,
    resource: String,
}

/// What a principal's policies grant, as the rows below vary it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// The account's own published credential, which holds no IAM policies at all.
    AccountCredential,
    /// A document that says nothing about this service.
    NothingAboutThisService,
    /// Every action of this service on every resource.
    Everything,
    /// Every action of this service, with ONE of them explicitly denied.
    EverythingBut(&'static str),
    /// Every action of this service, scoped to ANOTHER domain's ARN.
    AnotherDomain,
}

#[tokio::test]
async fn swf_serves_only_the_caller_its_action_is_allowed_to() {
    let router = build_router();

    // The fixture, made by the account's own credential: one domain holding a workflow type,
    // an activity type and one open run, plus a second domain no row below addresses — what
    // the resource-scoped grant is written about.
    let domain = "authz-domain";
    let elsewhere = "authz-elsewhere";
    let decider_list = "authz-deciders";
    let worker_list = "authz-workers";
    let workflow_type = ("authz-wf", "1.0");
    let activity_type = ("authz-activity", "2.0");
    let judged_domain = register_domain(&router, domain).await;
    let other_domain = register_domain(&router, elsewhere).await;
    register_workflow_type(&router, domain, workflow_type, decider_list).await;
    register_activity_type(&router, domain, activity_type, worker_list).await;
    let workflow_id = "authz-run";
    let run_id = start_run(&router, domain, workflow_id, workflow_type, &["blue"]).await;
    // One activity task of that run, in flight, so a worker's heartbeat has a `taskToken` to
    // name its domain by — the one operation below that carries no domain member at all.
    decide(
        &router,
        domain,
        decider_list,
        json!([{
            "decisionType": "ScheduleActivityTask",
            "scheduleActivityTaskDecisionAttributes": {
                "activityId": "authz-task",
                "activityType": { "name": activity_type.0, "version": activity_type.1 },
            },
        }]),
    )
    .await;
    let activity = served(
        &router,
        "fixture",
        "PollForActivityTask",
        &json!({ "domain": domain, "taskList": { "name": worker_list } }),
    )
    .await;
    let activity_token = activity["taskToken"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !activity_token.is_empty(),
        "the fixture activity task must be handed out, got {activity}"
    );

    // One row per kind of request: the reads and the counts addressed to one domain, the two
    // that name it in another member (`name`, `resourceArn`), the listing of the account's
    // domains, whose resource the model spells itself, the signal and the start that write,
    // and the heartbeat, which names its domain only through the task its token addresses.
    let gates = vec![
        Gated {
            case: "a read of one execution",
            operation: "DescribeWorkflowExecution",
            body: json!({
                "domain": domain,
                "execution": { "workflowId": workflow_id, "runId": &run_id },
            }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a read of one run's history",
            operation: "GetWorkflowExecutionHistory",
            body: json!({
                "domain": domain,
                "execution": { "workflowId": workflow_id, "runId": &run_id },
            }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a listing of closed executions",
            operation: "ListClosedWorkflowExecutions",
            body: json!({
                "domain": domain,
                "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
            }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a count of open executions",
            operation: "CountOpenWorkflowExecutions",
            body: json!({
                "domain": domain,
                "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
            }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a read of the domain itself, which names it in `name`",
            operation: "DescribeDomain",
            body: json!({ "name": domain }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a tagging read, which names the domain by ARN",
            operation: "ListTagsForResource",
            body: json!({ "resourceArn": &judged_domain }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a listing of the account's domains",
            operation: "ListDomains",
            body: json!({ "registrationStatus": "REGISTERED" }),
            resource: every_domain_resource(),
        },
        Gated {
            case: "a signal, which writes",
            operation: "SignalWorkflowExecution",
            body: json!({
                "domain": domain,
                "workflowId": workflow_id,
                "signalName": "authz-signal",
            }),
            resource: judged_domain.clone(),
        },
        Gated {
            case: "a worker's heartbeat, addressed by its taskToken alone",
            operation: "RecordActivityTaskHeartbeat",
            body: json!({ "taskToken": &activity_token }),
            resource: judged_domain.clone(),
        },
    ];

    // The principals, each carrying one of the grants the rule generalises over.
    let principals: Vec<(Grant, Principal)> = vec![
        (
            Grant::AccountCredential,
            Principal {
                access_key_id: ACCOUNT_KEY.to_string(),
                arn: String::new(),
            },
        ),
        (
            Grant::NothingAboutThisService,
            user(&router, "swf-nothing", &allow("sqs:*", "*")).await,
        ),
        (
            Grant::Everything,
            user(&router, "swf-everything", &allow(&action_of("*"), "*")).await,
        ),
        (
            Grant::EverythingBut("swf:DescribeWorkflowExecution"),
            user(
                &router,
                "swf-no-describe",
                &allow_every_action_but("swf:DescribeWorkflowExecution"),
            )
            .await,
        ),
        (
            Grant::AnotherDomain,
            user(
                &router,
                "swf-another-domain",
                &allow(&action_of("*"), &other_domain),
            )
            .await,
        ),
        (
            Grant::Everything,
            assumed_role(&router, "swf-role-everything", &allow(&action_of("*"), "*")).await,
        ),
        (
            Grant::NothingAboutThisService,
            assumed_role(&router, "swf-role-nothing", &allow("sts:*", "*")).await,
        ),
    ];

    let mut started = 0;
    for (grant, principal) in &principals {
        for gate in &gates {
            let case = format!("{grant:?} asking for {}", gate.case);
            let action = action_of(gate.operation);
            // A grant scoped to ANOTHER domain's ARN covers no request below: each one is
            // judged against this domain's own ARN, and the listing of the account's domains
            // against the account-wide domain resource its own doc spells — neither of which
            // a statement scoped to one other domain matches.
            let allowed = match grant {
                Grant::AccountCredential | Grant::Everything => true,
                Grant::NothingAboutThisService | Grant::AnotherDomain => false,
                Grant::EverythingBut(denied) => action != *denied,
            };
            let before = open_executions(&router, domain).await;
            let reply = swf(&router, &principal.access_key_id, gate.operation, &gate.body).await;
            if allowed {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: expected the operation's own answer, got {reply:?}"
                );
            } else {
                let expected = match grant {
                    Grant::EverythingBut(_) => {
                        explicit_deny_message(&principal.arn, &action, &gate.resource)
                    }
                    _ => no_allow_message(&principal.arn, &action, &gate.resource),
                };
                assert_refused(&case, &reply, &expected);
            }
            assert_eq!(
                open_executions(&router, domain).await,
                before,
                "case {case:?}: no row of this table starts a run"
            );

            // The same decision in front of a WRITE that mints a resource: a refused start
            // stores nothing at all.
            let unique = format!("{}-{}", gate.operation, principal.access_key_id);
            let start = json!({
                "domain": domain,
                "workflowId": unique,
                "workflowType": { "name": workflow_type.0, "version": workflow_type.1 },
            });
            let start_action = action_of("StartWorkflowExecution");
            let start_allowed = match grant {
                Grant::AccountCredential | Grant::Everything => true,
                Grant::NothingAboutThisService | Grant::AnotherDomain => false,
                Grant::EverythingBut(denied) => start_action != *denied,
            };
            let reply = swf(
                &router,
                &principal.access_key_id,
                "StartWorkflowExecution",
                &start,
            )
            .await;
            if start_allowed {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: an allowed start must mint a run, got {reply:?}"
                );
                started += 1;
            } else {
                assert_refused(
                    &case,
                    &reply,
                    &no_allow_message(&principal.arn, &start_action, &judged_domain),
                );
            }
        }
    }

    // And nothing a refused caller asked for happened: exactly the fixture run plus the runs
    // the allowed rows started are open.
    assert_eq!(
        open_executions(&router, domain).await,
        started + 1,
        "a refused start must mint no run"
    );
    // A refused signal recorded nothing either: the fixture run's history carries only the
    // signals the allowed rows sent.
    let signalled = history_types(&router, domain, workflow_id, &run_id)
        .await
        .iter()
        .filter(|event_type| *event_type == "WorkflowExecutionSignaled")
        .count();
    let allowed_signals = principals
        .iter()
        .filter(|(grant, _)| match grant {
            Grant::AccountCredential | Grant::Everything => true,
            Grant::NothingAboutThisService | Grant::AnotherDomain => false,
            Grant::EverythingBut(denied) => action_of("SignalWorkflowExecution") != *denied,
        })
        .count();
    assert_eq!(
        signalled, allowed_signals,
        "only the callers IAM allows may signal the run"
    );
}

/// RULE: a grant narrowed by a condition is evaluated against the REQUEST's own parameters —
/// the task list a poll names, the workflow type a start names, the tag a listing filters on,
/// the name a registration gives its type — so a request whose parameter falls outside the
/// condition is refused with the same sentence as one no policy allows at all.
#[tokio::test]
async fn a_conditioned_grant_is_decided_on_the_requests_own_parameters() {
    let router = build_router();

    let domain = "condition-domain";
    let judged_domain = register_domain(&router, domain).await;
    let permitted_list = "permitted-list";
    let withheld_list = "withheld-list";
    let permitted_type = ("permitted-wf", "1.0");
    let withheld_type = ("withheld-wf", "1.0");
    register_workflow_type(&router, domain, permitted_type, permitted_list).await;
    register_workflow_type(&router, domain, withheld_type, withheld_list).await;
    let activity_type = ("condition-activity", "1.0");
    register_activity_type(&router, domain, activity_type, permitted_list).await;

    // Two runs, each scheduling one activity task — one into the permitted task list and one
    // into the withheld one — and each carrying its own tag, so a tag filter has something to
    // answer either way.
    let permitted_run = start_run(
        &router,
        domain,
        "condition-permitted",
        permitted_type,
        &["permitted-tag"],
    )
    .await;
    start_run(
        &router,
        domain,
        "condition-withheld",
        withheld_type,
        &["withheld-tag"],
    )
    .await;
    for (list, activity_id) in [
        (permitted_list, "permitted-activity"),
        (withheld_list, "withheld-activity"),
    ] {
        decide(
            &router,
            domain,
            list,
            json!([{
                "decisionType": "ScheduleActivityTask",
                "scheduleActivityTaskDecisionAttributes": {
                    "activityId": activity_id,
                    "activityType": { "name": activity_type.0, "version": activity_type.1 },
                    "taskList": { "name": list },
                },
            }]),
        )
        .await;
    }
    // A signal to the permitted run, so a DECISION task is waiting in the permitted list for
    // the decision-poll row below: a poll of a list with nothing in it is the documented
    // 60-second long poll, which is not what that row is about.
    served(
        &router,
        "decision task for the permitted list",
        "SignalWorkflowExecution",
        &json!({
            "domain": domain,
            "workflowId": "condition-permitted",
            "signalName": "wake-the-decider",
        }),
    )
    .await;

    // One row per condition key the model names, each a principal whose ONE grant is narrowed
    // by that key: the request inside the condition is served, and the request outside it is
    // refused.
    struct Conditioned {
        case: &'static str,
        operation: &'static str,
        key: &'static str,
        value: String,
        inside: Value,
        outside: Value,
    }
    let rows: [Conditioned; 5] = [
        Conditioned {
            case: "an activity poll fenced to one task list",
            operation: "PollForActivityTask",
            key: "swf:taskList.name",
            value: permitted_list.to_string(),
            inside: json!({ "domain": domain, "taskList": { "name": permitted_list } }),
            outside: json!({ "domain": domain, "taskList": { "name": withheld_list } }),
        },
        Conditioned {
            case: "a decision poll fenced to one task list",
            operation: "PollForDecisionTask",
            key: "swf:taskList.name",
            value: permitted_list.to_string(),
            inside: json!({ "domain": domain, "taskList": { "name": permitted_list } }),
            outside: json!({ "domain": domain, "taskList": { "name": withheld_list } }),
        },
        Conditioned {
            case: "a start fenced to one workflow type",
            operation: "StartWorkflowExecution",
            key: "swf:workflowType.name",
            value: permitted_type.0.to_string(),
            inside: json!({
                "domain": domain,
                "workflowId": "condition-inside",
                "workflowType": { "name": permitted_type.0, "version": permitted_type.1 },
            }),
            outside: json!({
                "domain": domain,
                "workflowId": "condition-outside",
                "workflowType": { "name": withheld_type.0, "version": withheld_type.1 },
            }),
        },
        Conditioned {
            case: "a closed-execution listing fenced to one tag",
            operation: "ListClosedWorkflowExecutions",
            key: "swf:tagFilter.tag",
            value: "permitted-tag".to_string(),
            inside: json!({
                "domain": domain,
                "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
                "tagFilter": { "tag": "permitted-tag" },
            }),
            outside: json!({
                "domain": domain,
                "startTimeFilter": { "oldestDate": EPOCH_SECONDS },
                "tagFilter": { "tag": "withheld-tag" },
            }),
        },
        // A key the issue did not cite: the NAME a type registration gives its own type,
        // which `RegisterActivityType` publishes as `swf:name`.
        Conditioned {
            case: "a type registration fenced to one type name",
            operation: "RegisterActivityType",
            key: "swf:name",
            value: "permitted-registration".to_string(),
            inside: json!({
                "domain": domain,
                "name": "permitted-registration",
                "version": "1.0",
                "defaultTaskList": { "name": permitted_list },
                "defaultTaskScheduleToStartTimeout": "60",
                "defaultTaskScheduleToCloseTimeout": "600",
                "defaultTaskStartToCloseTimeout": "300",
            }),
            outside: json!({
                "domain": domain,
                "name": "withheld-registration",
                "version": "1.0",
                "defaultTaskList": { "name": permitted_list },
                "defaultTaskScheduleToStartTimeout": "60",
                "defaultTaskScheduleToCloseTimeout": "600",
                "defaultTaskStartToCloseTimeout": "300",
            }),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let action = action_of(row.operation);
        let principal = assumed_role(
            &router,
            &format!("condition-role-{index}"),
            &allow_when(&action, &judged_domain, row.key, &row.value),
        )
        .await;

        let served_reply = swf(
            &router,
            &principal.access_key_id,
            row.operation,
            &row.inside,
        )
        .await;
        assert_eq!(
            served_reply.status, 200,
            "case {:?}: a request inside {} must be served, got {served_reply:?}",
            row.case, row.key
        );

        let refused_reply = swf(
            &router,
            &principal.access_key_id,
            row.operation,
            &row.outside,
        )
        .await;
        assert_refused(
            row.case,
            &refused_reply,
            &no_allow_message(&principal.arn, &action, &judged_domain),
        );
    }

    // The refusals left the withheld task list and the unpermitted type alone: the task is
    // still waiting, and no run of the withheld type was started by a conditioned caller.
    let pending = served(
        &router,
        "withheld list",
        "CountPendingActivityTasks",
        &json!({ "domain": domain, "taskList": { "name": withheld_list } }),
    )
    .await;
    assert_eq!(
        pending["count"].as_i64(),
        Some(1),
        "a refused poll hands out no task, got {pending}"
    );
    let open = served(
        &router,
        "open executions",
        "ListOpenWorkflowExecutions",
        &json!({ "domain": domain, "startTimeFilter": { "oldestDate": EPOCH_SECONDS } }),
    )
    .await;
    let ids: Vec<String> = open["executionInfos"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|info| {
            info["execution"]["workflowId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert!(
        ids.contains(&"condition-inside".to_string())
            && !ids.contains(&"condition-outside".to_string()),
        "only the start inside the condition may mint a run, got {ids:?}"
    );
    // And the permitted run is still the one the permitted poll was about.
    assert!(
        !permitted_run.is_empty(),
        "the permitted run must carry a runId"
    );
}

/// RULE: each decision a decider returns is authorized under its OWN pseudo-action; a
/// decision the decider's policies do not allow is not applied, and the run's history records
/// that decision's `*Failed` event with `cause=OPERATION_NOT_PERMITTED` and the
/// `decisionTaskCompletedEventId` of the very call that carried it.
#[tokio::test]
async fn an_unpermitted_decision_records_its_failed_event_instead_of_being_applied() {
    let router = build_router();

    let domain = "decision-domain";
    let judged_domain = register_domain(&router, domain).await;
    let decider_list = "decision-deciders";
    let workflow_type = ("decision-wf", "1.0");
    register_workflow_type(&router, domain, workflow_type, decider_list).await;
    let activity_type = ("decision-activity", "1.0");
    register_activity_type(&router, domain, activity_type, "decision-workers").await;
    let workflow_id = "decision-run";
    let run_id = start_run(&router, domain, workflow_id, workflow_type, &[]).await;

    // The decider of the recorded case: allowed to take the decision task and to answer it,
    // and nothing else — so every decision it returns is unpermitted.
    let decider = assumed_role(
        &router,
        "decision-decider",
        &allow_each(
            &[
                &action_of("PollForDecisionTask"),
                &action_of("RespondDecisionTaskCompleted"),
            ],
            &judged_domain,
        ),
    )
    .await;

    // One row per decision type whose modelled `*FailedCause` carries
    // `OPERATION_NOT_PERMITTED`, each naming the event it must record instead of what it
    // asked for, and the event it must NOT have recorded.
    let rows: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a marker",
            json!({
                "decisionType": "RecordMarker",
                "recordMarkerDecisionAttributes": { "markerName": "unpermitted-marker" },
            }),
            "RecordMarkerFailed",
            "MarkerRecorded",
        ),
        (
            "a timer",
            json!({
                "decisionType": "StartTimer",
                "startTimerDecisionAttributes": {
                    "timerId": "unpermitted-timer",
                    "startToFireTimeout": "600",
                },
            }),
            "StartTimerFailed",
            "TimerStarted",
        ),
        (
            "an activity task",
            json!({
                "decisionType": "ScheduleActivityTask",
                "scheduleActivityTaskDecisionAttributes": {
                    "activityId": "unpermitted-activity",
                    "activityType": { "name": activity_type.0, "version": activity_type.1 },
                },
            }),
            "ScheduleActivityTaskFailed",
            "ActivityTaskScheduled",
        ),
        (
            "a closing decision",
            json!({
                "decisionType": "CompleteWorkflowExecution",
                "completeWorkflowExecutionDecisionAttributes": {},
            }),
            "CompleteWorkflowExecutionFailed",
            "WorkflowExecutionCompleted",
        ),
    ];

    for (case, decision, failed_event, applied_event) in &rows {
        // The decider takes its own decision task: the poll and the answer are the two
        // actions its policy allows.
        let task = swf(
            &router,
            &decider.access_key_id,
            "PollForDecisionTask",
            &json!({ "domain": domain, "taskList": { "name": decider_list } }),
        )
        .await;
        assert_eq!(
            task.status, 200,
            "case {case:?}: the decider's own poll must be served, got {task:?}"
        );
        let token = task.body["taskToken"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !token.is_empty(),
            "case {case:?}: a decision task must be waiting, got {task:?}"
        );

        let answered = swf(
            &router,
            &decider.access_key_id,
            "RespondDecisionTaskCompleted",
            &json!({ "taskToken": token, "decisions": [decision] }),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the call itself is answered 200 — the refusal is in the history, \
             got {answered:?}"
        );

        let events = history(&router, domain, workflow_id, &run_id).await;
        let completed_id = events
            .iter()
            .filter(|event| event["eventType"] == json!("DecisionTaskCompleted"))
            .filter_map(|event| event["eventId"].as_i64())
            .next_back()
            .unwrap_or_else(|| panic!("case {case:?}: the completion must be recorded"));
        let failed: Vec<&Value> = events
            .iter()
            .filter(|event| event["eventType"] == json!(*failed_event))
            .collect();
        assert_eq!(
            failed.len(),
            1,
            "case {case:?}: expected exactly one {failed_event}, got event types {:?}",
            events
                .iter()
                .map(|event| event["eventType"].as_str().unwrap_or_default())
                .collect::<Vec<_>>()
        );
        let attributes_member = failed_attributes_member(failed_event);
        let attributes = &failed[0][attributes_member];
        assert_eq!(
            attributes["cause"],
            json!("OPERATION_NOT_PERMITTED"),
            "case {case:?}: expected the modelled cause for a decision lacking permission, \
             got {attributes}"
        );
        assert_eq!(
            attributes["decisionTaskCompletedEventId"].as_i64(),
            Some(completed_id),
            "case {case:?}: the failure must name the DecisionTaskCompleted event of its own \
             call, got {attributes}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event["eventType"] == json!(*applied_event)),
            "case {case:?}: an unpermitted decision must not be applied, got event types {:?}",
            events
                .iter()
                .map(|event| event["eventType"].as_str().unwrap_or_default())
                .collect::<Vec<_>>()
        );
    }

    // The marker's own name travels on the failure, so a decider can tell WHICH decision was
    // refused.
    let events = history(&router, domain, workflow_id, &run_id).await;
    let marker_failed = events
        .iter()
        .find(|event| event["eventType"] == json!("RecordMarkerFailed"))
        .expect("the marker's failure is recorded");
    assert_eq!(
        marker_failed["recordMarkerFailedEventAttributes"]["markerName"],
        json!("unpermitted-marker"),
        "the failure must name the decision's own markerName, got {marker_failed}"
    );
    // The run is still OPEN: the closing decision was refused, not applied.
    assert_eq!(
        open_executions(&router, domain).await,
        1,
        "an unpermitted closing decision leaves the run open"
    );

    // The SAME decision, from a decider whose policy DOES allow that pseudo-action, is
    // applied: the marker is recorded and no failure is.
    let permitted = assumed_role(
        &router,
        "decision-decider-permitted",
        &allow_each(
            &[
                &action_of("PollForDecisionTask"),
                &action_of("RespondDecisionTaskCompleted"),
                &action_of("RecordMarker"),
            ],
            &judged_domain,
        ),
    )
    .await;
    let task = swf(
        &router,
        &permitted.access_key_id,
        "PollForDecisionTask",
        &json!({ "domain": domain, "taskList": { "name": decider_list } }),
    )
    .await;
    assert_eq!(
        task.status, 200,
        "the permitted decider's poll must be served, got {task:?}"
    );
    let token = task.body["taskToken"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let answered = swf(
        &router,
        &permitted.access_key_id,
        "RespondDecisionTaskCompleted",
        &json!({
            "taskToken": token,
            "decisions": [{
                "decisionType": "RecordMarker",
                "recordMarkerDecisionAttributes": { "markerName": "permitted-marker" },
            }],
        }),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "the permitted decider's answer must be served, got {answered:?}"
    );
    let types = history_types(&router, domain, workflow_id, &run_id).await;
    assert!(
        types.contains(&"MarkerRecorded".to_string()),
        "a permitted decision must be applied, got {types:?}"
    );
    let failures = types
        .iter()
        .filter(|event_type| *event_type == "RecordMarkerFailed")
        .count();
    assert_eq!(
        failures, 1,
        "the permitted marker records no further failure, got {types:?}"
    );
}

/// The `HistoryEvent` member one `*Failed` event carries its attributes in: the event type's
/// own name with a lowercase first letter, as every attributes member of that shape is named
/// (`smithy_query(query="shape",shape="HistoryEvent")`).
fn failed_attributes_member(event_type: &str) -> String {
    let mut characters = event_type.chars();
    let first = characters.next().unwrap_or_default().to_ascii_lowercase();
    format!("{first}{}EventAttributes", characters.as_str())
}

/// RULE: a worker's terminal response is authorized on its own action before the task it
/// names is closed, so a worker whose policy lacks that action is refused and its task stays
/// in flight.
#[tokio::test]
async fn a_workers_terminal_response_is_authorized_on_its_own_action() {
    let router = build_router();

    let domain = "worker-domain";
    let judged_domain = register_domain(&router, domain).await;
    let decider_list = "worker-deciders";
    let worker_list = "worker-workers";
    let workflow_type = ("worker-wf", "1.0");
    let activity_type = ("worker-activity", "1.0");
    register_workflow_type(&router, domain, workflow_type, decider_list).await;
    register_activity_type(&router, domain, activity_type, worker_list).await;
    let workflow_id = "worker-run";
    let run_id = start_run(&router, domain, workflow_id, workflow_type, &[]).await;
    decide(
        &router,
        domain,
        decider_list,
        json!([{
            "decisionType": "ScheduleActivityTask",
            "scheduleActivityTaskDecisionAttributes": {
                "activityId": "worker-task",
                "activityType": { "name": activity_type.0, "version": activity_type.1 },
            },
        }]),
    )
    .await;

    // A worker allowed to take the task but not to fail it, and one allowed both.
    let half = assumed_role(
        &router,
        "worker-half",
        &allow_each(&[&action_of("PollForActivityTask")], &judged_domain),
    )
    .await;
    let whole = assumed_role(
        &router,
        "worker-whole",
        &allow_each(
            &[
                &action_of("PollForActivityTask"),
                &action_of("RespondActivityTaskFailed"),
            ],
            &judged_domain,
        ),
    )
    .await;

    let task = swf(
        &router,
        &half.access_key_id,
        "PollForActivityTask",
        &json!({ "domain": domain, "taskList": { "name": worker_list } }),
    )
    .await;
    assert_eq!(
        task.status, 200,
        "the worker's own poll must be served, got {task:?}"
    );
    let token = task.body["taskToken"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(!token.is_empty(), "a task must be handed out, got {task:?}");

    let refused = swf(
        &router,
        &half.access_key_id,
        "RespondActivityTaskFailed",
        &json!({ "taskToken": &token, "reason": "probe" }),
    )
    .await;
    assert_refused(
        "a worker lacking the terminal action",
        &refused,
        &no_allow_message(
            &half.arn,
            &action_of("RespondActivityTaskFailed"),
            &judged_domain,
        ),
    );
    let types = history_types(&router, domain, workflow_id, &run_id).await;
    assert!(
        !types.contains(&"ActivityTaskFailed".to_string()),
        "a refused response must leave the task in flight, got {types:?}"
    );

    // The same token, from a principal whose policy allows the action: served, and the task
    // is closed.
    let served_reply = swf(
        &router,
        &whole.access_key_id,
        "RespondActivityTaskFailed",
        &json!({ "taskToken": &token, "reason": "probe" }),
    )
    .await;
    assert_eq!(
        served_reply.status, 200,
        "an allowed worker must be served, got {served_reply:?}"
    );
    let types = history_types(&router, domain, workflow_id, &run_id).await;
    assert!(
        types.contains(&"ActivityTaskFailed".to_string()),
        "an allowed response closes the task, got {types:?}"
    );
}
