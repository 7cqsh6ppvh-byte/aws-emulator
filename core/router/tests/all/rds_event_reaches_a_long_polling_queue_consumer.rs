// SPDX-License-Identifier: CC0-1.0

//! The Amazon RDS -> EventBridge -> Amazon SQS chain as a LONG-POLLING consumer of the
//! targeted queue sees it.
//!
//! RULE: a message EventBridge hands to an SQS queue target reaches a consumer that is
//! already waiting on that queue as soon as it is sent — `WaitTimeSeconds` bounds how long a
//! receive WAITS for a message to arrive, never how long an arriving message takes to be
//! handed over — so a client long-polling the queue of a rule whose `EventPattern` agrees
//! with a published DB-instance change receives that change's envelope, and a long poll of
//! the queue of a rule whose pattern differs in one field hands over nothing and runs its
//! wait out.
//!
//! [`crate::rds_reboot_event_near_miss_rules`] pins the ROUTING of this publication over the
//! table of fields a near-miss rule can differ in, with short-poll reads, and
//! [`crate::rds_reboot_event_near_miss_on_a_started_emulator`] drives the same scenario
//! against the started binary. This suite pins the HAND-OVER to a consumer that is ALREADY
//! PARKED: the restart is published by a clock of the Amazon RDS control plane after the
//! reboot has been answered, so a receive that was waiting when the publication was made is
//! the only reader that can show the arrival wakes it rather than the consumer having to wait
//! its whole `WaitTimeSeconds` out and read again. It also pins that WHICH rule of a bus
//! matches an event is decided by the patterns alone and not by the order the bus stores its
//! rules in — the agreeing rule here is the LAST of the four by name — and it orders the DB
//! instance the way a client does, with a master user and automated backups off.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on an explicitly sized thread.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call below is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The account id every generated emulator presents, which the ARNs a pattern pins carry.
const ACCOUNT: &str = "000000000000";

/// The `source` and `detail-type` Amazon RDS publishes a DB instance change under, and the
/// detail-type of another RDS source type a near-miss row pins instead. Spelled out here
/// rather than imported from the service crate, so a wrong constant in the implementation
/// cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.rds";
const DB_INSTANCE_EVENT: &str = "RDS DB Instance Event";
const DB_SNAPSHOT_EVENT: &str = "RDS DB Snapshot Event";

/// `detail.EventID` of the change a reboot records, and of another change of the same source
/// type (the stop of a DB instance) a near-miss row pins instead.
///
/// Source: the per-source-type tables of "Amazon RDS event categories and event messages"
/// (Amazon RDS User Guide) — the DB instance rows whose messages are `DB instance restarted`
/// and `DB instance stopped`.
const RESTART_EVENT_ID: &str = "RDS-EVENT-0006";
const STOP_EVENT_ID: &str = "RDS-EVENT-0087";

/// The bus an Amazon Web Services service's own events go to.
const DEFAULT_BUS: &str = "default";

/// The service principal EventBridge delivers to an SQS target as, which is what the queue's
/// resource policy admits.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The DB instance the scenario provisions and reboots, and an identifier the account holds
/// no DB instance for, so a row can pin an ARN that resolves to nothing.
const INSTANCE: &str = "emu-long-poll-db";
const ABSENT_INSTANCE: &str = "emu-long-poll-absent";

/// What the scenario orders, as a client orders it.
const ENGINE: &str = "postgres";
const INSTANCE_CLASS: &str = "db.t4g.micro";
const ALLOCATED_STORAGE: &str = "20";
const MASTER_USERNAME: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-long-poll-secret-1";

/// How long a consumer asks to wait for a message that IS expected: the receive returns as
/// soon as the message arrives, so this is only the ceiling under which it must do so.
const LONG_POLL_SECONDS: i64 = 20;

/// How long a consumer waits on a queue nothing was delivered to. One publication is decided
/// against every rule of its bus at once, so by the time the agreeing rule's queue has handed
/// its envelope over, every other rule has already been decided against that same event —
/// this wait therefore proves the long poll ends with nothing to hand over, and no amount of
/// further waiting could change the verdict.
const EMPTY_POLL_SECONDS: i64 = 1;

/// How long any one condition is waited for, and how often it is looked at. Generous next to
/// the spans this emulator's own transitions and in-process deliveries take.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What one call answered.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    /// Assert the call was served, and hand back its body.
    fn served(self, case: &str) -> String {
        assert_eq!(
            self.status, 200,
            "case {case:?}: the call must be served, got HTTP {} with {}",
            self.status, self.body
        );
        self.body
    }

    /// Assert the call was served and read its body as JSON.
    fn json(self, case: &str) -> Value {
        let body = self.served(case);
        serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("case {case:?}: {body} must be JSON: {error}"))
    }
}

