// SPDX-License-Identifier: CC0-1.0

//! A backup job's own `Backup Job State Change` envelope reaches the rule that scopes itself by
//! a member of the event `detail`, on the emulator a client STARTS, with NO control-plane read
//! of the job to materialise its transition — the position a client that watches only the
//! rule's queue is in.
//!
//! RULE: **AWS Backup publishes every state a backup job MOVES INTO onto the account's default
//! EventBridge bus as `source` `aws.backup` / `detail-type` `Backup Job State Change`, carrying
//! the job's own stored members as the event `detail`; EventBridge routes that envelope by its
//! CONTENT, so a rule whose `EventPattern` constrains a `detail` member receives the envelopes
//! whose detail carries the value it names and none of an otherwise identical job's whose detail
//! carries another — and the publication is owed by the CLOCK, so it happens whether or not
//! anybody ever reads the job.**
//!
//! The rows differ along what the rule generalises over: WHICH `detail` member the pattern
//! names — the vault the job wrote into by ARN, the same vault by NAME, and the protected
//! resource the job captured — each value read off that resource's own create rather than
//! spelled here. Two vaults holding two tables drive two otherwise identical jobs, so the row's
//! queue is read for the one envelope it must receive and for the leak it must not.
//!
//! What the sibling suites own and this one does not repeat:
//! `crate::backup_job_events_are_scoped_by_detail_type` owns the `source`/`detail-type` scoping
//! on a router assembled inside the test process,
//! `crate::backup_failed_job_event_on_a_started_emulator` owns the terminal `FAILED` transition
//! on a started emulator — but it POLLS `DescribeBackupJob` while it waits, and such a read
//! materialises the transition itself. What only this suite reaches is the whole chain on the
//! started binary with the queue as the ONLY thing looked at: the publication is made from a
//! task that outlives the request that armed the clock, and the routing decision is taken inside
//! `detail`.
//!
//! Sources. The envelope is in no Smithy model — AWS Backup's EventBridge notifications carry
//! `"source": "aws.backup"` with `"detail-type": "Backup Job State Change"` — so the `detail`
//! members asserted here are compared against what the resources' own creates report for them,
//! and the published state against `smithy_query(query="shape",
//! shape="com.amazonaws.backup#BackupJobState")`. That a queue target's delivery is decided by
//! the queue's own resource policy is what `PutTargets` documents ("for Lambda functions, Amazon
//! SNS topics and Amazon SQS queues, EventBridge relies on resource-based policies"), which is
//! why each queue grants `events.amazonaws.com` the send under an `aws:SourceArn` condition
//! naming its own rule.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{element, form_encode};

/// The `source` AWS Backup publishes under and the `detail-type` a backup job's transitions
/// carry.
const BACKUP_SOURCE: &str = "aws.backup";
const BACKUP_JOB_STATE_CHANGE: &str = "Backup Job State Change";

/// The service principal EventBridge delivers to a queue as, the write it makes, and the
/// condition key a grant written for it is scoped by.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";
const SOURCE_ARN_KEY: &str = "aws:SourceArn";

/// The service principal a backup role trusts, and the policy AWS publishes for that role —
/// what AWS's own instructions have a client attach to it.
const BACKUP_PRINCIPAL: &str = "backup.amazonaws.com";
const PUBLISHED_BACKUP_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup";

/// Every state a backup job may be IN, as the model's `BackupJobState` declares them, so a
/// published state is checked against the catalog rather than against the one this job takes.
const JOB_STATES: [&str; 9] = [
    "CREATED",
    "PENDING",
    "RUNNING",
    "ABORTING",
    "ABORTED",
    "COMPLETED",
    "FAILED",
    "EXPIRED",
    "PARTIAL",
];

/// The status a table has to reach before a backup of it is asked for.
const TABLE_ACTIVE: &str = "ACTIVE";

