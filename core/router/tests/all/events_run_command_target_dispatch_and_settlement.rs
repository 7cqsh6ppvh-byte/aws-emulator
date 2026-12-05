// SPDX-License-Identifier: CC0-1.0

//! A rule target naming a Systems Manager COMMAND document, driven end to end over the real
//! `MultiServiceRouter`: the command the delivery SENDS, what Systems Manager then reports for
//! it, and what reaches the target's dead-letter queue when the send cannot be made.
//!
//! The RULE pinned here: **a matched rule's target whose `Arn` names a Systems Manager command
//! document is delivered to by sending that document as a command — under the target's
//! `RoleArn` when it names one — with the target's `RunCommandParameters.RunCommandTargets` as
//! the command's `Targets` in the order they were declared, the target's `Input` as the
//! document's `Parameters` when that input is a mapping of a parameter's name to its values,
//! and no `InstanceIds`; the command Systems Manager holds for it is read back through that
//! service's own command history and SETTLES terminally whatever its criteria selected — to
//! `Success` with `TargetCount` 0 when they select no managed node. A delivery that cannot be
//! made is parked on the queue the target's `DeadLetterConfig` names, under EventBridge's own
//! classification of why, never the answering service's error code.**
//!
//! Sources for every asserted member: `RunCommandParameters` "contains the criteria (either
//! InstanceIds or a tag) used to specify which EC2 instances are to be sent the command" and
//! `RunCommandTarget$Key` "can be either `tag:`*tag-key* or `InstanceIds`"
//! (`smithy_query(query="shape", shape="RunCommandParameters,RunCommandTarget")` of the
//! EventBridge model); the command's own members are the Systems Manager model's
//! (`smithy_query(query="shape", shape="Command,CommandFilter")` — `Targets` `@length 0..5`,
//! `InstanceIds` `@length 0..50`, `Parameters` a map, `TargetCount` an integer defaulting to
//! 0, `CommandId` `@length 36..36`, and `CommandFilter$value` "InvokedAfter: specify a
//! timestamp to limit your results"). Every assertion reads Systems Manager's OWN report of
//! the command and Amazon SQS's own report of the dead letter — never a second copy kept here.
//!
//! The first table's rows differ along what the rule generalises over: how many criteria the
//! target declares, how many values one criterion carries, and whether the target states the
//! document's parameters at all. The second table's rows differ along WHY a delivery cannot be
//! made — a role EventBridge cannot assume, a role whose policies withhold the call, criteria
//! naming a node the Region does not hold, and a document the account does not hold — beside
//! the granted control row, whose command is sent.
//!
//! `core/router/tests/all/events_rule_systems_manager_targets.rs` is the suite for the two
//! Systems Manager resource KINDS a rule addresses (a command document beside an automation
//! definition); what this one adds is the settlement of the command that delivery sends, the
//! read path a client uses to find it, and the dead-letter path of a send that cannot be made.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::form_encode;

/// The account every generated emulator presents, whose resources the ARNs below name.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every request below is signed for.
const REGION: &str = "eu-central-1";

/// The event every rule below matches.
const SOURCE: &str = "custom.fleetops";
const DETAIL_TYPE: &str = "patch-wave";

/// The one parameter every document below declares, and the value the targets that state it
/// carry: what a client puts in a target's `Input` to state a document's parameters.
const MARKER: &str = "marker";

/// The service principal EventBridge assumes a target's role as, and the one a dead-letter
/// queue's own policy has to admit the write of.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The action a Run Command document target's delivery performs, which a role naming target
/// has to be allowed ("Actions defined by AWS Systems Manager").
const SEND_COMMAND_ACTION: &str = "ssm:SendCommand";

/// The action a trust policy admits, and the one a dead-letter queue's policy does.
const ASSUME_ROLE_ACTION: &str = "sts:AssumeRole";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The conditions EventBridge publishes on a dead letter: the step that failed, which is what a
/// dead-letter consumer triages on whichever service the target lives in. Spelled here rather
/// than imported, so a wrong value in the service would fail this suite.
const FAILED_TO_ASSUME_ROLE: &str = "FAILED_TO_ASSUME_ROLE";
const NO_PERMISSIONS: &str = "NO_PERMISSIONS";
const UNKNOWN_CONDITION: &str = "UNKNOWN";

