// SPDX-License-Identifier: CC0-1.0

//! `PutSubscriptionFilter` performs the TEST DELIVERY it validates a stream destination with
//! under the role the configuration names, so the filter is stored only where that write is
//! authorized.
//!
//! RULE: CloudWatch Logs writes one test record to the destination while it configures a filter
//! against it, and that write is made under the configured `roleArn` ("an IAM role that grants
//! CloudWatch Logs permissions to deliver ingested log events to the destination stream"), so it
//! is authorized the way the destination's own service authorizes a write of this account — by
//! the permissions in force on that role AND by the policy the destination resource itself
//! carries, an allow from either granting it and a deny from either refusing it. A configuration
//! nothing allows that write to could never deliver the test message: it is refused HTTP 400
//! `InvalidParameterException` whose message states the delivery this service could not make and
//! then the AUTHORIZATION ANSWER the write was refused with — the session the write is made as,
//! the action the destination's service authorizes it under, the destination resource and the rule
//! that withheld it — and NO filter is stored. A configuration the write is allowed for is stored
//! and reported back.
//!
//! The rows differ along what the rule generalises over: the VENDOR that owns the destination
//! (which decides both the write action the role needs and the kind the refusal names), WHICH
//! document carries the grant (an inline policy of the role, a customer-managed policy attached
//! to it, the stream's own resource policy), how its `Action` and `Resource` elements cover the
//! call (the exact action, a wildcard action on every resource, the sibling batch action, the
//! other vendor's action, another stream's ARN), whether an explicit deny stands beside the
//! grant, WHOSE role governs the write (the filter's own, and the one a `PutDestination` logical
//! destination carries), and the case nothing is known about at all — a role this account's IAM
//! holds nothing under, which grounds no refusal.
//!
//! This suite needs CloudWatch Logs, IAM and Kinesis on one engine — CloudWatch Logs reaches IAM
//! and the destination through the in-process callback, so a single-service router has neither to
//! ask — which is why it lives here rather than in the CloudWatch Logs crate. Amazon Data
//! Firehose is deliberately NOT mounted: its rows show the authorization of the write alone,
//! since a vendor this emulator does not hold reports nothing about whether its stream exists and
//! so grounds no refusal of its own.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::STREAM_ACTIVE;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::form_encode;

/// The Region every request here is signed for, and the one every ARN below names.
const REGION: &str = "us-west-2";

/// The class a put refuses a configuration it could not deliver the test message under with.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The name of the session a write to a subscription destination is made as: a role is acted as
/// through a session, which is the identity an authorization refusal of the write is about.
const DELIVERY_SESSION: &str = "CloudWatchLogsSubscriptionDelivery";

/// The ARN of that session for the role NAMED `role`, the form `sts:AssumeRole` reports a session
/// of this account's role under.
fn session_arn(role: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{role}/{DELIVERY_SESSION}",
        engine::emulator_account_id()
    )
}

/// The whole sentence that refusal states for a destination of kind `label` whose test delivery a
/// document in force withheld: the delivery this service could not make, followed by the
/// authorization answer of the service that owns the destination — the session the write was to be
/// made as, the action that service authorizes it under, the destination resource, and `reason`,
/// the rule that withheld it. Stated here independently of the crate under test.
fn undeliverable(label: &str, role: &str, action: &str, resource: &str, reason: &str) -> String {
    format!(
        "Could not deliver test message to specified {label} stream. User: {} is not authorized \
         to perform: {action} on resource: {resource} {reason}",
        session_arn(role)
    )
}

