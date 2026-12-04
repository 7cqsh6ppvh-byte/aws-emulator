// SPDX-License-Identifier: CC0-1.0

//! What `PutSubscriptionFilter` TELLS a client whose delivery role may not write to the
//! destination it named.
//!
//! RULE: the refusal of a configuration whose test delivery a document in force withheld carries
//! the authorization answer that withheld it — the sentence opens with the delivery this service
//! could not make and then states, as the service that owns the destination states one, the
//! session the write is made as (a role is acted as through a session, so the identity is
//! `arn:aws:sts::<account>:assumed-role/<role name>/<session>` of the governing `roleArn`), the
//! action that service authorizes the write under (`kinesis:PutRecord` for a data stream, its
//! Firehose sibling for a delivery stream — `PutDestination$roleArn`, "grants CloudWatch Logs
//! permissions to call the Amazon Kinesis PutRecord operation on the destination stream"), the
//! destination resource the record was to be put on, and which of the documents in force withheld
//! it. The stream-state wording — the answer a RETRY resolves — is reserved for a stream that is
//! not usable, so a client reading the refusal can tell a destination still coming up from a role
//! that is missing the write. Either way the refused put stores nothing.
//!
//! The rows differ along what the rule generalises over: WHICH document withheld the write (no
//! readable grant anywhere, an explicit deny in the role's own document, an explicit deny in the
//! destination's own resource policy), the FORM of the role the session is named from (a role at
//! the account root, one held under a path), and the VENDOR that owns the destination, which
//! decides both the action the refusal names and the resource it names.
//!
//! The neighbouring `logs_subscription_filter_test_delivery_authorization.rs` grades WHICH
//! configurations that rule serves and refuses; this one grades what the refusal SAYS. It needs
//! CloudWatch Logs, IAM and Kinesis on one engine, CloudWatch Logs reaching IAM and the
//! destination over the in-process callback, which is why it lives here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::STREAM_ACTIVE;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::form_encode;

/// The Region every request here is signed for, and the one every ARN below names.
const REGION: &str = "us-west-2";

/// The class a put refuses a configuration whose test delivery could not be made with.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The name of the session a write to a subscription destination is made as, which is the identity
/// the refusal names. Stated here independently of the crate under test.
const DELIVERY_SESSION: &str = "CloudWatchLogsSubscriptionDelivery";

/// The actions the two streaming vendors authorize the write of one record under. Source:
/// `PutDestination$roleArn` — "grants CloudWatch Logs permissions to call the Amazon Kinesis
/// PutRecord operation on the destination stream" — and its Firehose sibling.
const PUT_RECORD: &str = "kinesis:PutRecord";
const FIREHOSE_PUT_RECORD: &str = "firehose:PutRecord";

/// The filter every row configures, and the pattern it carries.
const FILTER: &str = "reports";
const PATTERN: &str = "\"REPORT RequestId\"";

/// How long a wait for a stream to report itself usable is given, and how often it looks again.
/// Generous on purpose: what a row needs is the CONDITION that the stream can take a record, never
/// how fast the host reaches it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The three services this rule spans, on ONE shared engine, with request authentication off: each
/// call carries a credential scope (which is what names the Region) without a computed signature.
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

    /// Send one request to the service `signing_name` serves, answering its status and body text.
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

    /// Create the Kinesis data stream `name` and wait until it reports itself usable, answering the
    /// `StreamARN` Kinesis itself reports for it. The CONDITION is what is waited for, never a span
    /// of the clock.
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

/// The trust document every role here carries: CloudWatch Logs may assume it, so every row gets
/// past the assume and is decided by what the role is ALLOWED.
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

/// One identity-based document with a single statement over one action and one resource.
fn identity_policy(effect: &str, action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": effect, "Action": action, "Resource": resource}],
    })
    .to_string()
}

/// A resource-based document for a Kinesis data stream that DENIES `role_arn` the record write on
/// it — the document shape `kinesis:PutResourcePolicy` attaches to a stream.
fn stream_denial(stream_arn: &str, role_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "no-cwl-delivery",
            "Effect": "Deny",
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

/// The IAM role ARN of this account that `name` names under `path` (`"/"` at the account root).
/// An IAM ARN carries no Region.
fn role_arn(path: &str, name: &str) -> String {
    format!(
        "arn:aws:iam::{}:role{path}{name}",
        engine::emulator_account_id()
    )
}

/// The ARN of the session that role is acted as: the role's own NAME whatever path IAM holds it
/// under, and the session this service opens.
fn session_arn(name: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{name}/{DELIVERY_SESSION}",
        engine::emulator_account_id()
    )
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

    /// The action this vendor's own service authorizes the write of one record under.
    fn write_action(self) -> &'static str {
        match self {
            Self::Kinesis => PUT_RECORD,
            Self::Firehose => FIREHOSE_PUT_RECORD,
        }
    }

    /// How a refusal names this kind of stream.
    fn kind(self) -> &'static str {
        match self {
            Self::Kinesis => "Kinesis",
            Self::Firehose => "Firehose",
        }
    }
}

/// Which of the documents in force withheld the write, and the clause the answer closes with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Withheld {
    /// Nothing readable grants it: IAM's default deny, which names the action nothing granted.
    Default,
    /// An explicit `Deny` in one of the role's own documents.
    RoleDeny,
    /// An explicit `Deny` in the policy the destination resource itself carries.
    DestinationDeny,
}