/// The terminal status a command whose criteria selected no managed node reaches: "Success: the
/// command successfully ran on all invocations. This is a terminal state"
/// (`Command$StatusDetails`), there being no invocation that did not.
const COMMAND_SUCCESS: &str = "Success";

/// How long a poll loop looks for a condition the clock owes — the command, its settlement, a
/// dead letter — before it fails the case.
///
/// Generous on purpose, and far above the span any of them takes: the loop waits for the
/// CONDITION, looked for again until it holds, and this deadline only bounds a call that was
/// never made.
const DEADLINE: Duration = Duration::from_secs(60);

/// One look inside [`DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// EventBridge, Systems Manager, IAM and Amazon SQS over ONE engine, as
/// `core/router/src/lib.rs` mounts them: the delivery reaches Systems Manager through the
/// in-process callback, and every record this suite reads comes back through a front door.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region from.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One `X-Amz-Target` RPC call, as its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One EventBridge call that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "events", "AWSEvents", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Systems Manager call that must answer 200.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "ssm", "AmazonSSM", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Systems Manager {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Amazon SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One `awsQuery` call to IAM that must answer 200. Every role and every document in force on
/// one is created through IAM's OWN API, never written into its store.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, String)]) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("iam.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from IAM {action}, got {status} with {text}"
    );
}

/// The ARN a target names the document `name` by, in the Region every call here is signed for.
fn document_arn(name: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document/{name}")
}

/// `at` in the ISO 8601 spelling a command-history timestamp filter takes ("InvokedAfter:
/// specify a timestamp to limit your results. For example, specify `2024-07-07T00:00:00Z`",
/// `CommandFilter$value`).
fn filter_instant(at: SystemTime) -> String {
    aws_smithy_types::DateTime::from(at)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("an instant renders in the spelling the filter takes")
}

/// A command document called `name` declaring the one parameter `MARKER` of type
/// `parameter_type`, with `default` as the value it runs with when a send states none.
async fn given_command_document(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    parameter_type: &str,
    default: Value,
) {
    let content = json!({
        "schemaVersion": "2.2",
        "description": "Echo the marker the rule carried.",
        "parameters": {
            MARKER: {
                "type": parameter_type,
                "description": "(Optional) What to echo.",
                "default": default,
            },
        },
        "mainSteps": [{
            "name": "echoMarker",
            "action": "aws:runShellScript",
            "inputs": { "runCommand": [format!("echo {{{{ {MARKER} }}}}")] },
        }],
    });
    ssm(
        router,
        case,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": "Command",
            "DocumentFormat": "JSON",
            "Content": content.to_string(),
        }),
    )
    .await;
}

/// Look again until every document in `names` reports `Active`, the state a send resolves one
/// in — the move is one the clock owes a created document, so it is waited FOR rather than
/// slept through.
async fn await_active_documents(router: &MultiServiceRouter, case: &str, names: &[&str]) {
    let deadline = Instant::now() + DEADLINE;
    for name in names {
        loop {
            let read = ssm(
                router,
                case,
                "DescribeDocument",
                &json!({ "Name": *name }),
            )
            .await;
            let status = read["Document"]["Status"].as_str().unwrap_or_default();
            if status == "Active" {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected document {name} to report Active within {DEADLINE:?}, \
                 got {read}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// A role trusting `principal` whose inline policy allows `allowed` on `resource` — or that
/// states nothing at all, for `allowed` of `None`. Answers the ARN a target names it by.
async fn given_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    principal: &str,
    allowed: Option<&str>,
    resource: &str,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": [principal] },
            "Action": [ASSUME_ROLE_ACTION],
        }],
    });
    iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust.to_string()),
        ],
    )
    .await;
    if let Some(action) = allowed {
        let document = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": [action],
                "Resource": [resource],
            }],
        });
        iam(
            router,
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name.to_string()),
                ("PolicyName", "granted".to_string()),
                ("PolicyDocument", document.to_string()),
            ],
        )
        .await;
    }
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// A dead-letter queue whose own policy admits the dead-letter write, so what reaches it is
/// decided by the DELIVERY rather than by the queue ("for … Amazon SQS queues, EventBridge
/// relies on resource-based policies"). Answers its url and its ARN, read back from the queue
/// rather than built here.
async fn given_dead_letter_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn, got {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": SEND_MESSAGE_ACTION,
            "Resource": arn,
        }],
    });
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy.to_string() } }),
    )
    .await;
    (url, arn)
}