/// The reason clause of a write no readable document of the role grants and no policy of the
/// destination grants either: IAM's default deny, which names the action nothing granted.
fn no_identity_policy_allows(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// The reason clause of a write an explicit `Deny` in one of the role's own documents refuses: a
/// fact about that document, so the sentence names it rather than the action.
const IDENTITY_POLICY_EXPLICIT_DENY: &str = "with an explicit deny in an identity-based policy";

/// The action the destination's own service authorizes one delivered record under, per vendor, and
/// the Kinesis sibling that does not cover it: `PutRecord` writes one record, `PutRecords` is the
/// batch operation. Source: `PutDestination$roleArn` — "grants CloudWatch Logs permissions to call
/// the Amazon Kinesis PutRecord operation on the destination stream" — and its Firehose sibling.
const PUT_RECORD: &str = "kinesis:PutRecord";
const PUT_RECORDS: &str = "kinesis:PutRecords";
const FIREHOSE_PUT_RECORD: &str = "firehose:PutRecord";

/// The filter every row configures, and the pattern it carries.
const FILTER: &str = "to-stream";
const PATTERN: &str = "";

/// The inline policy a logical destination's role carries only while that destination is being
/// created: `PutDestination` validates the target under the role it is handed, so the grant is in
/// force for the create and withdrawn before the row's own documents decide the filter put.
const CONFIGURING_POLICY: &str = "configuring";

/// How long a wait for a stream to reach a status of its own is given. Generous on purpose: what
/// is under test is the status the stream settles in, never how fast the host gets there.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often such a wait looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// This emulator: the services the rule spans, on ONE shared engine, with request authentication
/// off — each call carries a credential scope (which is what names the Region) without a computed
/// signature.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// Send one request to the service `signing_name` serves, answering its status and body.
    async fn send(
        &self,
        signing_name: &str,
        content_type: &str,
        target: Option<&str>,
        body: String,
    ) -> (u16, String) {
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=deadbeef"
                ),
            )
            .header("content-type", content_type);
        if let Some(target) = target {
            request = request.header("x-amz-target", target);
        }
        let request = request
            .body(bytes::Bytes::from(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, String::from_utf8_lossy(response.body()).to_string())
    }

    /// One `awsJson1_1` operation, answering its status and parsed body.
    async fn json(
        &self,
        signing_name: &str,
        prefix: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let (status, text) = self
            .send(
                signing_name,
                "application/x-amz-json-1.1",
                Some(&format!("{prefix}.{operation}")),
                body.to_string(),
            )
            .await;
        let parsed = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One CloudWatch Logs operation.
    async fn logs(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.json("logs", "Logs_20140328", operation, body).await
    }

    /// One CloudWatch Logs operation that must succeed.
    async fn logs_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.logs(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: logs {operation} must succeed, got {status} {parsed}"
        );
        parsed
    }

    /// One Kinesis operation that must succeed.
    async fn kinesis_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .json("kinesis", "Kinesis_20131202", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: kinesis {operation} must succeed, got {status} {parsed}"
        );
        parsed
    }

    /// One `awsQuery` IAM action that must succeed, its parameters percent-encoded so a policy
    /// document's braces and quotes survive the form body.
    async fn iam_ok(&self, case: &str, action: &str, parameters: &[(&str, String)]) {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in parameters {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let (status, answered) = self
            .send("iam", "application/x-www-form-urlencoded", None, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: IAM {action} must succeed, got {status} {answered}"
        );
    }

    /// Create the Kinesis data stream `name` and wait for it to report `ACTIVE`, answering the
    /// `StreamARN` Kinesis itself reports for it.
    async fn active_stream(&self, case: &str, name: &str) -> String {
        self.kinesis_ok(
            case,
            "CreateStream",
            &json!({"StreamName": name, "ShardCount": 1}),
        )
        .await;
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let summary = self
                .kinesis_ok(case, "DescribeStreamSummary", &json!({"StreamName": name}))
                .await;
            let reported = &summary["StreamDescriptionSummary"];
            if reported["StreamStatus"].as_str() == Some(STREAM_ACTIVE) {
                return reported["StreamARN"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: an ACTIVE stream reports its ARN, got {summary}")
                    })
                    .to_string();
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected stream {name:?} to reach {STREAM_ACTIVE}, last reported \
                 {summary}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// The subscription filters the log group `group` holds.
    async fn held_filters(&self, case: &str, group: &str) -> Vec<Value> {
        self.logs_ok(
            case,
            "DescribeSubscriptionFilters",
            &json!({"logGroupName": group}),
        )
        .await["subscriptionFilters"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
}

/// The wire error code of an `awsJson` error body (`__type`, which may carry a namespace).
fn error_code(body: &Value) -> String {
    let raw = body["__type"].as_str().unwrap_or_default();
    raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string()
}

/// The trust document every role here carries: CloudWatch Logs may assume it. Being assumable is
/// not what this suite grades — what the write made under it is allowed to do is.
fn trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "logs.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// One identity-based policy document over the statements it is given, each an effect, an action
/// and a resource.
fn identity_policy(statements: &[(&str, &str, String)]) -> String {
    let written: Vec<Value> = statements
        .iter()
        .map(|(effect, action, resource)| {
            json!({"Effect": effect, "Action": action, "Resource": resource})
        })
        .collect();
    json!({"Version": "2012-10-17", "Statement": written}).to_string()
}

/// A resource-based policy for a Kinesis data stream, granting `role_arn` the record write on it
/// — the document shape `kinesis:PutResourcePolicy` attaches to a stream.
fn stream_policy(stream_arn: &str, role_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "cwl-delivery",
            "Effect": "Allow",
            "Principal": {"AWS": role_arn},
            "Action": PUT_RECORD,
            "Resource": stream_arn,
        }],
    })
    .to_string()
}

