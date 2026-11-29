// SPDX-License-Identifier: CC0-1.0

//! The INSTANT a forwarded domain-controller security record is read under, across the three
//! services that have to agree for a client to see it.
//!
//! `ds:CreateLogSubscription` "creates a subscription to forward real-time Directory Service
//! domain controller security logs to the specified Amazon CloudWatch log group", and the
//! acts those controllers audit are the writes to the directory's own objects — which the
//! Directory Service DATA plane performs, in its own crate, while the records have to land in
//! CloudWatch Logs' own store. A client reads that store over a TIME WINDOW, so what the
//! window selects decides what forwarding looks like to it.
//!
//! RULE: a forwarded record is stored under the instant of the WRITE it records — not the
//! instant it was delivered and not the instant it is read — so a client's read window
//! selects it by that instant alone: `FilterLogEvents$startTime` is the start of the range
//! ("events with a timestamp before this time are not returned") and
//! `FilterLogEvents$endTime` its end ("events with a timestamp later than this time are not
//! returned"), both inclusive, and a window that opens after a write never carries that
//! write's record.
//!
//! This is what makes the two halves of the subscription contract tellable apart by a client
//! that reads the group over a window rather than from the beginning of time: a record that
//! was re-stamped on delivery, or stamped at the read, would show up in every window and the
//! "forwarded only while subscribed" guarantee would be unobservable from any window at all.
//!
//! The rows differ along what the rule generalises over: the audited act (a user created, a
//! group created, a membership added, a user deleted — each a different Windows Security
//! event), which bound the window states (its start, its end, both, neither), and whether the
//! bound falls on the record's own instant, one millisecond inside it, or one millisecond
//! outside. `ds_log_subscription_forwarding.rs` pins the records themselves and
//! `ds_log_subscription_forwarding_scenario.rs` the whole subscribe/withhold/restore
//! trajectory; what this suite adds is the window they are read over.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The three signing names, which is how the router picks the service that serves each
/// request (`smithy_query(query="service_info")`).
const DS: &str = "ds";
const DS_DATA: &str = "ds-data";
const LOGS: &str = "logs";

/// The `X-Amz-Target` prefix each `awsJson1_1` service names an operation under: its service
/// shape's name. (`ds-data` is `restJson1` and carries none.)
const DS_TARGET_PREFIX: &str = "DirectoryService_20150416";
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The log group the account owns for its directory's security logs.
const LOG_GROUP: &str = "/aws/directoryservice/sim2real-read-window";

/// The service principal domain-controller log forwarding writes as, which is the principal
/// the log group's resource policy names.
const FORWARDING_PRINCIPAL: &str = "ds.amazonaws.com";