/// Install the rule `rule` with `targets` on it, and answer the rule's ARN.
async fn given_rule(
    router: &MultiServiceRouter,
    case: &str,
    rule: &str,
    targets: Value,
) -> String {
    let pattern = json!({ "source": [SOURCE], "detail-type": [DETAIL_TYPE] }).to_string();
    let put = events(
        router,
        case,
        "PutRule",
        &json!({ "Name": rule, "State": "ENABLED", "EventPattern": pattern }),
    )
    .await;
    let attached = events(
        router,
        case,
        "PutTargets",
        &json!({ "Rule": rule, "Targets": targets }),
    )
    .await;
    assert_eq!(
        attached["FailedEntryCount"].as_i64(),
        Some(0),
        "case {case:?}: every target must be attached, got {attached}"
    );
    put["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the rule's ARN, got {put}"))
        .to_string()
}

/// Publish ONE event the rules here match, carrying `wave` as its detail.
async fn publish(router: &MultiServiceRouter, case: &str, wave: u32) {
    let published = events(
        router,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "wave": wave }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        published["FailedEntryCount"].as_i64(),
        Some(0),
        "case {case:?}: the event must be published, got {published}"
    );
}

/// The commands the Region holds that were invoked after `since`, read the way a client finds
/// what a rule sent — `ListCommands(Filters=[{key: InvokedAfter, value: <ts>}])`.
async fn commands_invoked_after(
    router: &MultiServiceRouter,
    case: &str,
    since: &str,
) -> Vec<Value> {
    let listed = ssm(
        router,
        case,
        "ListCommands",
        &json!({ "Filters": [{ "key": "InvokedAfter", "value": since }] }),
    )
    .await;
    listed["Commands"].as_array().cloned().unwrap_or_default()
}

