// SPDX-License-Identifier: CC0-1.0

//! The two CloudFront-shaped EventBridge deliveries a client observes on the emulator it
//! STARTS: a rule whose pattern filters on a member nested in `detail` hands its Amazon SQS
//! target exactly the entries that member matched, and a rule whose target names a `RoleArn`
//! starts a Step Functions execution only where that role's trust document admits this service.
//!
//! RULE: an accepted entry of `PutEvents` is matched against every enabled rule of the bus it
//! names, and a pattern member nested inside `detail` is satisfied only by an event whose
//! document holds that member at that depth with a value the pattern's list holds EXACTLY —
//! same JSON type, same text, case included — so one request carrying several entries of one
//! `Source` and `DetailType` is split between delivered and dropped by its details alone.
//! Every matched entry is then handed to each of the rule's targets under the identity that
//! target names: for a queue that is `sqs:SendMessage` of the whole envelope, admitted by the
//! queue's own resource policy, and for a state machine it is `states:StartExecution` made as
//! `Target$RoleArn` ("the Amazon Resource Name (ARN) of the IAM role to be used for this
//! target when the rule is triggered") — so a role whose trust policy does not let this
//! service assume it starts no execution at all, while a role that does starts one carrying
//! the matched envelope, which runs the machine's definition out to `SUCCEEDED`.
//!
//! Why a suite that STARTS the binary: the in-process suites over these two paths
//! ([`crate::cloudfront_state_change_detail_filter_decides_its_queue_target`], and the
//! EventBridge crate's own `state_machine_target_role_re_pointing`) assemble a router inside
//! the test process. What only the started process shows is that the SAME handovers are made by
//! the emulator a client RUNS — over TLS, with every service mounted and every request
//! signature verified — which is where a client watching a queue or an execution list actually
//! looks, and how fast it sees them. ONE start is paid for, since starting the binary costs
//! what starting the emulator costs, so both legs run against it.
//!
//! The entries of the queue leg differ along what the rule generalises over: the value at the
//! filtered member (the filtered value itself, another value, the same value in another case, a
//! longer string that merely begins with it, the member absent, and the value at a deeper
//! member only). The rows of the role leg differ along the trust the installed role carries
//! (another service alone, this service alone, this service beside another), each RE-POINTING
//! the one target of the one rule.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

/// The `Source` and the two `DetailType`s every entry below carries: a custom source of the
/// client's own, the detail type a distribution's state changes are published under, and the
/// one its management events are.
const SOURCE: &str = "sim2real.cloudfront";
const STATE_CHANGE: &str = "CloudFront Distribution State Change";
const DISTRIBUTION_EVENT: &str = "CloudFront Distribution Event (Simulated)";

/// The value the queue rule's pattern filters its nested member on, and the one the role rule's
/// pattern names.
const DEPLOYED: &str = "Deployed";
const CREATE_INVALIDATION: &str = "CreateInvalidation";

/// The rules, the queue and the state machine this suite installs on the started emulator.
const STATE_RULE: &str = "emu-started-cloudfront-state-rule";
const STATE_QUEUE: &str = "emu-started-cloudfront-state-queue";
const ROLE_RULE: &str = "emu-started-cloudfront-role-rule";
const MACHINE: &str = "emu-started-cloudfront-machine";
const EXECUTION_ROLE: &str = "emu-started-cloudfront-machine-role";
const TARGET_ID: &str = "machine-target";

/// The service principal EventBridge acts as — which a target's role has to trust and a target
/// queue's policy has to admit — the principal a state machine's own execution role is trusted
/// by, and one that is neither.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const STATES_PRINCIPAL: &str = "states.amazonaws.com";
const OTHER_PRINCIPAL: &str = "lambda.amazonaws.com";

/// The call a delivery to a state-machine target makes as the role the target names.
const START_EXECUTION_ACTION: &str = "states:StartExecution";

/// The statuses Step Functions reports for an execution that is still running and for one that
/// ran its definition out.
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";

/// A machine that terminates on its own, so a delivery that started an execution is one that
/// reaches a terminal status: a single `Pass` state that ends it.
const PASS_DEFINITION: &str = r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}"#;