/// How long a poll for a state the clock owes keeps looking before it gives up.
///
/// Generous on purpose: the spans polled through are a few seconds of the emulator's own
/// clock, and nothing here asserts on elapsed time, so the deadline only has to outlast a
/// loaded host.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long one pass of a poll waits before looking again. Short, so a wait settles as soon
/// as the state it waits for does.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The three services over ONE shared engine, as `core/router/src/lib.rs` mounts them.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These rows exercise handler behaviour, not request signing.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_directoryservice_directoryservice_20150416::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_directoryservicedata_directoryservicedata::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
        );
        Self { router }
    }

    async fn dispatch(
        &self,
        signing_name: &str,
        uri: &str,
        target: Option<String>,
        body: Value,
    ) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://localhost:9297{uri}"))
            .header("host", "localhost:9297")
            .header("authorization", authorization)
            .header("content-type", "application/x-amz-json-1.1");
        if let Some(target) = target {
            request = request.header("x-amz-target", target);
        }
        let response = self
            .router
            .dispatch(
                request
                    .body(Bytes::from(body.to_string()))
                    .expect("a well-formed request"),
            )
            .await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let parsed = if raw.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One Directory Service control-plane call that must succeed.
    async fn ds(&self, operation: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self
            .dispatch(DS, "/", Some(format!("{DS_TARGET_PREFIX}.{operation}")), body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ds {operation} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One Directory Service DATA-plane call that must succeed.
    async fn ds_data(&self, route: &str, directory_id: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self
            .dispatch(
                DS_DATA,
                &format!("{route}?DirectoryId={directory_id}"),
                None,
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ds-data {route} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One CloudWatch Logs call that must succeed.
    async fn logs(&self, operation: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self
            .dispatch(
                LOGS,
                "/",
                Some(format!("{LOGS_TARGET_PREFIX}.{operation}")),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected logs {operation} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// The log group the account owns for its directory's security logs, with the resource
    /// policy that lets the forwarding principal open a stream in it and write to it — the
    /// setup AWS requires before a directory's logs can be forwarded anywhere.
    async fn log_group(&self, name: &str, case: &str) {
        self.logs("CreateLogGroup", json!({ "logGroupName": name }), case)
            .await;
        let described = self
            .logs(
                "DescribeLogGroups",
                json!({ "logGroupNamePrefix": name }),
                case,
            )
            .await;
        let arn = described["logGroups"][0]["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected the group's ARN, got {described}"))
            .to_string();
        let document = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Sid": "DirectoryServiceLogForwarding",
                "Effect": "Allow",
                "Principal": { "Service": FORWARDING_PRINCIPAL },
                "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
                "Resource": format!("{}:*", arn.trim_end_matches(":*")),
            }],
        });
        self.logs(
            "PutResourcePolicy",
            json!({
                "policyName": format!("ds-forwarding{}", name.replace('/', "-")),
                "policyDocument": document.to_string(),
            }),
            case,
        )
        .await;
    }

    /// The directory's `Stage`, as `DescribeDirectories` reports it.
    async fn stage(&self, directory_id: &str, case: &str) -> String {
        let answer = self
            .ds(
                "DescribeDirectories",
                json!({ "DirectoryIds": [directory_id] }),
                case,
            )
            .await;
        answer["DirectoryDescriptions"][0]["Stage"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Stage, got {answer}"))
            .to_string()
    }

    /// The directory's `DataAccessStatus`, as `DescribeDirectoryDataAccess` reports it.
    async fn data_access(&self, directory_id: &str, case: &str) -> String {
        let answer = self
            .ds(
                "DescribeDirectoryDataAccess",
                json!({ "DirectoryId": directory_id }),
                case,
            )
            .await;
        answer["DataAccessStatus"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a DataAccessStatus, got {answer}"))
            .to_string()
    }

    /// Poll the directory's `Stage` until it is `wanted`, which is how a client gets past the
    /// states a create owes.
    async fn settled_stage(&self, directory_id: &str, wanted: &str, case: &str) {
        let started = Instant::now();
        let mut seen: Vec<String> = Vec::new();
        loop {
            let value = self.stage(directory_id, case).await;
            if seen.last() != Some(&value) {
                seen.push(value.clone());
            }
            if value == wanted {
                return;
            }
            assert!(
                started.elapsed() < POLL_DEADLINE,
                "case {case:?}: expected Stage to settle on {wanted:?}, saw {seen:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }

    /// Poll the directory's `DataAccessStatus` until it is `wanted`.
    async fn settled_data_access(&self, directory_id: &str, wanted: &str, case: &str) {
        let started = Instant::now();
        let mut seen: Vec<String> = Vec::new();
        loop {
            let value = self.data_access(directory_id, case).await;
            if seen.last() != Some(&value) {
                seen.push(value.clone());
            }
            if value == wanted {
                return;
            }
            assert!(
                started.elapsed() < POLL_DEADLINE,
                "case {case:?}: expected DataAccessStatus to settle on {wanted:?}, saw {seen:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }

    /// The `DomainControllerId`s of the directory's controllers that are in service, which is
    /// where a domain controller security log comes from.
    async fn serving_controllers(&self, directory_id: &str, case: &str) -> Vec<String> {
        let answer = self
            .ds(
                "DescribeDomainControllers",
                json!({ "DirectoryId": directory_id }),
                case,
            )
            .await;
        answer["DomainControllers"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected DomainControllers, got {answer}"))
            .iter()
            .filter(|controller| controller["Status"] == json!("Active"))
            .filter_map(|controller| controller["DomainControllerId"].as_str())
            .map(str::to_string)
            .collect()
    }

    /// Every event the subscribed group holds over the window `(start_ms, end_ms)`, as a
    /// client reads it: `logs:FilterLogEvents` with exactly the bounds it states.
    async fn read_window(
        &self,
        start_ms: Option<i64>,
        end_ms: Option<i64>,
        case: &str,
    ) -> Vec<Value> {
        let mut body = json!({ "logGroupName": LOG_GROUP });
        if let Some(start) = start_ms {
            body["startTime"] = json!(start);
        }
        if let Some(end) = end_ms {
            body["endTime"] = json!(end);
        }
        let answer = self.logs("FilterLogEvents", body, case).await;
        answer["events"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected events, got {answer}"))
            .clone()
    }
}

/// The identity of one forwarded record, as the Security-log entry itself states it: the
/// Windows event id, the account acted on, and the member a membership change names.
///
/// Two records of one directory differ in at least one of the three, so this is what lets a
/// row say WHICH records a window selected without depending on their order or their
/// timestamps.
fn record_key(event: &Value, case: &str) -> String {
    let message = event["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a message, got {event}"));
    let record: Value = serde_json::from_str(message).unwrap_or_else(|_| {
        panic!("case {case:?}: expected one JSON object per record, got {message}")
    });
    format!(
        "{}:{}:{}",
        record["EventID"].as_u64().unwrap_or_default(),
        record["TargetAccountName"].as_str().unwrap_or_default(),
        record
            .get("MemberName")
            .and_then(Value::as_str)
            .unwrap_or("-"),
    )
}

/// `at` in milliseconds since the Unix epoch, the unit every CloudWatch Logs timestamp is
/// expressed in and the one a client's window is stated in.
fn epoch_millis(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// Leave the millisecond `after_ms` behind before the next write, by looking at the clock
/// again rather than by sleeping a span.
///
/// It makes each write's bracket DISJOINT from the previous one's, so every window below
/// selects a known set of records instead of a set that depends on two writes landing in one
/// millisecond.
async fn tick_past(after_ms: i64) {
    let started = Instant::now();
    while epoch_millis(SystemTime::now()) <= after_ms {
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "the clock must leave the millisecond {after_ms} behind"
        );
        tokio::task::yield_now().await;
    }
}

/// One audited data-plane write: what a client sends, and what the record it produces must be
/// read under.
struct Audited {
    case: &'static str,
    route: &'static str,
    body: Value,
    /// The record's identity, as [`record_key`] spells it.
    key: String,
    /// The millisecond the write was started at, and the one it had answered by: the record's
    /// own timestamp has to fall inside this bracket, because the record is the WRITE's.
    opened_ms: i64,
    closed_ms: i64,
    /// The timestamp the group reports the record under.
    stamped_ms: i64,
}

impl Audited {
    fn new(case: &'static str, route: &'static str, body: Value, key: &str) -> Self {
        Self {
            case,
            route,
            body,
            key: key.to_string(),
            opened_ms: 0,
            closed_ms: 0,
            stamped_ms: 0,
        }
    }
}

/// One window a client reads the group over, and the records it must select.
struct WindowCase {
    case: String,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    /// The keys of the records the window selects, oldest first — which is the order the
    /// writes were performed in, since each record carries its own write's instant.
    expected: Vec<String>,
}

/// A forwarded record is read under the instant of the write it records, so a client's
/// `startTime`/`endTime` window selects it by that instant and by nothing else.
#[tokio::test]
async fn a_forwarded_record_is_read_under_the_instant_of_the_write_it_records() {
    let emulator = Emulator::new();
    let setup = "setup";

    // The account's own log group, with the policy that lets the forwarding principal write
    // into it.
    emulator.log_group(LOG_GROUP, setup).await;

    let created = emulator
        .ds(
            "CreateMicrosoftAD",
            json!({
                "Name": "corp.example.com",
                "ShortName": "SIM2REAL",
                "Password": "Sim2Real#Pass99",
                "Edition": "Standard",
                "VpcSettings": {
                    "VpcId": "vpc-0a1b2c3d",
                    "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"]
                }
            }),
            setup,
        )
        .await;
    let directory_id = created["DirectoryId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateMicrosoftAD must report a DirectoryId, got {created}"))
        .to_string();

    // The two states a client has to poll through before any write is served: the directory's
    // own stage, and the DS Data plane's status. Both are owed by the clock, so both are
    // waited for by looking again.
    emulator
        .settled_stage(&directory_id, "Active", setup)
        .await;
    emulator
        .ds(
            "EnableDirectoryDataAccess",
            json!({ "DirectoryId": &directory_id }),
            setup,
        )
        .await;
    emulator
        .settled_data_access(&directory_id, "Enabled", setup)
        .await;

    let controllers = emulator.serving_controllers(&directory_id, setup).await;
    assert!(
        !controllers.is_empty(),
        "expected the directory to have a domain controller in service, got {controllers:?}"
    );

    // A write made while NO subscription exists: its record is forwarded neither then nor
    // later, so no window below may ever carry it.
    let unsubscribed_key = "4720:s2rWinBefore:-".to_string();
    emulator
        .ds_data(
            "/Users/CreateUser",
            &directory_id,
            json!({"SAMAccountName": "s2rWinBefore", "GivenName": "Before", "Surname": "Sub"}),
            "a write made before the subscription",
        )
        .await;

    emulator
        .ds(
            "CreateLogSubscription",
            json!({ "DirectoryId": &directory_id, "LogGroupName": LOG_GROUP }),
            setup,
        )
        .await;

    // The audited acts the data plane performs, each a different Windows Security event.
    let mut writes = [
        Audited::new(
            "a user created",
            "/Users/CreateUser",
            json!({"SAMAccountName": "s2rWinUserA", "GivenName": "Sim", "Surname": "Real"}),
            "4720:s2rWinUserA:-",
        ),
        Audited::new(
            "a group created",
            "/Groups/CreateGroup",
            json!({"SAMAccountName": "s2rWinGroupA"}),
            "4727:s2rWinGroupA:-",
        ),
        Audited::new(
            "a member added to a group",
            "/GroupMemberships/AddGroupMember",
            json!({"GroupName": "s2rWinGroupA", "MemberName": "s2rWinUserA"}),
            "4728:s2rWinGroupA:s2rWinUserA",
        ),
        Audited::new(
            "a user deleted",
            "/Users/DeleteUser",
            json!({"SAMAccountName": "s2rWinUserA"}),
            "4726:s2rWinUserA:-",
        ),
    ];

    let mut previous_closed_ms = 0i64;
    for write in &mut writes {
        let case = write.case;
        tick_past(previous_closed_ms).await;
        let opened_ms = epoch_millis(SystemTime::now());
        emulator
            .ds_data(write.route, &directory_id, write.body.clone(), case)
            .await;
        let closed_ms = epoch_millis(SystemTime::now());
        previous_closed_ms = closed_ms;
        write.opened_ms = opened_ms;
        write.closed_ms = closed_ms;

        // The record the write produced, read the way a client reads a delivery: by looking
        // again until it is there.
        let wanted = write.key.clone();
        let started = Instant::now();
        let event = loop {
            let events = emulator.read_window(None, None, case).await;
            let found = events
                .iter()
                .find(|event| record_key(event, case) == wanted)
                .cloned();
            if let Some(event) = found {
                break event;
            }
            assert!(
                started.elapsed() < POLL_DEADLINE,
                "case {case:?}: expected a forwarded record {wanted:?}, got {events:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        };

        let stamped_ms = event["timestamp"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: expected a timestamp, got {event}"));
        assert!(
            (opened_ms..=closed_ms).contains(&stamped_ms),
            "case {case:?}: expected the record to be stored under the instant of the write, \
             between {opened_ms} and {closed_ms}, got {stamped_ms}"
        );
        let ingested_ms = event["ingestionTime"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: expected an ingestionTime, got {event}"));
        assert!(
            ingested_ms >= stamped_ms,
            "case {case:?}: expected the record to be ingested no earlier than the write it \
             records ({stamped_ms}), got {ingested_ms}"
        );
        let stream = event["logStreamName"].as_str().unwrap_or_default();
        assert!(
            controllers.iter().any(|controller| controller == stream),
            "case {case:?}: expected the record in the stream of a serving domain controller \
             {controllers:?}, got {stream:?}"
        );
        write.stamped_ms = stamped_ms;
    }

    let keys: Vec<String> = writes.iter().map(|write| write.key.clone()).collect();
    let first = writes
        .first()
        .expect("the suite performs at least one audited write");
    let last = writes
        .last()
        .expect("the suite performs at least one audited write");

    // The windows a client reads the group over. The expected sets come from the ORDER the
    // writes were performed in, never from re-applying the filter's own rule to the
    // timestamps that were read back.
    let mut windows = vec![
        WindowCase {
            case: "a read with no window at all".to_string(),
            start_ms: None,
            end_ms: None,
            expected: keys.clone(),
        },
        WindowCase {
            case: "a window that opens one millisecond after the last write had answered"
                .to_string(),
            start_ms: Some(last.closed_ms + 1),
            end_ms: None,
            expected: Vec::new(),
        },
        WindowCase {
            case: "a window that ends one millisecond before the first write was started"
                .to_string(),
            start_ms: None,
            end_ms: Some(first.opened_ms - 1),
            expected: Vec::new(),
        },
        WindowCase {
            case: "a window spanning every write".to_string(),
            start_ms: Some(first.opened_ms),
            end_ms: Some(last.closed_ms),
            expected: keys.clone(),
        },
    ];
    for (position, write) in writes.iter().enumerate() {
        let case = write.case;
        windows.push(WindowCase {
            case: format!("a window that opens as {case} was started"),
            start_ms: Some(write.opened_ms),
            end_ms: None,
            expected: keys[position..].to_vec(),
        });
        windows.push(WindowCase {
            case: format!("a window that ends as {case} had answered"),
            start_ms: None,
            end_ms: Some(write.closed_ms),
            expected: keys[..=position].to_vec(),
        });
        windows.push(WindowCase {
            case: format!("a window that opens AND ends at the instant of {case}"),
            start_ms: Some(write.stamped_ms),
            end_ms: Some(write.stamped_ms),
            expected: vec![write.key.clone()],
        });
        windows.push(WindowCase {
            case: format!("a window that opens one millisecond after the instant of {case}"),
            start_ms: Some(write.stamped_ms + 1),
            end_ms: None,
            expected: keys[position + 1..].to_vec(),
        });
        windows.push(WindowCase {
            case: format!("a window that ends one millisecond before the instant of {case}"),
            start_ms: None,
            end_ms: Some(write.stamped_ms - 1),
            expected: keys[..position].to_vec(),
        });
    }

    for window in &windows {
        let case = window.case.as_str();
        let events = emulator
            .read_window(window.start_ms, window.end_ms, case)
            .await;
        let selected: Vec<String> = events
            .iter()
            .map(|event| record_key(event, case))
            .collect();
        assert_eq!(
            selected, window.expected,
            "case {case:?}: expected the window [{:?}, {:?}] to select {:?}, got {selected:?}",
            window.start_ms, window.end_ms, window.expected
        );
        assert!(
            !selected.contains(&unsubscribed_key),
            "case {case:?}: expected a write made before the subscription existed to be \
             forwarded by no window at all, got {selected:?}"
        );
    }
}