/// The whole emulator over one engine, and the runtime every call is driven on.
struct Emulator {
    router: MultiServiceRouter,
    runtime: tokio::runtime::Runtime,
}

impl Emulator {
    /// The whole emulator, assembled over one engine.
    fn build() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let router = build_router(engine);
        // `enable_all`, which is what the emulator's own boot path builds: a DB instance
        // create opens the instance's engine listener through the core, and the clock that
        // publishes a reboot's event needs the runtime's timer.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a current-thread runtime");
        Self { router, runtime }
    }

    /// One call of `method` to the service `signing_name` at `path`, with `body`.
    fn dispatch(
        &self,
        signing_name: &str,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: String,
    ) -> Answer {
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        let mut builder = ::http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        // No signature is verified on this router; what the credential scope carries is the
        // Region and the service a handler reads off the request.
        let request = builder
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
                     SignedHeaders=host, Signature=not-verified"
                ),
            )
            .body(Bytes::from(body))
            .expect("a well-formed request");
        let response = self.runtime.block_on(self.router.dispatch(request));
        let (parts, body) = response.into_parts();
        Answer {
            status: parts.status.as_u16(),
            body: String::from_utf8_lossy(&body).to_string(),
        }
    }

    /// One Amazon RDS call over its awsQuery wire, which must be served.
    fn rds(&self, action: &str, params: &[(&str, String)]) -> String {
        let mut body = format!("Action={action}&Version=2014-10-31");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        self.dispatch(
            "rds",
            "POST",
            "/",
            &[("content-type", "application/x-www-form-urlencoded")],
            body,
        )
        .served(action)
    }

    /// One `X-Amz-Target` RPC call.
    fn rpc(
        &self,
        signing_name: &str,
        target_prefix: &str,
        json_version: &str,
        operation: &str,
        body: &Value,
    ) -> Value {
        self.dispatch(
            signing_name,
            "POST",
            "/",
            &[
                (
                    "content-type",
                    &format!("application/x-amz-json-{json_version}"),
                ),
                ("x-amz-target", &format!("{target_prefix}.{operation}")),
            ],
            body.to_string(),
        )
        .json(operation)
    }

    /// One EventBridge call.
    fn events(&self, operation: &str, body: &Value) -> Value {
        self.rpc("events", "AWSEvents", "1.1", operation, body)
    }

    /// One Amazon SQS call.
    fn sqs(&self, operation: &str, body: &Value) -> Value {
        self.rpc("sqs", "AmazonSQS", "1.0", operation, body)
    }

    /// One gap of a poll loop, awaited INSIDE the runtime so the timer has its driver.
    fn pause(&self) {
        self.runtime
            .block_on(async { tokio::time::sleep(POLL_INTERVAL).await });
    }
}

/// `[(name, value.to_string()), ..]` — the parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// A string member of a JSON answer, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// The ARN Amazon RDS gives the DB instance `identifier` of this account and Region.
fn instance_arn(identifier: &str) -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{identifier}")
}

/// The pattern that agrees with the restart of the instance at `arn` in every field it pins.
fn agreeing_pattern(arn: &str) -> Value {
    json!({
        "source": [EVENT_SOURCE],
        "detail-type": [DB_INSTANCE_EVENT],
        "detail": { "EventID": [RESTART_EVENT_ID], "SourceArn": [arn] },
    })
}

/// One rule whose pattern is the agreeing one with a single field changed.
struct NearMiss {
    /// What this row changes, for the assertion messages.
    case: &'static str,
    /// The name of this row's rule and of the queue it targets. Every one of them sorts
    /// BEFORE the agreeing rule's name, so the rule that matches is the last the bus holds.
    slug: &'static str,
    /// The pattern itself, over the rebooted instance's own ARN.
    pattern: fn(&str) -> Value,
}