/// The ARN of the Kinesis data stream `name`, in the Region every call here is signed for.
fn stream_arn(name: &str) -> String {
    format!(
        "arn:aws:kinesis:{REGION}:{}:stream/{name}",
        engine::emulator_account_id()
    )
}

/// The ARN of the Firehose delivery stream `name`, likewise.
fn delivery_stream_arn(name: &str) -> String {
    format!(
        "arn:aws:firehose:{REGION}:{}:deliverystream/{name}",
        engine::emulator_account_id()
    )
}

/// The IAM role ARN of this account that `name` names. An IAM ARN carries no Region.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// The ARN of the customer-managed policy `name`, the form `AttachRolePolicy$PolicyArn` names one
/// of this account by.
fn policy_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:policy/{name}", engine::emulator_account_id())
}

/// An access policy letting this account configure a subscription filter against the logical
/// destination `arn`, which is what `PutDestinationPolicy` attaches to one.
fn access_policy(arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "same-account",
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id())},
            "Action": "logs:PutSubscriptionFilter",
            "Resource": arn,
        }],
    })
    .to_string()
}

/// The streaming vendors a subscription filter delivers to. Source:
/// `PutSubscriptionFilter$destinationArn` — "An Amazon Kinesis stream", "An Amazon Kinesis Data
/// Firehose delivery stream".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Vendor {
    Kinesis,
    Firehose,
}

impl Vendor {
    /// The ARN of this vendor's stream named after the row.
    fn destination(self, name: &str) -> String {
        match self {
            Self::Kinesis => stream_arn(&format!("stream-{name}")),
            Self::Firehose => delivery_stream_arn(&format!("stream-{name}")),
        }
    }

    /// How the refusal names this kind of stream.
    fn kind(self) -> &'static str {
        match self {
            Self::Kinesis => "Kinesis",
            Self::Firehose => "Firehose",
        }
    }

    /// The action this vendor's own service authorizes the write of one record under, which is the
    /// action a refusal of that write names.
    fn write_action(self) -> &'static str {
        match self {
            Self::Kinesis => PUT_RECORD,
            Self::Firehose => FIREHOSE_PUT_RECORD,
        }
    }
}

/// Where the role that governs the test delivery comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Governs {
    /// The filter names the stream directly, so the filter's own `roleArn` governs.
    TheFiltersOwnRole,
    /// The filter names a `PutDestination` logical destination, so the role THAT destination
    /// carries governs the write to the stream it resolves to.
    TheLogicalDestinationsRole,
}

/// Which resource a row's statement names, resolved once the row's destination is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resource {
    /// The row's own destination stream.
    OwnStream,
    /// Another stream of this account, which this delivery is not made to.
    AnotherStream,
    /// Every resource.
    Everything,
}

impl Resource {
    fn arn(self, vendor: Vendor, name: &str) -> String {
        match self {
            Self::OwnStream => vendor.destination(name),
            Self::AnotherStream => vendor.destination("elsewhere"),
            Self::Everything => "*".to_string(),
        }
    }
}