/// How long one row waits for the envelope the rule must receive, how long it keeps watching
/// for a leak once that envelope is in, and how often it looks. Each is generous: nothing here
/// measures how fast the host runs.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(120);
const QUIET_WINDOW: Duration = Duration::from_secs(3);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long one receive waits for a message to show up: the LONG POLL a consumer of such a
/// queue makes while it waits for the delivery (ten seconds, the value a client watching for
/// these envelopes polls with, and half the twenty `WaitTimeSeconds` publishes as its
/// maximum), and the short one a window that must stay quiet looks with, so that window is the
/// span it says it is rather than one poll long.
const LONG_POLL_SECONDS: i64 = 10;
/// See [`LONG_POLL_SECONDS`].
const SHORT_POLL_SECONDS: i64 = 1;

/// One signed call dialled and addressed at the emulator's own authority — the position a
/// client configured with this emulator's `endpoint_url` is in.
fn addressed(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, String) {
    emulator
        .call_at(
            &emulator.authority(),
            signing_name,
            method,
            path,
            headers,
            body,
        )
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the emulator must answer {signing_name} {method} {path}: \
                 {error}; its log:\n{}",
                emulator.log()
            )
        })
}

/// One `X-Amz-Target` RPC call that must answer 200, quoting the emulator's own log when it did
/// not.
fn rpc(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> Value {
    let (status, text) = addressed(
        emulator,
        case,
        signing_name,
        "POST",
        "/",
        &[("content-type", content_type), ("x-amz-target", target)],
        body.to_string().into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {text}; the \
         emulator's log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
}

/// One EventBridge call that must answer 200.
fn events(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One Amazon DynamoDB call that must answer 200.
fn dynamodb(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "dynamodb",
        &format!("DynamoDB_20120810.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
}

/// One IAM call over its awsQuery wire that must answer 200.
fn iam(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = "Action=".to_string();
    body.push_str(&form_encode(action));
    body.push_str("&Version=2010-05-08");
    for (key, value) in params {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, text) = addressed(
        emulator,
        case,
        "iam",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from IAM {action}, got {status} with {text}; the \
         emulator's log:\n{}",
        emulator.log()
    );
    text
}

/// One AWS Backup call over its `restJson1` wire that must answer 200.
fn backup(emulator: &Started, case: &str, method: &str, path: &str, body: Option<&Value>) -> Value {
    let (headers, payload): (&[(&str, &str)], Vec<u8>) = match body {
        Some(body) => (
            &[("content-type", "application/json")],
            body.to_string().into_bytes(),
        ),
        None => (&[], Vec::new()),
    };
    let (status, text) = addressed(emulator, case, "backup", method, path, headers, payload);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Backup {method} {path}, got {status} with \
         {text}; the emulator's log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// A string member of a JSON answer, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// Create the table `name` where Amazon DynamoDB holds it, wait until it reports itself usable,
/// and answer the ARN that service reports for it.
fn protected_table(emulator: &Started, case: &str, name: &str) -> String {
    let created = dynamodb(
        emulator,
        case,
        "CreateTable",
        &json!({
            "TableName": name,
            "AttributeDefinitions": [{ "AttributeName": "id", "AttributeType": "S" }],
            "KeySchema": [{ "AttributeName": "id", "KeyType": "HASH" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    );
    let arn = member(case, &created, "/TableDescription/TableArn");
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let described = dynamodb(
            emulator,
            case,
            "DescribeTable",
            &json!({ "TableName": name }),
        );
        let status = member(case, &described, "/Table/TableStatus");
        if status == TABLE_ACTIVE {
            return arn;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the table {name:?} never reached {TABLE_ACTIVE:?}, it reports \
             {status:?}"
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The role every job of this suite runs under: trusted by AWS Backup with the policy AWS
/// publishes for it attached, so the backup is really performed. Answers the ARN IAM reports.
fn published_backup_role(emulator: &Started, case: &str, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": BACKUP_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        emulator,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    iam(
        emulator,
        case,
        "AttachRolePolicy",
        &[("RoleName", name), ("PolicyArn", PUBLISHED_BACKUP_POLICY)],
    );
    element(&created, "Arn")
}

/// A queue whose own policy admits the write EventBridge makes for the rule `rule_arn` and no
/// other, wired as the only target of the rule `rule`. Answers the queue's url.
fn granted_queue_target(
    emulator: &Started,
    case: &str,
    name: &str,
    rule: &str,
    rule_arn: &str,
) -> String {
    let created = sqs(emulator, case, "CreateQueue", &json!({ "QueueName": name }));
    let url = member(case, &created, "/QueueUrl");
    let attributes = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    );
    let queue_arn = member(case, &attributes, "/Attributes/QueueArn");
    let mut condition = serde_json::Map::new();
    condition.insert(SOURCE_ARN_KEY.to_string(), json!(rule_arn));
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": SEND_MESSAGE_ACTION,
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": Value::Object(condition) },
        }],
    })
    .to_string();
    sqs(
        emulator,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    );
    let wired = events(
        emulator,
        case,
        "PutTargets",
        &json!({
            "Rule": rule,
            "Targets": [{ "Id": "sqs-target", "Arn": &queue_arn }],
        }),
    );
    assert_eq!(
        wired["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {wired}"
    );
    url
}

/// Every envelope waiting on the queue at `url`, deleting what it hands over so a later look
/// reads only what arrived since. The receive LONG POLLS for `wait_seconds`, as a consumer of
/// such a queue does.
fn drain(emulator: &Started, case: &str, url: &str, wait_seconds: i64) -> Vec<Value> {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": wait_seconds,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let raw = message["Body"].as_str().unwrap_or_default();
        if let Ok(envelope) = serde_json::from_str::<Value>(raw) {
            envelopes.push(envelope);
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
    envelopes
}

/// What a row knows about one of the two jobs it drives.
struct Job {
    vault: String,
    vault_arn: String,
    table_arn: String,
    job_id: String,
}

/// One row: which member of the event `detail` the rule scopes itself by.
struct Row {
    case: &'static str,
    member: &'static str,
    /// The value the pattern names, read off the TARGET job's own identity.
    value: fn(&Job) -> String,
}

const ROWS: &[Row] = &[
    Row {
        case: "scoped to one vault's ARN",
        member: "backupVaultArn",
        value: |job| job.vault_arn.clone(),
    },
    Row {
        case: "scoped to one vault's name",
        member: "backupVaultName",
        value: |job| job.vault.clone(),
    },
    Row {
        case: "scoped to one protected resource",
        member: "resourceArn",
        value: |job| job.table_arn.clone(),
    },
];

/// RULE: on the emulator a client starts, a rule scoping a member of the event `detail`
/// receives the matching job's own transition — with the queue as the only thing looked at.
#[test]
fn a_detail_scoped_rule_receives_its_jobs_envelope_on_a_started_emulator() {
    let emulator = Started::start();
    a_detail_scoped_rule_receives_its_jobs_envelope(&emulator);
}

/// The leg itself, taking the started emulator it runs against, so the whole scenario is one
/// function however it was started.
fn a_detail_scoped_rule_receives_its_jobs_envelope(emulator: &Started) {
    let role_arn = published_backup_role(emulator, "the shared role", "detail-scope-role");
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;

        // Two vaults holding two tables: the one the rule is scoped to, and the one whose
        // otherwise identical job must reach the rule's target not at all.
        let mut jobs: Vec<Job> = Vec::new();
        for which in ["target", "other"] {
            let vault = format!("detail-scope-{which}-{index}");
            let created = backup(
                emulator,
                case,
                "PUT",
                &format!("/backup-vaults/{vault}"),
                Some(&json!({})),
            );
            let vault_arn = member(case, &created, "/BackupVaultArn");
            let table_arn =
                protected_table(emulator, case, &format!("detail-scope-{which}-{index}-table"));
            jobs.push(Job {
                vault,
                vault_arn,
                table_arn,
                job_id: String::new(),
            });
        }
        let scoped = (row.value)(&jobs[0]);

        // The rule, and the queue that admits its deliveries and nothing else's.
        let rule = format!("detail-scope-rule-{index}");
        let mut scoped_detail = serde_json::Map::new();
        scoped_detail.insert(row.member.to_string(), json!([&scoped]));
        let pattern = json!({
            "source": [BACKUP_SOURCE],
            "detail-type": [BACKUP_JOB_STATE_CHANGE],
            "detail": Value::Object(scoped_detail),
        })
        .to_string();
        let put = events(
            emulator,
            case,
            "PutRule",
            &json!({ "Name": &rule, "EventPattern": pattern, "State": "ENABLED" }),
        );
        let rule_arn = member(case, &put, "/RuleArn");
        let url = granted_queue_target(
            emulator,
            case,
            &format!("detail-scope-queue-{index}"),
            &rule,
            &rule_arn,
        );

        // The other vault's job is started FIRST, so an envelope that leaked would already be
        // waiting by the time the target job's own envelope arrives. NOTHING reads either job:
        // the transitions are owed by the clock, and the queue is all this suite looks at.
        for position in [1, 0] {
            let started = backup(
                emulator,
                case,
                "PUT",
                "/backup-jobs",
                Some(&json!({
                    "BackupVaultName": &jobs[position].vault,
                    "ResourceArn": &jobs[position].table_arn,
                    "IamRoleArn": &role_arn,
                })),
            );
            jobs[position].job_id = member(case, &started, "/BackupJobId");
        }

        // What the rule's target received, looked for again until the transition the clock owes
        // has been published rather than after a fixed span.
        let mut seen: Vec<Value> = Vec::new();
        let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
        loop {
            seen.extend(drain(emulator, case, &url, LONG_POLL_SECONDS));
            if seen
                .iter()
                .any(|event| event["detail"]["backupJobId"] == json!(&jobs[0].job_id))
            {
                break;
            }
            assert!(
                Instant::now() < giving_up_at,
                "case {case:?}: the envelope of the job in the scoped vault ({:?}) must reach \
                 the rule's queue, got {seen:?}; the emulator's log:\n{}",
                jobs[0].job_id,
                emulator.log()
            );
            std::thread::sleep(LOOK_INTERVAL);
        }

        // And the other job's envelope reaches it not at all, over a window longer than the
        // span between two dispatches of one publication.
        let quiet_until = Instant::now() + QUIET_WINDOW;
        while Instant::now() < quiet_until {
            seen.extend(drain(emulator, case, &url, SHORT_POLL_SECONDS));
            std::thread::sleep(LOOK_INTERVAL);
        }
        assert!(
            !seen
                .iter()
                .any(|event| event["detail"]["backupJobId"] == json!(&jobs[1].job_id)),
            "case {case:?}: nothing of the other vault's job ({:?}) may reach this rule's \
             queue, got {seen:?}",
            jobs[1].job_id
        );

        // Every envelope that did arrive is a backup job's own transition, scoped as the
        // pattern says and carrying a state the model declares.
        for event in &seen {
            assert_eq!(
                event["source"],
                json!(BACKUP_SOURCE),
                "case {case:?}: every envelope names AWS Backup as its source, got {event}"
            );
            assert_eq!(
                event["detail-type"],
                json!(BACKUP_JOB_STATE_CHANGE),
                "case {case:?}: every envelope carries the job kind's detail-type, got {event}"
            );
            assert_eq!(
                event["detail"][row.member],
                json!(&scoped),
                "case {case:?}: every envelope carries the scoped {} value, got {event}",
                row.member
            );
            let state = event["detail"]["state"].as_str().unwrap_or_default();
            assert!(
                JOB_STATES.contains(&state),
                "case {case:?}: every published state is one the model declares, got \
                 {state:?} in {event}"
            );
        }

        // EACH state the job moved into is published ONCE, so no state reached the queue twice
        // however many transitions this job took on its way to its terminal one.
        let mut states: Vec<&str> = seen
            .iter()
            .filter_map(|event| event["detail"]["state"].as_str())
            .collect();
        states.sort_unstable();
        assert!(
            states.windows(2).all(|pair| pair[0] != pair[1]),
            "case {case:?}: a state is published once, so none may reach the queue twice, got \
             {states:?} in {seen:?}"
        );
    }
}