/// The table: one row per field of the agreeing pattern, each differing in that field alone.
const NEAR_MISSES: &[NearMiss] = &[
    NearMiss {
        case: "another event identifier of the same source type",
        slug: "aa-long-poll-event-id",
        pattern: |arn| {
            json!({
                "source": [EVENT_SOURCE],
                "detail-type": [DB_INSTANCE_EVENT],
                "detail": { "EventID": [STOP_EVENT_ID], "SourceArn": [arn] },
            })
        },
    },
    NearMiss {
        case: "the source ARN of an instance the account holds no record of",
        slug: "ab-long-poll-source-arn",
        pattern: |_| agreeing_pattern(&instance_arn(ABSENT_INSTANCE)),
    },
    NearMiss {
        case: "the detail-type of another RDS source type",
        slug: "ac-long-poll-detail-type",
        pattern: |arn| {
            json!({
                "source": [EVENT_SOURCE],
                "detail-type": [DB_SNAPSHOT_EVENT],
                "detail": { "EventID": [RESTART_EVENT_ID], "SourceArn": [arn] },
            })
        },
    },
];

/// The name of the rule whose pattern agrees: the LAST of this bus's four rules by name.
const AGREEING_RULE: &str = "zz-long-poll-agreeing";

/// Put the ENABLED rule `name` on the default bus with `pattern`; answers its ARN.
fn put_rule(emulator: &Emulator, name: &str, pattern: &Value) -> String {
    let put = emulator.events(
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": DEFAULT_BUS,
            "EventPattern": pattern.to_string(),
            "State": "ENABLED",
        }),
    );
    member(name, &put, "/RuleArn")
}

/// The queue `name`, admitting EventBridge's send on behalf of the rule `rule_arn` and
/// targeted by it; answers its URL.
fn queue_for_rule(emulator: &Emulator, name: &str, rule_arn: &str) -> String {
    let created = emulator.sqs("CreateQueue", &json!({ "QueueName": name }));
    let url = member(name, &created, "/QueueUrl");
    let attributes = emulator.sqs(
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    );
    let queue_arn = member(name, &attributes, "/Attributes/QueueArn");
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    });
    emulator.sqs(
        "SetQueueAttributes",
        &json!({
            "QueueUrl": &url,
            "Attributes": { "Policy": document.to_string() },
        }),
    );
    let targeted = emulator.events(
        "PutTargets",
        &json!({
            "Rule": name,
            "EventBusName": DEFAULT_BUS,
            "Targets": [{ "Id": "the-queue", "Arn": queue_arn }],
        }),
    );
    assert_eq!(
        targeted["FailedEntryCount"].as_i64(),
        Some(0),
        "case {name:?}: the queue target must be accepted, got {targeted}"
    );
    url
}

/// One LONG-POLLING read of the queue at `url`, waiting up to `wait` seconds for a message
/// and taking nothing out of the queue permanently: the envelopes it handed over.
fn long_poll(emulator: &Emulator, url: &str, wait: i64) -> Vec<Value> {
    let received = emulator.sqs(
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": wait,
        }),
    );
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            let raw = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str::<Value>(raw).unwrap_or(Value::Null)
        })
        .collect()
}

/// Long-poll the queue at `url` until it hands over an envelope, or [`DEADLINE`] passes.
fn await_envelope(emulator: &Emulator, case: &str, url: &str) -> Value {
    let started = Instant::now();
    loop {
        if let Some(envelope) = long_poll(emulator, url, LONG_POLL_SECONDS)
            .into_iter()
            .next()
        {
            return envelope;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {case:?}: expected the rule's queue to hand over the published change to a \
             waiting consumer, got nothing"
        );
    }
}

/// Poll `DescribeDBInstances` until the instance reports `status`, or [`DEADLINE`] passes.
fn wait_for_status(emulator: &Emulator, case: &str, identifier: &str, status: &str) {
    let started = Instant::now();
    let mut seen = String::new();
    while started.elapsed() < DEADLINE {
        let described = emulator.rds(
            "DescribeDBInstances",
            &params!["DBInstanceIdentifier" => identifier],
        );
        seen = element(&described, "DBInstanceStatus");
        if seen == status {
            return;
        }
        emulator.pause();
    }
    panic!("case {case:?}: expected the instance to report {status:?}, last saw {seen:?}");
}