/// One row: what the governing role is allowed, what the destination's own policy states, and
/// whether the put must configure the filter.
struct Row {
    case: &'static str,
    /// The row's own suffix: its role, stream, log group and destination are named from it, so no
    /// row collides with another.
    name: &'static str,
    vendor: Vendor,
    /// Whether IAM holds the role at all.
    held: bool,
    /// The inline policy embedded in the role, if any.
    inline: Option<Vec<(&'static str, &'static str, Resource)>>,
    /// The document of a customer-managed policy created and ATTACHED to the role, if any.
    attached: Option<Vec<(&'static str, &'static str, Resource)>>,
    /// Whether the row's stream carries a resource policy granting the role the write.
    stream_grants: bool,
    governs: Governs,
    /// Whether the put must be served.
    served: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an inline policy allowing the write on the destination stream",
            name: "inline-allow",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Allow", PUT_RECORD, Resource::OwnStream)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: true,
        },
        Row {
            case: "an inline policy allowing every action of that service on every resource",
            name: "wildcard-allow",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Allow", "kinesis:*", Resource::Everything)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: true,
        },
        Row {
            case: "an attached managed policy allowing the write",
            name: "managed-allow",
            vendor: Vendor::Kinesis,
            held: true,
            inline: None,
            attached: Some(vec![("Allow", PUT_RECORD, Resource::OwnStream)]),
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: true,
        },
        // The recorded case: the role is assumable by CloudWatch Logs and allowed nothing.
        Row {
            case: "a role carrying no identity policy at all",
            name: "no-policy",
            vendor: Vendor::Kinesis,
            held: true,
            inline: None,
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "an inline policy allowing the write on ANOTHER stream",
            name: "other-resource",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Allow", PUT_RECORD, Resource::AnotherStream)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "an inline policy allowing only the batch action",
            name: "sibling-action",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Allow", PUT_RECORDS, Resource::OwnStream)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "an inline policy allowing the OTHER vendor's write on every resource",
            name: "other-vendor-action",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Allow", FIREHOSE_PUT_RECORD, Resource::Everything)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "a grant and an explicit deny of the same write",
            name: "allow-and-deny",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![
                ("Allow", PUT_RECORD, Resource::OwnStream),
                ("Deny", PUT_RECORD, Resource::OwnStream),
            ]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "the destination stream's own resource policy granting the role the write",
            name: "stream-grants",
            vendor: Vendor::Kinesis,
            held: true,
            inline: None,
            attached: None,
            stream_grants: true,
            governs: Governs::TheFiltersOwnRole,
            served: true,
        },
        Row {
            case: "an explicit deny beside the stream's own grant of the write",
            name: "stream-grants-role-denies",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Deny", PUT_RECORD, Resource::OwnStream)]),
            attached: None,
            stream_grants: true,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        // A role this account's IAM holds NOTHING under is refused before its permissions are
        // asked about at all — there is no role to assume and no document to read — so it is no
        // row of this suite; that refusal is
        // `logs_delivery_role_resolution_and_scope.rs`.
        // The OTHER streaming vendor: its own write action is what its role needs, and its own
        // kind is what the refusal names.
        Row {
            case: "a Firehose destination whose role allows that vendor's write on it",
            name: "firehose-allow",
            vendor: Vendor::Firehose,
            held: true,
            inline: Some(vec![("Allow", FIREHOSE_PUT_RECORD, Resource::OwnStream)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: true,
        },
        Row {
            case: "a Firehose destination whose role allows nothing",
            name: "firehose-no-policy",
            vendor: Vendor::Firehose,
            held: true,
            inline: None,
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "a Firehose destination whose role allows the Kinesis write on every resource",
            name: "firehose-kinesis-action",
            vendor: Vendor::Firehose,
            held: true,
            inline: Some(vec![("Allow", PUT_RECORD, Resource::Everything)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheFiltersOwnRole,
            served: false,
        },
        Row {
            case: "a logical destination whose own role allows the write on its target",
            name: "logical-allows",
            vendor: Vendor::Kinesis,
            held: true,
            inline: Some(vec![("Allow", PUT_RECORD, Resource::OwnStream)]),
            attached: None,
            stream_grants: false,
            governs: Governs::TheLogicalDestinationsRole,
            served: true,
        },
        Row {
            case: "a logical destination whose own role allows nothing",
            name: "logical-allows-nothing",
            vendor: Vendor::Kinesis,
            held: true,
            inline: None,
            attached: None,
            stream_grants: false,
            governs: Governs::TheLogicalDestinationsRole,
            served: false,
        },
    ]
}

/// One row's policy document, with each statement's resource resolved against the row's own
/// destination.
fn resolved(
    statements: &[(&'static str, &'static str, Resource)],
    vendor: Vendor,
    name: &str,
) -> String {
    let written: Vec<(&str, &str, String)> = statements
        .iter()
        .map(|(effect, action, resource)| (*effect, *action, resource.arn(vendor, name)))
        .collect();
    identity_policy(&written)
}

/// Which rule withheld a refused row's test delivery: a row whose role carries an explicit `Deny`
/// is refused BY that deny, whatever else any document states, and every other refused row by
/// IAM's default deny — nothing readable grants the write.
fn reason(row: &Row) -> String {
    let denied = row
        .inline
        .iter()
        .flatten()
        .chain(row.attached.iter().flatten())
        .any(|(effect, _, _)| *effect == "Deny");
    if denied {
        IDENTITY_POLICY_EXPLICIT_DENY.to_string()
    } else {
        no_identity_policy_allows(row.vendor.write_action())
    }
}

/// RULE: a put configures a filter against a stream destination only where the test delivery it
/// validates the destination with is authorized under the configured role — by that role's own
/// permissions or by the stream's own resource policy — and refuses every configuration nothing
/// allows that write to, naming the kind of stream it could not deliver to and storing nothing.
#[tokio::test]
async fn a_subscription_filter_is_configured_only_where_its_test_delivery_is_authorized() {
    let aws = Emulator::new();
    for row in rows() {
        let case = row.case;
        let group = format!("/aws/emulator/{}", row.name);
        let role = row.name.to_string();
        let target = row.vendor.destination(row.name);

        // The destination itself, where this emulator holds that vendor: a Kinesis stream is
        // created and polled to ACTIVE, and presents the ARN Kinesis itself reports for it.
        if row.vendor == Vendor::Kinesis {
            let reported = aws
                .active_stream(case, &format!("stream-{}", row.name))
                .await;
            assert_eq!(
                reported, target,
                "case {case:?}: the stream's own ARN is derived from its name, got {reported}"
            );
        }
        if row.held {
            aws.iam_ok(
                case,
                "CreateRole",
                &[
                    ("RoleName", role.clone()),
                    ("AssumeRolePolicyDocument", trust()),
                ],
            )
            .await;
            if let Some(statements) = &row.inline {
                let document = resolved(statements, row.vendor, row.name);
                aws.iam_ok(
                    case,
                    "PutRolePolicy",
                    &[
                        ("RoleName", role.clone()),
                        ("PolicyName", "delivery".to_string()),
                        ("PolicyDocument", document),
                    ],
                )
                .await;
            }
            if let Some(statements) = &row.attached {
                let document = resolved(statements, row.vendor, row.name);
                aws.iam_ok(
                    case,
                    "CreatePolicy",
                    &[("PolicyName", role.clone()), ("PolicyDocument", document)],
                )
                .await;
                aws.iam_ok(
                    case,
                    "AttachRolePolicy",
                    &[("RoleName", role.clone()), ("PolicyArn", policy_arn(&role))],
                )
                .await;
            }
        }
        if row.stream_grants {
            aws.kinesis_ok(
                case,
                "PutResourcePolicy",
                &json!({
                    "ResourceARN": &target,
                    "Policy": stream_policy(&target, &role_arn(&role)),
                }),
            )
            .await;
        }
        aws.logs_ok(case, "CreateLogGroup", &json!({"logGroupName": &group}))
            .await;

        // What the filter names as its destination, and the role it carries: a stream named
        // directly is written to under the filter's own role, while a logical destination is
        // written to under the role that destination carries.
        let (destination, filter_role) = match row.governs {
            Governs::TheFiltersOwnRole => (target.clone(), Some(role_arn(&role))),
            Governs::TheLogicalDestinationsRole => {
                // `PutDestination` validates the target it is handed by test-delivering to it
                // UNDER this very role, so the destination is created with a CONFIGURING grant
                // in force and that grant is withdrawn immediately afterwards: what the filter
                // put below is decided by is the row's own documents. A role the write is not
                // allowed under cannot create a destination at all, which is the neighbouring
                // `logs_delivery_role_resolution_and_scope.rs` suite's rule.
                let configuring =
                    resolved(&[("Allow", PUT_RECORD, Resource::OwnStream)], row.vendor, row.name);
                aws.iam_ok(
                    case,
                    "PutRolePolicy",
                    &[
                        ("RoleName", role.clone()),
                        ("PolicyName", CONFIGURING_POLICY.to_string()),
                        ("PolicyDocument", configuring),
                    ],
                )
                .await;
                let created = aws
                    .logs_ok(
                        case,
                        "PutDestination",
                        &json!({
                            "destinationName": row.name,
                            "targetArn": &target,
                            "roleArn": role_arn(&role),
                        }),
                    )
                    .await;
                let destination_arn = created["destination"]["arn"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the destination reports its ARN, got {created}")
                    })
                    .to_string();
                aws.logs_ok(
                    case,
                    "PutDestinationPolicy",
                    &json!({
                        "destinationName": row.name,
                        "accessPolicy": access_policy(&destination_arn),
                    }),
                )
                .await;
                aws.iam_ok(
                    case,
                    "DeleteRolePolicy",
                    &[
                        ("RoleName", role.clone()),
                        ("PolicyName", CONFIGURING_POLICY.to_string()),
                    ],
                )
                .await;
                (destination_arn, None)
            }
        };

        let mut put = json!({
            "logGroupName": &group,
            "filterName": FILTER,
            "filterPattern": PATTERN,
            "destinationArn": &destination,
        });
        if let Some(filter_role) = &filter_role {
            put["roleArn"] = json!(filter_role);
        }
        let (status, body) = aws.logs("PutSubscriptionFilter", &put).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the put to be served, got {status} {body}"
            );
            let held = aws.held_filters(case, &group).await;
            assert_eq!(
                (
                    held.len(),
                    held.first()
                        .and_then(|filter| filter["filterName"].as_str()),
                    held.first()
                        .and_then(|filter| filter["destinationArn"].as_str()),
                ),
                (1, Some(FILTER), Some(destination.as_str())),
                "case {case:?}: the group holds the filter the put configured, got {held:?}"
            );
            continue;
        }

        let expected = undeliverable(
            row.vendor.kind(),
            row.name,
            row.vendor.write_action(),
            &target,
            &reason(&row),
        );
        assert_eq!(
            status, 400,
            "case {case:?}: expected the put to be refused, got {status} {body}"
        );
        assert_eq!(
            (error_code(&body).as_str(), body["message"].as_str()),
            (INVALID_PARAMETER, Some(expected.as_str())),
            "case {case:?}: expected {INVALID_PARAMETER} {expected:?}, got {body}"
        );
        let held = aws.held_filters(case, &group).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a refused put stores no filter, got {held:?}"
        );
    }
}