/// Look again until the history holds `wanted` commands invoked after `since` and every one of
/// them has SETTLED, and answer them keyed by the document each names.
///
/// A command's settlement is a move the CLOCK owes it, so the loop waits for the status rather
/// than for a span.
async fn settled_commands(
    router: &MultiServiceRouter,
    case: &str,
    since: &str,
    wanted: usize,
) -> BTreeMap<String, Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = commands_invoked_after(router, case, since).await;
        let settled = held.len() >= wanted
            && held
                .iter()
                .all(|command| command["Status"].as_str() == Some(COMMAND_SUCCESS));
        if settled {
            return held
                .into_iter()
                .map(|command| {
                    let document = command["DocumentName"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: a command names its document: {command}")
                        })
                        .to_string();
                    (document, command)
                })
                .collect();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} settled command(s) sent by the rule within \
             {DEADLINE:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Whether `value` is one UUID: the form a command id carries, which the model fixes the length
/// of (`Command$CommandId`, `@length(min: 36, max: 36)`).
fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8usize, 4, 4, 4, 12])
            .all(|(group, width)| {
                group.len() == width && group.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
}

/// One row of the dispatch table: the document the target names, the criteria its
/// `RunCommandParameters` declares, the `Input` it is delivered with (`None` for a target that
/// takes the event as published), and the `Parameters` the command must then report.
struct DispatchRow {
    case: &'static str,
    document: &'static str,
    parameter_type: &'static str,
    criteria: Value,
    input: Option<Value>,
    parameters: Option<Value>,
}

/// RULE: every target naming a command document SENDS that command with the criteria it
/// declared, the parameters it was delivered and no named node, and the command settles to
/// `Success` with `TargetCount` 0 because its criteria select no managed node.
///
/// The rows differ along how many criteria the target declares, how many values one criterion
/// carries, and whether the target states the document's parameters at all. All four targets
/// hang off ONE rule and one published event, so the commands are sent by one firing and
/// settle together.
#[tokio::test]
async fn a_run_command_target_sends_what_it_declared_and_the_command_settles() {
    let case = "the run-command targets of one rule";
    let rows: [DispatchRow; 4] = [
        DispatchRow {
            // The recorded shape: one tag selector carrying one value, and an input that
            // states the document's one parameter.
            case: "one tag criterion with one value",
            document: "Fleet-Note-One",
            parameter_type: "String",
            criteria: json!([{ "Key": "tag:Fleet", "Values": ["web"] }]),
            input: Some(json!({ MARKER: ["m-one"] })),
            parameters: Some(json!({ MARKER: ["m-one"] })),
        },
        DispatchRow {
            // One criterion carrying SEVERAL values, whose parameter takes several too: "if
            // Key is tag:tag-key, Values is a list of tag values" (`RunCommandTarget$Values`).
            case: "one tag criterion with several values",
            document: "Fleet-Note-Many",
            parameter_type: "StringList",
            criteria: json!([{ "Key": "tag:Fleet", "Values": ["web", "api", "batch"] }]),
            input: Some(json!({ MARKER: ["m-two", "m-three"] })),
            parameters: Some(json!({ MARKER: ["m-two", "m-three"] })),
        },
        DispatchRow {
            // Three criteria, which `RunCommandTargets` admits (`@length(min: 1, max: 5)`):
            // every one of them reaches the command, in the order the target declared them.
            case: "several tag criteria",
            document: "Fleet-Note-Narrowed",
            parameter_type: "String",
            criteria: json!([
                { "Key": "tag:Fleet", "Values": ["web"] },
                { "Key": "tag:Stage", "Values": ["prod"] },
                { "Key": "tag:Wave", "Values": ["1"] },
            ]),
            input: Some(json!({ MARKER: ["m-four"] })),
            parameters: Some(json!({ MARKER: ["m-four"] })),
        },
        DispatchRow {
            // A target that reshapes nothing states no parameter: the event envelope is an
            // event rather than a parameter document, so the command runs the document with
            // the defaults the document itself declares and reports no parameter value.
            case: "a target that states no parameters",
            document: "Fleet-Note-Default",
            parameter_type: "String",
            criteria: json!([{ "Key": "tag:Fleet", "Values": ["web"] }]),
            input: None,
            parameters: None,
        },
    ];

    let router = build_router();
    for row in &rows {
        given_command_document(
            &router,
            row.case,
            row.document,
            row.parameter_type,
            json!("unset"),
        )
        .await;
    }
    let names: Vec<&str> = rows.iter().map(|row| row.document).collect();
    await_active_documents(&router, case, &names).await;

    let targets: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(position, row)| {
            let mut target = json!({
                "Id": format!("run-command-{position}"),
                "Arn": document_arn(row.document),
                "RunCommandParameters": { "RunCommandTargets": row.criteria.clone() },
            });
            if let Some(input) = row.input.as_ref() {
                target["Input"] = json!(input.to_string());
            }
            target
        })
        .collect();
    given_rule(&router, case, "on-patch-wave", json!(targets)).await;

    // The window the read below is scoped to opens before the event is published, so every
    // command the firing sends falls inside it.
    let since = filter_instant(SystemTime::now() - Duration::from_secs(300));
    publish(&router, case, 1).await;

    let sent = settled_commands(&router, case, &since, rows.len()).await;
    assert_eq!(
        sent.len(),
        rows.len(),
        "case {case:?}: expected one command per run-command target, got {sent:?}"
    );

    let mut ids: Vec<String> = Vec::with_capacity(rows.len());
    for row in &rows {
        let arn = document_arn(row.document);
        let command = sent.get(&arn).unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a command naming the document the target's ARN does \
                 ({arn}), got {sent:?}",
                row.case
            )
        });
        assert_eq!(
            command["Targets"],
            row.criteria,
            "case {:?}: expected the criteria the target declared, in that order, got {command}",
            row.case
        );
        assert_eq!(
            command["InstanceIds"],
            json!([]),
            "case {:?}: a target that describes its nodes names none, got {command}",
            row.case
        );
        match row.parameters.as_ref() {
            Some(expected) => assert_eq!(
                &command["Parameters"], expected,
                "case {:?}: expected the parameters the target was delivered, got {command}",
                row.case
            ),
            None => assert!(
                command["Parameters"].is_null(),
                "case {:?}: expected no parameter value reported at all, got {command}",
                row.case
            ),
        }
        assert_eq!(
            command["TargetCount"].as_i64(),
            Some(0),
            "case {:?}: criteria that select no managed node count no target, got {command}",
            row.case
        );
        assert_eq!(
            command["CompletedCount"].as_i64(),
            Some(0),
            "case {:?}: a command with no invocation completes none, got {command}",
            row.case
        );
        assert_eq!(
            command["ErrorCount"].as_i64(),
            Some(0),
            "case {:?}: a command with no invocation errors on none, got {command}",
            row.case
        );
        let id = command["CommandId"].as_str().unwrap_or_default();
        assert!(
            is_uuid(id),
            "case {:?}: expected a UUID command id, got {id:?} in {command}",
            row.case
        );
        ids.push(id.to_string());
    }
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        ids.len(),
        "case {case:?}: every command carries its own id, got {ids:?}"
    );

    // The same filter key bounds the read from the other side: an instant AFTER the commands
    // were requested selects none of them, which is what makes the window a window.
    let ahead = filter_instant(SystemTime::now() + Duration::from_secs(3600));
    let later = commands_invoked_after(&router, case, &ahead).await;
    assert!(
        later.is_empty(),
        "case {case:?}: a window opening after the send holds none of its commands, got \
         {later:?}"
    );
}