/// How many messages one `ReceiveMessage` asks for, and the long-poll window each is made with,
/// as a consumer of a rule's target queue polls it: "if a message is available, the call returns
/// sooner than `WaitTimeSeconds`", so the window bounds only a look at an empty queue.
const RECEIVE_BATCH: i64 = 10;
const WAIT_TIME_SECONDS: i64 = 5;

/// How long a delivery or an execution is waited for before a case fails, and how often it is
/// looked at again. Generous: no case measures how fast the host runs, only what the handover
/// came to.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// How long a row that expects NO execution keeps looking before concluding the delivery was
/// withheld. The rows that do execute prove the same rule and target start one in a fraction of
/// it.
const WITHHELD_WINDOW: Duration = Duration::from_secs(3);

/// One entry of the single `PutEvents` request the queue leg publishes: the `detail` it carries
/// and whether the rule filtering on `detail.state` must have delivered it.
struct Entry {
    case: &'static str,
    /// What tells this entry's envelope from the others, carried in its own detail.
    marker: &'static str,
    detail: Value,
    delivered: bool,
}

fn entries() -> Vec<Entry> {
    vec![
        Entry {
            case: "the filtered value at the filtered member",
            marker: "dist-deployed",
            detail: json!({ "distributionId": "dist-deployed", "state": DEPLOYED }),
            delivered: true,
        },
        Entry {
            case: "another value of the same member",
            marker: "dist-inprogress",
            detail: json!({ "distributionId": "dist-inprogress", "state": "InProgress" }),
            delivered: false,
        },
        Entry {
            case: "the filtered value in another case",
            marker: "dist-lowercased",
            detail: json!({ "distributionId": "dist-lowercased", "state": "deployed" }),
            delivered: false,
        },
        Entry {
            case: "a longer string that merely begins with the filtered value",
            marker: "dist-prefixed",
            detail: json!({ "distributionId": "dist-prefixed", "state": "Deployed everywhere" }),
            delivered: false,
        },
        Entry {
            case: "the filtered member absent altogether",
            marker: "dist-absent",
            detail: json!({ "distributionId": "dist-absent" }),
            delivered: false,
        },
        Entry {
            case: "the filtered value at a deeper member only",
            marker: "dist-nested",
            detail: json!({
                "distributionId": "dist-nested",
                "distribution": { "state": DEPLOYED },
            }),
            delivered: false,
        },
    ]
}

/// One row of the role leg: the trust document the target's role carries, and whether the
/// matched event must start an execution under it.
struct Trust {
    case: &'static str,
    /// Names this row's role and the marker its event carries, so no two rows collide.
    name: &'static str,
    principals: &'static [&'static str],
    executes: bool,
}

fn trusts() -> Vec<Trust> {
    vec![
        Trust {
            case: "a role trusting another service alone",
            name: "emu-started-cloudfront-untrusted",
            principals: &[OTHER_PRINCIPAL],
            executes: false,
        },
        Trust {
            case: "a role trusting this service",
            name: "emu-started-cloudfront-trusted",
            principals: &[EVENTS_PRINCIPAL],
            executes: true,
        },
        Trust {
            case: "a role trusting this service beside another",
            name: "emu-started-cloudfront-trusted-pair",
            principals: &[EVENTS_PRINCIPAL, OTHER_PRINCIPAL],
            executes: true,
        },
    ]
}

/// One `X-Amz-Target` RPC call against the started emulator that must answer 200, as its parsed
/// body.
fn rpc(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: &Value,
) -> Value {
    let (status, text) = emulator.rpc(
        signing_name,
        target,
        &format!("application/x-amz-json-{json_version}"),
        body,
    );
    assert_eq!(
        status, 200,
        "case {case:?}: {target} must answer 200, got {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One EventBridge call (`awsJson1_1`) that must answer 200.
fn events(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "1.1",
        body,
    )
}

/// One Amazon SQS call (`awsJson1_0`) that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "1.0",
        body,
    )
}

/// One Step Functions call (`awsJson1_0`) that must answer 200.
fn sfn(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "states",
        &format!("AWSStepFunctions.{operation}"),
        "1.0",
        body,
    )
}

/// One `awsQuery` IAM action that must answer 200.
fn iam(emulator: &Started, case: &str, action: &str, parameters: &[(&str, &str)]) {
    let (status, text) = emulator.form_call("iam", "2010-05-08", action, parameters);
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must answer 200, got {status} {text}"
    );
}