/// RULE: the verdict is read from CURRENT state at every put, so the SAME configuration that was
/// refused while nothing allowed the test delivery is configured once the role is granted the
/// write — and a filter already configured stays configured when the grant is taken away again,
/// the put being the only thing that validates the destination.
#[tokio::test]
async fn a_refused_configuration_is_served_once_the_role_is_granted_the_write() {
    let case = "the same put before and after the role is granted the write";
    let aws = Emulator::new();
    let group = "/aws/emulator/granted";
    let stream = "stream-granted";
    let role = "granted-delivery";

    let arn = aws.active_stream(case, stream).await;
    aws.iam_ok(
        case,
        "CreateRole",
        &[
            ("RoleName", role.to_string()),
            ("AssumeRolePolicyDocument", trust()),
        ],
    )
    .await;
    aws.logs_ok(case, "CreateLogGroup", &json!({"logGroupName": group}))
        .await;

    let put = json!({
        "logGroupName": group,
        "filterName": FILTER,
        "filterPattern": PATTERN,
        "destinationArn": &arn,
        "roleArn": role_arn(role),
    });

    // Nothing allows the write yet: the put is refused — naming the session, the write and the
    // stream — and the group holds no filter.
    let expected = undeliverable(
        Vendor::Kinesis.kind(),
        role,
        PUT_RECORD,
        &arn,
        &no_identity_policy_allows(PUT_RECORD),
    );
    let (status, body) = aws.logs("PutSubscriptionFilter", &put).await;
    assert_eq!(
        (status, error_code(&body).as_str(), body["message"].as_str()),
        (400, INVALID_PARAMETER, Some(expected.as_str())),
        "case {case:?}: expected the ungranted put to be refused, got {status} {body}"
    );
    assert!(
        aws.held_filters(case, group).await.is_empty(),
        "case {case:?}: the refused put stores no filter"
    );

    // The grant, as a client writes one: the role may now put a record on that stream.
    aws.iam_ok(
        case,
        "PutRolePolicy",
        &[
            ("RoleName", role.to_string()),
            ("PolicyName", "delivery".to_string()),
            (
                "PolicyDocument",
                identity_policy(&[("Allow", PUT_RECORD, arn.clone())]),
            ),
        ],
    )
    .await;

    // The identical call now configures the filter.
    let (status, body) = aws.logs("PutSubscriptionFilter", &put).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the granted put to be served, got {status} {body}"
    );
    let held = aws.held_filters(case, group).await;
    assert_eq!(
        (
            held.len(),
            held.first().and_then(|filter| filter["roleArn"].as_str()),
        ),
        (1, Some(role_arn(role).as_str())),
        "case {case:?}: the group holds the filter as configured, got {held:?}"
    );

    // Taking the grant away does not unconfigure it: only a put validates the destination.
    aws.iam_ok(
        case,
        "DeleteRolePolicy",
        &[
            ("RoleName", role.to_string()),
            ("PolicyName", "delivery".to_string()),
        ],
    )
    .await;
    let held = aws.held_filters(case, group).await;
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: the stored filter outlives the grant, got {held:?}"
    );
}