/// One row of the dead-letter table: why this target's delivery can or cannot be made, and the
/// condition EventBridge is then to report for it.
struct RefusalRow {
    case: &'static str,
    /// The document the target names; `None` for a target naming one the account does not hold.
    document: Option<&'static str>,
    /// The criteria the target declares.
    criteria: Value,
    /// The role the target names: its name, the principal it trusts, and the action its
    /// policies allow (`None` for a role whose policies state nothing).
    role: Option<(&'static str, &'static str, Option<&'static str>)>,
    /// The condition the dead letter must carry, or `None` for the row whose delivery is made.
    condition: Option<&'static str>,
}

/// The document a target naming one the account does not hold points at.
const ABSENT_DOCUMENT: &str = "Fleet-Note-Absent";

/// The `Input` every target of the table below is delivered with, which is what the document's
/// parameters would have been and what a dead letter therefore parks.
fn delivered_input() -> Value {
    json!({ MARKER: ["m-dlq"] })
}

/// RULE: a run-command delivery that cannot be made is PARKED on the queue the target's
/// `DeadLetterConfig` names, carrying the rule and target it failed for and EventBridge's own
/// classification of why — and no command is recorded for it; a delivery the target's role
/// admits is made, and nothing of it is dead-lettered.
///
/// The rows differ along WHY the delivery cannot be made: the role cannot be assumed, the role's
/// policies withhold the call, the criteria name a managed node the Region does not hold, and the
/// target names a document the account does not hold. All five targets hang off ONE rule and
/// share one dead-letter queue, so each dead letter is attributed by the target it failed for.
#[tokio::test]
async fn a_run_command_delivery_that_cannot_be_made_is_dead_lettered() {
    let case = "the dead-letter path of a run-command target";
    let tag_criteria = json!([{ "Key": "tag:Fleet", "Values": ["web"] }]);
    let rows: [RefusalRow; 5] = [
        RefusalRow {
            // The control: a role EventBridge can assume whose policy allows the send on the
            // document the target names. Its command IS sent, so the rows below fail for their
            // own stated reason rather than because nothing was ever dispatched.
            case: "a role trusting EventBridge that allows the send",
            document: Some("Fleet-Note-Granted"),
            criteria: tag_criteria.clone(),
            role: Some(("events-send-command", EVENTS_PRINCIPAL, Some(SEND_COMMAND_ACTION))),
            condition: None,
        },
        RefusalRow {
            case: "a role whose policies withhold the send",
            document: Some("Fleet-Note-Withheld"),
            criteria: tag_criteria.clone(),
            role: Some(("events-withheld", EVENTS_PRINCIPAL, Some("ssm:StartAutomationExecution"))),
            condition: Some(NO_PERMISSIONS),
        },
        RefusalRow {
            case: "a role EventBridge cannot assume",
            document: Some("Fleet-Note-Untrusted"),
            criteria: tag_criteria.clone(),
            role: Some(("ssm-only-trust", "ssm.amazonaws.com", Some(SEND_COMMAND_ACTION))),
            condition: Some(FAILED_TO_ASSUME_ROLE),
        },
        RefusalRow {
            // "If Key is InstanceIds, Values is a list of Amazon EC2 instance IDs"
            // (`RunCommandTarget$Values`): an id this Region holds no node for is an identity
            // the send refuses, not criteria that select nothing.
            case: "criteria naming a node this Region does not hold",
            document: Some("Fleet-Note-Named-Node"),
            criteria: json!([{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }]),
            role: None,
            condition: Some(UNKNOWN_CONDITION),
        },
        RefusalRow {
            case: "a target naming a document this account does not hold",
            document: None,
            criteria: tag_criteria,
            role: None,
            condition: Some(UNKNOWN_CONDITION),
        },
    ];

    let router = build_router();
    let documents: Vec<&str> = rows.iter().filter_map(|row| row.document).collect();
    for document in &documents {
        given_command_document(&router, case, document, "String", json!("unset")).await;
    }
    await_active_documents(&router, case, &documents).await;
    let (queue_url, queue_arn) = given_dead_letter_queue(&router, case, "run-command-dlq").await;

    let mut targets: Vec<Value> = Vec::with_capacity(rows.len());
    for (position, row) in rows.iter().enumerate() {
        let arn = document_arn(row.document.unwrap_or(ABSENT_DOCUMENT));
        let mut target = json!({
            "Id": format!("refusal-{position}"),
            "Arn": arn.clone(),
            "Input": delivered_input().to_string(),
            "RunCommandParameters": { "RunCommandTargets": row.criteria.clone() },
            "DeadLetterConfig": { "Arn": queue_arn.clone() },
            // Nothing is retried here: what each row is about is the CONDITION the one
            // attempt ends in ("MaximumRetryAttempts", `RetryPolicy`).
            "RetryPolicy": { "MaximumRetryAttempts": 0 },
        });
        if let Some((name, principal, allowed)) = row.role {
            let role = given_role(&router, row.case, name, principal, allowed, &arn).await;
            target["RoleArn"] = json!(role);
        }
        targets.push(target);
    }
    let rule_arn = given_rule(&router, case, "on-patch-wave-dlq", json!(targets)).await;

    let since = filter_instant(SystemTime::now() - Duration::from_secs(300));
    publish(&router, case, 2).await;

    // The granted row's command is the only one sent, and it settles like any other command
    // whose criteria select no node.
    let sent = settled_commands(&router, case, &since, 1).await;
    let granted = document_arn(rows[0].document.expect("the control row names a document"));
    assert_eq!(
        sent.keys().cloned().collect::<Vec<String>>(),
        vec![granted.clone()],
        "case {case:?}: exactly the granted target's command is sent, got {sent:?}"
    );
    assert_eq!(
        sent[&granted]["TargetCount"].as_i64(),
        Some(0),
        "case {case:?}: the granted command's criteria select no node, got {:?}",
        sent[&granted]
    );

    // Every other row is parked, attributed to the target it failed for.
    let refused = rows.iter().filter(|row| row.condition.is_some()).count();
    let parked = dead_letters(&router, case, &queue_url, refused).await;
    assert_eq!(
        parked.len(),
        refused,
        "case {case:?}: expected one dead letter per refused target, got {parked:?}"
    );
    for (position, row) in rows.iter().enumerate() {
        let arn = document_arn(row.document.unwrap_or(ABSENT_DOCUMENT));
        let Some(condition) = row.condition else {
            assert!(
                !parked.contains_key(&arn),
                "case {:?}: a delivery that was made is not dead-lettered, got {parked:?}",
                row.case
            );
            continue;
        };
        let letter = parked.get(&arn).unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a dead letter attributed to target {position} ({arn}), got \
                 {parked:?}",
                row.case
            )
        });
        assert_eq!(
            attribute(letter, "ERROR_CODE").as_deref(),
            Some(condition),
            "case {:?}: expected EventBridge's own condition for the refusal, got {letter}",
            row.case
        );
        assert_eq!(
            attribute(letter, "RULE_ARN").as_deref(),
            Some(rule_arn.as_str()),
            "case {:?}: a dead letter names the rule it failed for, got {letter}",
            row.case
        );
        let message = attribute(letter, "ERROR_MESSAGE").unwrap_or_default();
        assert!(
            !message.is_empty(),
            "case {:?}: a dead letter carries the sentence for the refusal, got {letter}",
            row.case
        );
        if condition == NO_PERMISSIONS {
            assert!(
                message.contains(SEND_COMMAND_ACTION) && message.contains(&arn),
                "case {:?}: expected the withheld call and the resource it was on in \
                 {message:?}",
                row.case
            );
        }
        // What is parked is the undelivered PAYLOAD, not a report about it: the dead letter's
        // body is exactly the bytes that target was to be handed, which for a target carrying
        // an `Input` is that input ("valid JSON text passed to the target. In this case,
        // nothing from the event itself is passed to the target").
        let body = letter["Body"].as_str().unwrap_or_default();
        assert_eq!(
            serde_json::from_str::<Value>(body).ok(),
            Some(delivered_input()),
            "case {:?}: expected the bytes the target was to be handed as the dead letter's \
             body, got {body:?}",
            row.case
        );
    }
}