/// A trust document admitting `principals` to the assume.
fn trust_policy(principals: &[&str]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principals },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// An identity policy allowing `action` on `resource`.
fn identity_policy(action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": action, "Resource": resource }],
    })
    .to_string()
}

/// The queue the rule delivers into, as the url a client addresses it by and the ARN Amazon SQS
/// reports for it, carrying a policy that admits `events.amazonaws.com` to send under an
/// `aws:SourceArn` scoped to the rule whose deliveries it is for.
fn given_queue(emulator: &Started, case: &str, name: &str, rule_arn: &str) -> (String, String) {
    let created = sqs(emulator, case, "CreateQueue", &json!({ "QueueName": name }));
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue reports no QueueUrl, got {created}"))
        .to_string();
    let read = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = read["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue reports no QueueArn, got {read}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeRule",
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    });
    sqs(
        emulator,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy.to_string() } }),
    );
    (url, arn)
}

/// One `ReceiveMessage` off the queue at `url`, appending the bodies it handed back to `bodies`
/// and deleting each message so a later look does not read it twice.
fn receive_into(emulator: &Started, case: &str, url: &str, bodies: &mut Vec<String>) {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": RECEIVE_BATCH,
            "WaitTimeSeconds": WAIT_TIME_SECONDS,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    for message in &messages {
        if let Some(body) = message["Body"].as_str() {
            bodies.push(body.to_string());
        }
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            );
        }
    }
}

/// Everything the queue at `url` holds: looked at again until `expected` bodies have been read
/// or [`DELIVERY_BUDGET`] has passed, and then ONCE more — so a queue holding MORE than the
/// entries its rule matched is read as such rather than cut short at the count the case owes.
fn drain(emulator: &Started, case: &str, url: &str, expected: usize) -> Vec<String> {
    let giving_up_at = Instant::now() + DELIVERY_BUDGET;
    let mut bodies = Vec::new();
    while bodies.len() < expected && Instant::now() < giving_up_at {
        receive_into(emulator, case, url, &mut bodies);
    }
    receive_into(emulator, case, url, &mut bodies);
    bodies
}

/// The `detail.distributionId` of every envelope in `bodies`, in name order, as the set of
/// entries a queue received.
fn markers(case: &str, bodies: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = bodies
        .iter()
        .map(|body| {
            let envelope: Value = serde_json::from_str(body).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered body must be an envelope, got {body:?}: {error}")
            });
            envelope["detail"]["distributionId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the envelope carries no marker, got {envelope}")
                })
                .to_string()
        })
        .collect();
    seen.sort();
    seen
}

/// Every execution of `machine`, as the pair of the `detail.marker` its input carries and the
/// status it is in.
fn executions(emulator: &Started, case: &str, machine: &str) -> Vec<(String, String)> {
    let listed = sfn(
        emulator,
        case,
        "ListExecutions",
        &json!({ "stateMachineArn": machine }),
    );
    let found = listed["executions"].as_array().cloned().unwrap_or_default();
    let mut seen = Vec::with_capacity(found.len());
    for execution in &found {
        let arn = execution["executionArn"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: a listed execution carries no ARN, got {execution}")
        });
        let described = sfn(
            emulator,
            case,
            "DescribeExecution",
            &json!({ "executionArn": arn }),
        );
        let input: Value = described["input"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let marker = input["detail"]["marker"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: an execution's input must carry the matched event, got \
                     {described}"
                )
            })
            .to_string();
        let status = described["status"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: an execution carries no status, got {described}")
            })
            .to_string();
        seen.push((marker, status));
    }
    seen
}

/// The status the execution carrying `marker` settles in, looked at again until it is terminal
/// or [`DELIVERY_BUDGET`] has passed; `None` while the machine holds no execution for it.
fn settled_status(emulator: &Started, case: &str, machine: &str, marker: &str) -> Option<String> {
    let giving_up_at = Instant::now() + DELIVERY_BUDGET;
    loop {
        let found = executions(emulator, case, machine)
            .into_iter()
            .find(|(seen, _)| seen == marker);
        match found {
            Some((_, status)) if status != RUNNING => return Some(status),
            _ if Instant::now() >= giving_up_at => return found.map(|(_, status)| status),
            _ => std::thread::sleep(LOOK_AGAIN),
        }
    }
}

