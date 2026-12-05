// SPDX-License-Identifier: CC0-1.0

//! The DOMAIN CONTROLLER SECURITY LOG a subscribed directory forwards, across the three
//! services that have to agree for a client to see it.
//!
//! `ds:CreateLogSubscription` "creates a subscription to forward real-time Directory
//! Service domain controller security logs to the specified Amazon CloudWatch log group",
//! and the acts those controllers audit are the writes to the directory's own objects —
//! which the Directory Service DATA plane (`ds-data`) performs, in a separate crate, while
//! the subscription lives on the CONTROL plane's directory record and the records have to
//! land in CloudWatch Logs' own store. Only this configuration — all three mounted on ONE
//! engine, which is what `core/router` ships — makes the forwarding observable at all.
//!
//! The rule these rows pin: while a directory carries a log subscription, each write to its
//! users, groups and memberships produces a security record in the subscribed log group
//! naming the account acted on; a write made before the subscription existed, or after
//! `DeleteLogSubscription`, produces none. The rows differ along the WRITE (a user created
//! and deleted, a group created, a membership added and removed — each a different audited
//! act) and along WHEN it happens relative to the subscription.
//!
//! The destination's own grant is part of the setup every row shares: the forwarding writes as
//! the Directory Service service principal, so the log group carries the resource policy that
//! lets it open a stream there and put events into it. The ds crate's own
//! `log_subscription_forwarding` suite varies that policy; here it is simply in place.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The three signing names, which is how the router picks the service that serves each
/// request (`smithy_query(query="service_info")`).
const DS: &str = "ds";
const DS_DATA: &str = "ds-data";
const LOGS: &str = "logs";

/// The `X-Amz-Target` prefix each `awsJson1_1` service names an operation under: its
/// service shape's name. (`ds-data` is `restJson1` and carries none.)
const DS_TARGET_PREFIX: &str = "DirectoryService_20150416";
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// How long a poll for a state the clock owes keeps looking before it gives up.
///
/// Generous on purpose: the spans polled through are a few seconds of the emulator's own
/// clock, and nothing here asserts on elapsed time, so the deadline only has to outlast a
/// loaded host.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long one pass of a poll waits before looking again. Short, so a wait settles as soon as
/// the state it waits for does.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The log group the account creates for its directory's security logs.
const LOG_GROUP: &str = "/aws/directoryservice/sim2real";

/// The service principal domain controller log forwarding writes as, which is the principal
/// the destination log group's resource policy names.
const FORWARDING_PRINCIPAL: &str = "ds.amazonaws.com";