/// One message attribute of a dead letter, as Amazon SQS reports it.
fn attribute(letter: &Value, name: &str) -> Option<String> {
    letter["MessageAttributes"][name]["StringValue"]
        .as_str()
        .map(str::to_string)
}

/// Look again until `wanted` dead letters are on the queue at `url`, and answer them keyed by
/// the target ARN each is attributed to.
///
/// The queue is read at least twice however small `wanted` is, so a message that must NOT be
/// there is read for rather than assumed absent.
async fn dead_letters(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: usize,
) -> BTreeMap<String, Value> {
    let deadline = Instant::now() + DEADLINE;
    let mut held: BTreeMap<String, Value> = BTreeMap::new();
    loop {
        for letter in receive(router, case, url).await {
            let target = attribute(&letter, "TARGET_ARN").unwrap_or_else(|| {
                panic!("case {case:?}: a dead letter names the target it failed for: {letter}")
            });
            held.insert(target, letter);
        }
        if held.len() >= wanted || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    for letter in receive(router, case, url).await {
        let target = attribute(&letter, "TARGET_ARN").unwrap_or_else(|| {
            panic!("case {case:?}: a dead letter names the target it failed for: {letter}")
        });
        held.insert(target, letter);
    }
    held
}

/// Every message waiting on the queue at `url`, with its attributes.
async fn receive(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let answer = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "MessageAttributeNames": ["All"],
        }),
    )
    .await;
    answer["Messages"].as_array().cloned().unwrap_or_default()
}