/// RULE: a published DB-instance change is handed to a consumer already long-polling the
/// queue of the rule whose pattern agrees with it, a long poll of a near-miss rule's queue
/// hands over nothing, and a near-miss rule rewritten to the agreeing pattern is handed the
/// next publication.
#[test]
fn a_published_db_instance_change_reaches_a_waiting_queue_consumer() {
    std::thread::Builder::new()
        .name("rds-long-poll-delivery".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(scenario)
        .expect("the scenario thread starts")
        .join()
        .unwrap_or_else(|_| panic!("the long-polling delivery scenario fails"));
}

fn scenario() {
    let emulator = Emulator::build();

    // ---- the DB instance, ordered the way a client orders one ----
    let created = emulator.rds(
        "CreateDBInstance",
        &params![
            "DBInstanceIdentifier" => INSTANCE,
            "Engine" => ENGINE,
            "DBInstanceClass" => INSTANCE_CLASS,
            "AllocatedStorage" => ALLOCATED_STORAGE,
            "MasterUsername" => MASTER_USERNAME,
            "MasterUserPassword" => MASTER_PASSWORD,
            "BackupRetentionPeriod" => "0",
            "MultiAZ" => "false",
        ],
    );
    let arn = element(&created, "DBInstanceArn");
    assert_eq!(
        arn,
        instance_arn(INSTANCE),
        "the instance's ARN is the one a client writes its rule patterns over"
    );
    wait_for_status(&emulator, "the created instance", INSTANCE, "available");

    // ---- the four rules, each with its own queue; the agreeing one is stored LAST ----
    let near: Vec<(&NearMiss, String)> = NEAR_MISSES
        .iter()
        .map(|row| {
            let rule = put_rule(&emulator, row.slug, &(row.pattern)(&arn));
            let url = queue_for_rule(&emulator, row.slug, &rule);
            (row, url)
        })
        .collect();
    let agreeing_rule = put_rule(&emulator, AGREEING_RULE, &agreeing_pattern(&arn));
    let agreeing_queue = queue_for_rule(&emulator, AGREEING_RULE, &agreeing_rule);

    // ---- the reboot, whose restart is recorded and published after it was answered ----
    emulator.rds(
        "RebootDBInstance",
        &params!["DBInstanceIdentifier" => INSTANCE],
    );

    // The consumer parks on the agreeing rule's queue BEFORE the publication is made — the
    // reboot was answered while the restart was still to come — so what it receives, it
    // receives because the arrival woke it.
    let delivered = await_envelope(&emulator, "the agreeing pattern", &agreeing_queue);
    let first_date = assert_restart_of("the agreeing pattern", &delivered, &arn);

    for (row, url) in &near {
        let held = long_poll(&emulator, url, EMPTY_POLL_SECONDS);
        assert!(
            held.is_empty(),
            "case {:?}: expected a long poll of a near-miss rule's queue to hand over \
             nothing, got {held:?}",
            row.case
        );
    }

    // ---- the repair: each near-miss rule repointed at the agreeing pattern ----
    wait_for_status(&emulator, "the rebooted instance", INSTANCE, "available");
    for (row, _) in &near {
        put_rule(&emulator, row.slug, &agreeing_pattern(&arn));
        // The rewrite leaves the rule's own target in place: it is the SAME rule and the same
        // queue whose long poll handed nothing over above.
        let targets = emulator.events(
            "ListTargetsByRule",
            &json!({ "Rule": row.slug, "EventBusName": DEFAULT_BUS }),
        );
        assert_eq!(
            targets["Targets"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default(),
            1,
            "case {:?}: the rewritten rule keeps its target, got {targets}",
            row.case
        );
    }
    emulator.rds(
        "RebootDBInstance",
        &params!["DBInstanceIdentifier" => INSTANCE],
    );
    for (row, url) in &near {
        let delivered = await_envelope(&emulator, row.case, url);
        let dated = assert_restart_of(row.case, &delivered, &arn);
        // The envelope a repointed rule's consumer receives is the SECOND restart's own
        // record, dated when that restart happened, not the first one again.
        assert_ne!(
            dated, first_date,
            "case {:?}: expected the second restart's own date, got the first one \
             ({first_date:?}) in {delivered}",
            row.case
        );
    }
}

/// Assert `envelope` is the envelope of the restart of the instance at `arn`, and answer the
/// `detail.Date` it carries.
fn assert_restart_of(case: &str, envelope: &Value, arn: &str) -> String {
    for (pointer, expected) in [
        ("/source", json!(EVENT_SOURCE)),
        ("/detail-type", json!(DB_INSTANCE_EVENT)),
        ("/account", json!(ACCOUNT)),
        ("/region", json!(REGION)),
        ("/resources", json!([arn])),
        ("/detail/EventID", json!(RESTART_EVENT_ID)),
        ("/detail/SourceArn", json!(arn)),
    ] {
        let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} to be {expected}, got {actual} in {envelope}"
        );
    }
    let dated = envelope
        .pointer("/detail/Date")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        dated.ends_with('Z') && dated.contains('T'),
        "case {case:?}: expected the detail to state when the change happened, got \
         {dated:?} in {envelope}"
    );
    dated
}