/// The three services over ONE shared engine, as `router/src/lib.rs` mounts them.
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

    /// Every record the log group holds, as `logs:FilterLogEvents` reports them, parsed
    /// from each event's message.
    async fn forwarded(&self, case: &str) -> Vec<Value> {
        let answer = self
            .logs("FilterLogEvents", json!({ "logGroupName": LOG_GROUP }), case)
            .await;
        answer["events"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected events, got {answer}"))
            .iter()
            .map(|event| {
                let message = event["message"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: expected a message, got {event}"));
                serde_json::from_str(message).unwrap_or_else(|_| {
                    panic!("case {case:?}: expected one JSON object per record, got {message}")
                })
            })
            .collect()
    }

    /// Poll a value the clock owes until it is `wanted`, which is how a client gets past the
    /// states a call answers before they settle: look again, rather than wait a fixed span.
    ///
    /// `read` names the member of the answer to `operation` the state is reported in.
    async fn settled(
        &self,
        operation: &str,
        body: Value,
        read: fn(&Value) -> Option<&str>,
        wanted: &str,
        case: &str,
    ) {
        let started = Instant::now();
        let mut seen: Vec<String> = Vec::new();
        loop {
            let answer = self.ds(operation, body.clone(), case).await;
            let value = read(&answer).unwrap_or_default().to_string();
            if seen.last() != Some(&value) {
                seen.push(value.clone());
            }
            if value == wanted {
                return;
            }
            assert!(
                started.elapsed() < POLL_DEADLINE,
                "case {case:?}: expected {operation} to settle on {wanted:?}, saw {seen:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }
}

/// One audited data-plane write: the route, the body, and what the record it produces must
/// say.
struct WriteCase {
    case: &'static str,
    route: &'static str,
    body: Value,
    /// The Windows Security event id the act is logged under.
    event_id: u32,
    /// The account the record must name as the object acted on.
    target: &'static str,
    /// The member a membership change names, for the acts that are about a membership.
    member: Option<&'static str>,
}

/// A data-plane write is forwarded to the subscribed log group while the subscription
/// exists, and is forwarded neither before it is created nor after it is deleted.
#[tokio::test]
async fn directory_writes_reach_the_subscribed_log_group_while_the_subscription_exists() {
    let emulator = Emulator::new();

    // The account's own log group, created through CloudWatch Logs the way a client does,
    // with the resource policy that lets `ds.amazonaws.com` open a stream in it and write to
    // it: the forwarding is Directory Service's own write into a group of this account, so
    // that grant is the setup AWS documents before any log can be forwarded anywhere.
    emulator
        .logs("CreateLogGroup", json!({ "logGroupName": LOG_GROUP }), "setup")
        .await;
    let described = emulator
        .logs(
            "DescribeLogGroups",
            json!({ "logGroupNamePrefix": LOG_GROUP }),
            "setup",
        )
        .await;
    let group_arn = described["logGroups"][0]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("DescribeLogGroups must report the group's ARN, got {described}"))
        .to_string();
    emulator
        .logs(
            "PutResourcePolicy",
            json!({
                "policyName": "ds-forwarding",
                "policyDocument": json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Sid": "DirectoryServiceLogForwarding",
                        "Effect": "Allow",
                        "Principal": { "Service": FORWARDING_PRINCIPAL },
                        "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
                        "Resource": format!("{}:*", group_arn.trim_end_matches(":*")),
                    }],
                })
                .to_string(),
            }),
            "setup",
        )
        .await;

    let created = emulator
        .ds(
            "CreateMicrosoftAD",
            json!({
                "Name": "corp.example.com",
                "Password": "Sim2Real#Pass99",
                "Edition": "Standard",
                "VpcSettings": {
                    "VpcId": "vpc-0a1b2c3d",
                    "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"]
                }
            }),
            "setup",
        )
        .await;
    let directory_id = created["DirectoryId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateMicrosoftAD must report a DirectoryId, got {created}"))
        .to_string();
    // The directory answers its create while it is still being built, so a client waits for
    // the stage its servers come up in by LOOKING AGAIN: a security log is forwarded from the
    // domain controllers the create places, which are in service when the directory is.
    emulator
        .settled(
            "DescribeDirectories",
            json!({ "DirectoryIds": [&directory_id] }),
            |answer| answer["DirectoryDescriptions"][0]["Stage"].as_str(),
            "Active",
            "setup",
        )
        .await;

    // The data plane answers for a directory only while the control plane's DS Data feature
    // is on for it, and a create leaves it off: the enable goes through the control plane, and
    // the status it reports is polled the same way before the writes below are served.
    emulator
        .ds(
            "EnableDirectoryDataAccess",
            json!({ "DirectoryId": &directory_id }),
            "setup",
        )
        .await;
    emulator
        .settled(
            "DescribeDirectoryDataAccess",
            json!({ "DirectoryId": &directory_id }),
            |answer| answer["DataAccessStatus"].as_str(),
            "Enabled",
            "setup",
        )
        .await;

    // A write performed while NO subscription exists is never forwarded.
    emulator
        .ds_data(
            "/Users/CreateUser",
            &directory_id,
            json!({"SAMAccountName": "beforeSub", "GivenName": "Before"}),
            "before the subscription",
        )
        .await;
    let before = emulator.forwarded("before the subscription").await;
    assert!(
        before.is_empty(),
        "a write performed before CreateLogSubscription must not be forwarded, got {before:?}"
    );

    emulator
        .ds(
            "CreateLogSubscription",
            json!({ "DirectoryId": &directory_id, "LogGroupName": LOG_GROUP }),
            "subscribe",
        )
        .await;

    // Each audited write of the data plane, in the order a client performs them: a user
    // created, a group created, that user added to the group and taken out of it again,
    // and the user deleted.
    let writes = vec![
        WriteCase {
            case: "a user created",
            route: "/Users/CreateUser",
            body: json!({"SAMAccountName": "s2rLogSub1", "GivenName": "Sim", "Surname": "Real"}),
            event_id: 4720,
            target: "s2rLogSub1",
            member: None,
        },
        WriteCase {
            case: "a group created",
            route: "/Groups/CreateGroup",
            body: json!({"SAMAccountName": "s2rAuditors"}),
            event_id: 4727,
            target: "s2rAuditors",
            member: None,
        },
        WriteCase {
            case: "a member added to a group",
            route: "/GroupMemberships/AddGroupMember",
            body: json!({"GroupName": "s2rAuditors", "MemberName": "s2rLogSub1"}),
            event_id: 4728,
            target: "s2rAuditors",
            member: Some("s2rLogSub1"),
        },
        WriteCase {
            case: "a member removed from a group",
            route: "/GroupMemberships/RemoveGroupMember",
            body: json!({"GroupName": "s2rAuditors", "MemberName": "s2rLogSub1"}),
            event_id: 4729,
            target: "s2rAuditors",
            member: Some("s2rLogSub1"),
        },
        WriteCase {
            case: "a user deleted",
            route: "/Users/DeleteUser",
            body: json!({"SAMAccountName": "s2rLogSub1"}),
            event_id: 4726,
            target: "s2rLogSub1",
            member: None,
        },
    ];

    let mut expected = 0usize;
    for write in &writes {
        let case = write.case;
        emulator
            .ds_data(write.route, &directory_id, write.body.clone(), case)
            .await;
        expected += 1;

        let records = emulator.forwarded(case).await;
        assert_eq!(
            records.len(),
            expected,
            "case {case:?}: expected the write to add exactly one record, got {records:?}"
        );
        let record = records
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: expected a record"));
        assert_eq!(
            record["EventID"],
            json!(write.event_id),
            "case {case:?}: expected the record's EventID to be {}, got {record}",
            write.event_id
        );
        assert_eq!(
            record["DirectoryId"],
            json!(&directory_id),
            "case {case:?}: expected the record to name its directory, got {record}"
        );
        assert_eq!(
            record["TargetAccountName"],
            json!(write.target),
            "case {case:?}: expected the record to name the account acted on, got {record}"
        );
        assert_eq!(
            record.get("MemberName").and_then(Value::as_str),
            write.member,
            "case {case:?}: expected MemberName {:?}, got {record}",
            write.member
        );
        // The record came from one of the directory's own domain controllers, which is
        // where a domain controller security log comes from.
        let controller = record["DomainControllerId"].as_str().unwrap_or_default();
        assert!(
            controller.starts_with("dc-"),
            "case {case:?}: expected the record to name the domain controller that logged it, \
             got {record}"
        );
    }

    // Deleting the subscription STOPS the forwarding: the write still succeeds and the
    // group gains nothing.
    emulator
        .ds(
            "DeleteLogSubscription",
            json!({ "DirectoryId": &directory_id }),
            "unsubscribe",
        )
        .await;
    let before_unsubscribed = emulator.forwarded("after the delete").await;
    emulator
        .ds_data(
            "/Users/CreateUser",
            &directory_id,
            json!({"SAMAccountName": "afterSub", "GivenName": "After"}),
            "after the delete",
        )
        .await;
    let after = emulator.forwarded("after the delete").await;
    assert_eq!(
        after, before_unsubscribed,
        "a write performed after DeleteLogSubscription must not be forwarded, got {after:?}"
    );

    // Re-subscribing starts it again — and forwards nothing of what happened while no
    // subscription existed.
    emulator
        .ds(
            "CreateLogSubscription",
            json!({ "DirectoryId": &directory_id, "LogGroupName": LOG_GROUP }),
            "resubscribe",
        )
        .await;
    emulator
        .ds_data(
            "/Users/CreateUser",
            &directory_id,
            json!({"SAMAccountName": "afterResub", "GivenName": "Again"}),
            "after resubscribing",
        )
        .await;
    let resumed = emulator.forwarded("after resubscribing").await;
    assert_eq!(
        resumed.len(),
        after.len() + 1,
        "expected forwarding to resume with exactly the new write, got {resumed:?}"
    );
    let last = resumed
        .last()
        .expect("the resumed listing carries the new record");
    assert_eq!(
        last["TargetAccountName"],
        json!("afterResub"),
        "expected the resumed record to name the account just created, got {last}"
    );
    assert!(
        !resumed
            .iter()
            .any(|record| record["TargetAccountName"] == json!("afterSub")),
        "expected nothing written while unsubscribed to be forwarded later, got {resumed:?}"
    );
}