impl Withheld {
    /// The reason clause the authorization answer closes with.
    fn clause(self, action: &str) -> String {
        match self {
            Self::Default => format!("because no identity-based policy allows the {action} action"),
            Self::RoleDeny => "with an explicit deny in an identity-based policy".to_string(),
            Self::DestinationDeny => "with an explicit deny in a resource-based policy".to_string(),
        }
    }
}

/// One row: the role the filter names, what the documents in force state, and which rule the
/// refusal must name.
struct Row {
    case: &'static str,
    /// The row's own suffix: its role, stream and log group are named from it, so no row collides
    /// with another.
    name: &'static str,
    vendor: Vendor,
    /// The IAM path the role is held under (`"/"` at the account root), which the session the
    /// refusal names carries none of.
    path: &'static str,
    /// The single statement of the role's own inline document, if it carries one.
    inline: Option<(&'static str, &'static str)>,
    /// Whether the destination's own resource policy DENIES the role the write.
    destination_denies: bool,
    withheld: Withheld,
}

fn rows() -> Vec<Row> {
    vec![
        // The recorded case: the role is assumable and granted nothing, the stream carries no
        // policy of its own, and the client is told which action to grant.
        Row {
            case: "a role granted nothing, on a stream carrying no policy",
            name: "granted-nothing",
            vendor: Vendor::Kinesis,
            path: "/",
            inline: None,
            destination_denies: false,
            withheld: Withheld::Default,
        },
        Row {
            case: "a role granted the write somewhere else only",
            name: "other-resource",
            vendor: Vendor::Kinesis,
            path: "/",
            inline: Some(("Allow", PUT_RECORD)),
            destination_denies: false,
            withheld: Withheld::Default,
        },
        Row {
            case: "a role whose own document denies the write",
            name: "role-denies",
            vendor: Vendor::Kinesis,
            path: "/",
            inline: Some(("Deny", PUT_RECORD)),
            destination_denies: false,
            withheld: Withheld::RoleDeny,
        },
        Row {
            case: "the destination's own policy denying the write, the role stating nothing",
            name: "stream-denies",
            vendor: Vendor::Kinesis,
            path: "/",
            inline: None,
            destination_denies: true,
            withheld: Withheld::DestinationDeny,
        },
        // The session the refusal names carries the role's NAME, never the path IAM holds it
        // under.
        Row {
            case: "a role granted nothing, held under a path",
            name: "under-a-path",
            vendor: Vendor::Kinesis,
            path: "/service-role/",
            inline: None,
            destination_denies: false,
            withheld: Withheld::Default,
        },
        // The OTHER streaming vendor: its own write action is what the refusal names, and its own
        // kind is the kind of stream it names.
        Row {
            case: "a Firehose destination whose role is granted nothing",
            name: "firehose-granted-nothing",
            vendor: Vendor::Firehose,
            path: "/",
            inline: None,
            destination_denies: false,
            withheld: Withheld::Default,
        },
    ]
}

/// RULE: a refused configuration's message names the session the write is made as, the action the
/// destination's service authorizes it under, the destination resource and the rule that withheld
/// it — and the group holds no filter afterwards.
#[tokio::test]
async fn a_withheld_test_delivery_is_refused_with_the_authorization_answer() {
    let aws = Emulator::new();
    for row in rows() {
        let case = row.case;
        let group = format!("/aws/lambda/{}", row.name);
        let destination = row.vendor.destination(row.name);

        // The destination itself, where this emulator holds that vendor: the stream is created and
        // waited for, so nothing about the stream's own state decides the row. Amazon Data Firehose
        // is not mounted, so its rows are decided by the authorization of the write alone.
        if row.vendor == Vendor::Kinesis {
            let reported = aws
                .active_stream(case, &format!("stream-{}", row.name))
                .await;
            assert_eq!(
                reported, destination,
                "case {case:?}: the stream's own ARN is derived from its name, got {reported}"
            );
        }

        aws.iam_ok(
            case,
            "CreateRole",
            &[
                ("RoleName", row.name.to_string()),
                ("Path", row.path.to_string()),
                ("AssumeRolePolicyDocument", trust()),
            ],
        )
        .await;
        if let Some((effect, action)) = row.inline {
            // A statement that names ANOTHER resource is what leaves this write ungranted, so the
            // allow rows name a stream this filter does not deliver to; a deny row names the one
            // it does.
            let resource = if effect == "Allow" {
                row.vendor.destination("elsewhere")
            } else {
                destination.clone()
            };
            aws.iam_ok(
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", row.name.to_string()),
                    ("PolicyName", "delivery".to_string()),
                    ("PolicyDocument", identity_policy(effect, action, &resource)),
                ],
            )
            .await;
        }
        if row.destination_denies {
            aws.kinesis_ok(
                case,
                "PutResourcePolicy",
                &json!({
                    "ResourceARN": &destination,
                    "Policy": stream_denial(&destination, &role_arn(row.path, row.name)),
                }),
            )
            .await;
        }
        aws.logs_ok(case, "CreateLogGroup", &json!({"logGroupName": &group}))
            .await;

        let (status, body) = aws
            .logs(
                "PutSubscriptionFilter",
                &json!({
                    "logGroupName": &group,
                    "filterName": FILTER,
                    "filterPattern": PATTERN,
                    "destinationArn": &destination,
                    "roleArn": role_arn(row.path, row.name),
                }),
            )
            .await;

        let action = row.vendor.write_action();
        let expected = format!(
            "Could not deliver test message to specified {} stream. User: {} is not authorized to \
             perform: {action} on resource: {destination} {}",
            row.vendor.kind(),
            session_arn(row.name),
            row.withheld.clause(action),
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