/// The executions carrying `marker` the machine holds at any look inside [`WITHHELD_WINDOW`]: a
/// row that expects none keeps looking for the whole window rather than reading the list once.
fn held_inside_the_window(
    emulator: &Started,
    case: &str,
    machine: &str,
    marker: &str,
) -> Vec<(String, String)> {
    let closing_at = Instant::now() + WITHHELD_WINDOW;
    loop {
        let found: Vec<(String, String)> = executions(emulator, case, machine)
            .into_iter()
            .filter(|(seen, _)| seen == marker)
            .collect();
        if !found.is_empty() || Instant::now() >= closing_at {
            return found;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// RULE: on the emulator a client STARTS, a rule whose pattern filters on a member nested in
/// `detail` delivers exactly the entries that member matched to its queue target, and a rule
/// whose state-machine target names a `RoleArn` starts an execution only under a role whose
/// trust document lets this service assume it — one that then reaches `SUCCEEDED`.
#[test]
fn cloudfront_sourced_events_reach_the_targets_their_rules_admit_on_a_started_emulator() {
    let emulator = Started::start();
    let account = engine::emulator_account_id();

    // ---- the queue leg: one publication, split between delivered and dropped by `detail` ----
    let case = "a nested detail filter over one publication";
    let installed = events(
        &emulator,
        case,
        "PutRule",
        &json!({
            "Name": STATE_RULE,
            "State": "ENABLED",
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [STATE_CHANGE],
                "detail": { "state": [DEPLOYED] },
            })
            .to_string(),
        }),
    );
    let rule_arn = installed["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: PutRule reports no RuleArn, got {installed}"))
        .to_string();
    let (queue_url, queue_arn) = given_queue(&emulator, case, STATE_QUEUE, &rule_arn);
    let targeted = events(
        &emulator,
        case,
        "PutTargets",
        &json!({
            "Rule": STATE_RULE,
            "Targets": [{ "Id": "queue-target", "Arn": queue_arn }],
        }),
    );
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be installed, got {targeted}"
    );

    let entries = entries();
    let published = events(
        &emulator,
        case,
        "PutEvents",
        &json!({
            "Entries": entries
                .iter()
                .map(|entry| json!({
                    "Source": SOURCE,
                    "DetailType": STATE_CHANGE,
                    "Detail": entry.detail.to_string(),
                }))
                .collect::<Vec<Value>>(),
        }),
    );
    assert_eq!(
        published["FailedEntryCount"],
        json!(0),
        "case {case:?}: every entry must be accepted, got {published}"
    );
    let answered: Vec<String> = published["Entries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: PutEvents reports no Entries, got {published}"))
        .iter()
        .map(|entry| {
            entry["EventId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: an accepted entry carries no EventId, got {entry}")
                })
                .to_string()
        })
        .collect();
    assert_eq!(
        answered.len(),
        entries.len(),
        "case {case:?}: one result entry per published entry, got {published}"
    );

    let mut owed: Vec<String> = entries
        .iter()
        .filter(|entry| entry.delivered)
        .map(|entry| entry.marker.to_string())
        .collect();
    owed.sort();
    let bodies = drain(&emulator, case, &queue_url, owed.len());
    let seen = markers(case, &bodies);
    assert_eq!(
        seen, owed,
        "case {case:?}: expected the queue to hold exactly the matched entries {owed:?}, got \
         {seen:?}"
    );
    // What each delivered envelope carries: the publication's own members, under the id
    // `PutEvents` answered for that entry.
    for body in &bodies {
        let envelope: Value = serde_json::from_str(body).expect("an envelope");
        let marker = envelope["detail"]["distributionId"]
            .as_str()
            .expect("a marker");
        let index = entries
            .iter()
            .position(|entry| entry.marker == marker)
            .unwrap_or_else(|| panic!("case {case:?}: an unpublished marker {marker:?}"));
        let entry = &entries[index];
        assert_eq!(
            envelope["source"],
            json!(SOURCE),
            "case {:?}: the envelope's source must be the published one, got {envelope}",
            entry.case
        );
        assert_eq!(
            envelope["detail-type"],
            json!(STATE_CHANGE),
            "case {:?}: the envelope's detail-type must be the published one, got {envelope}",
            entry.case
        );
        assert_eq!(
            envelope["detail"], entry.detail,
            "case {:?}: the envelope's detail must be the published document, got {envelope}",
            entry.case
        );
        assert_eq!(
            envelope["id"],
            json!(answered[index]),
            "case {:?}: the envelope's id must be the EventId the publication answered, got \
             {envelope}",
            entry.case
        );
    }

    // ---- the role leg: one target, re-pointed at a role of each trust ----
    iam(
        &emulator,
        "setup",
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE),
            (
                "AssumeRolePolicyDocument",
                &trust_policy(&[STATES_PRINCIPAL]),
            ),
        ],
    );
    let created = sfn(
        &emulator,
        "setup",
        "CreateStateMachine",
        &json!({
            "name": MACHINE,
            "definition": PASS_DEFINITION,
            "roleArn": format!("arn:aws:iam::{account}:role/{EXECUTION_ROLE}"),
        }),
    );
    let machine = created["stateMachineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateStateMachine reports no ARN, got {created}"))
        .to_string();
    events(
        &emulator,
        "setup",
        "PutRule",
        &json!({
            "Name": ROLE_RULE,
            "State": "ENABLED",
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [DISTRIBUTION_EVENT],
                "detail": { "eventName": [CREATE_INVALIDATION] },
            })
            .to_string(),
        }),
    );

    let trusts = trusts();
    for row in &trusts {
        iam(
            &emulator,
            row.case,
            "CreateRole",
            &[
                ("RoleName", row.name),
                ("AssumeRolePolicyDocument", &trust_policy(row.principals)),
            ],
        );
        iam(
            &emulator,
            row.case,
            "PutRolePolicy",
            &[
                ("RoleName", row.name),
                ("PolicyName", "start-the-execution"),
                (
                    "PolicyDocument",
                    &identity_policy(START_EXECUTION_ACTION, &machine),
                ),
            ],
        );
        // The SAME target id each time, so what changed between two deliveries is the role the
        // handover is made under and nothing else.
        let targeted = events(
            &emulator,
            row.case,
            "PutTargets",
            &json!({
                "Rule": ROLE_RULE,
                "Targets": [{
                    "Id": TARGET_ID,
                    "Arn": machine,
                    "RoleArn": format!("arn:aws:iam::{account}:role/{}", row.name),
                }],
            }),
        );
        assert_eq!(
            targeted["FailedEntryCount"],
            json!(0),
            "case {:?}: installing the target is not where the role is read, got {targeted}",
            row.case
        );
        let published = events(
            &emulator,
            row.case,
            "PutEvents",
            &json!({
                "Entries": [{
                    "Source": SOURCE,
                    "DetailType": DISTRIBUTION_EVENT,
                    "Detail": json!({
                        "eventName": CREATE_INVALIDATION,
                        "marker": row.name,
                    })
                    .to_string(),
                }],
            }),
        );
        assert_eq!(
            published["FailedEntryCount"],
            json!(0),
            "case {:?}: the matching entry must be accepted, got {published}",
            row.case
        );

        if row.executes {
            let status = settled_status(&emulator, row.case, &machine, row.name);
            assert_eq!(
                status.as_deref(),
                Some(SUCCEEDED),
                "case {:?}: the matched event must start an execution carrying it which runs the \
                 definition out, got {status:?}",
                row.case
            );
        } else {
            let found = held_inside_the_window(&emulator, row.case, &machine, row.name);
            assert!(
                found.is_empty(),
                "case {:?}: a handover the target's role bars starts no execution, got {found:?}",
                row.case
            );
        }
    }

    // The whole run, read once more: the machine holds an execution for exactly the rows whose
    // role admitted the handover, each settled, and none for any other row.
    let mut settled = executions(&emulator, "every row", &machine);
    settled.sort();
    let mut expected: Vec<(String, String)> = trusts
        .iter()
        .filter(|row| row.executes)
        .map(|row| (row.name.to_string(), SUCCEEDED.to_string()))
        .collect();
    expected.sort();
    assert_eq!(
        settled, expected,
        "case \"every row\": expected the state machine to hold exactly {expected:?}, got \
         {settled:?}"
    );
}
