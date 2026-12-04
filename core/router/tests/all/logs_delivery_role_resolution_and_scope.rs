// SPDX-License-Identifier: CC0-1.0

//! A delivery role is RESOLVED in IAM, assumed FOR the resource being configured, and allowed
//! the write — or the put that names it is refused.
//!
//! RULE: both puts that configure a delivery under a caller-named role — `PutSubscriptionFilter`
//! for a log group's filter and `PutDestination` for a logical destination's target — validate
//! that wiring while they configure it, by assuming the role and test-delivering one message to
//! the stream under it. So each put is served only where IAM answers all three of: it HOLDS a
//! role under the name the ARN carries; the trust document that role carries lets CloudWatch Logs
//! assume it FOR the resource the configuration is for (the log group the filter delivers from,
//! the destination the target is configured under), the `aws:SourceArn` / `aws:SourceAccount`
//! keys the service publishes with that assume included; and the permissions in force on the
//! role, or the target's own resource policy, allow the destination service's record write on the
//! target. Anything else is a configuration whose test message could never be delivered, so it is
//! refused with `InvalidParameterException` and nothing is stored.
//!
//! The two puts word that refusal as their own API does: `PutSubscriptionFilter` names the kind of
//! stream its test message could not be put on — and, where the write itself was judged and
//! refused, the authorization answer it was refused with — while `PutDestination` names the
//! destination it could not deliver to.
//!
//! This suite needs CloudWatch Logs, IAM and Kinesis on one engine — CloudWatch Logs reaches IAM
//! and the destination through the in-process callback, so a single-service router has neither to
//! ask — which is why it lives here rather than in the CloudWatch Logs crate. The neighbouring
//! `logs_subscription_filter_role_trust.rs` drives the same rule over WHICH PRINCIPAL a trust
//! document names; this one drives whether the role is there at all, which resource the trust is
//! narrowed to, and what the role is allowed to write.
//!
//! The rows differ along what the rule generalises over: whether IAM holds the role; which
//! condition key the trust document narrows the assume by (`aws:SourceArn`, `aws:SourceAccount`),
//! which resource that key names (this log group under either of its two ARN forms, this
//! destination, another log group, another account), the operator it is written under, and which
//! resource the role's own permissions allow the record write on (this target, another stream, any
//! resource, none at all).

use std::sync::Arc;

use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the one every ARN names.
const REGION: &str = "us-west-2";

/// The filter every row configures on its own log group.
const FILTER: &str = "to-stream";

/// The stream every row configures its delivery to.
const TARGET: &str = "role-scope-target";

/// A second stream, named by the permissions policy of the row whose role is allowed the write
/// somewhere else.
const OTHER_STREAM: &str = "role-scope-other";

/// A log group no row's filter is put on, named by the trust document of the row whose assume is
/// narrowed to another log group.
const OTHER_GROUP: &str = "/aws/emulator/role-scope-other-group";

/// An account no row is called in, named by the trust document of the row whose assume is narrowed
/// to another account. Twelve digits, as an account id is.
const OTHER_ACCOUNT: &str = "210987654321";

/// The refusal both puts answer a delivery they could not validate with.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The three services this suite exercises, mounted on one engine exactly as the router mounts
/// them, with request authentication off: each call carries a credential scope (which is what
/// names the Region) without a computed signature.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`. The signature is
/// never checked: this router runs with authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// Send one request and answer its status with the body as text.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: Option<&str>,
    body: String,
) -> (u16, String) {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type);
    if let Some(target) = target {
        request = request.header("x-amz-target", target);
    }
    let request = request
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Drive one `awsQuery` IAM action that must succeed: `POST /` with the parameters in the form
/// body. Every value here is free of `&`, `=`, `+` and `%`, so it needs no escaping.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, parameters: &[(&str, &str)]) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in parameters {
        body.push_str(&format!("&{key}={value}"));
    }
    let (status, answered) = send(
        router,
        "iam",
        "application/x-www-form-urlencoded",
        None,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must succeed, got {status} {answered}"
    );
}

/// Drive one CloudWatch Logs operation, answering its status and parsed body.
async fn logs(
    router: &MultiServiceRouter,
    operation: &str,
    body: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let (status, text) = send(
        router,
        "logs",
        "application/x-amz-json-1.1",
        Some(&format!("Logs_20140328.{operation}")),
        body.to_string(),
    )
    .await;
    let parsed = if text.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
    };
    (status, parsed)
}

/// One CloudWatch Logs operation that must succeed.
async fn logs_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &serde_json::Value,
) -> serde_json::Value {
    let (status, parsed) = logs(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: logs {operation} must succeed, got {status} {parsed}"
    );
    parsed
}

/// The wire error code of an awsJson error body (`__type`, which may carry a namespace).
fn error_code(body: &serde_json::Value) -> String {
    let raw = body["__type"].as_str().unwrap_or_default();
    raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string()
}

/// Drive one Kinesis operation that must succeed, answering its parsed body.
async fn kinesis(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &serde_json::Value,
) -> serde_json::Value {
    let (status, text) = send(
        router,
        "kinesis",
        "application/x-amz-json-1.1",
        Some(&format!("Kinesis_20131202.{operation}")),
        body.to_string(),
    )
    .await;
    let parsed: serde_json::Value = if text.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: kinesis {operation} must succeed, got {status} {parsed}"
    );
    parsed
}

/// The status a Kinesis stream reports once it can take a record.
const STREAM_ACTIVE: &str = "ACTIVE";

/// How long a stream is waited on, and how often it is looked at. The deadline is generous: it is
/// not a limit any case tests, only room for a loaded host.
const ACTIVE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
/// See [`ACTIVE_DEADLINE`].
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// A one-shard Kinesis stream the test delivery can be made to: both puts VALIDATE the stream they
/// are handed by writing one record to it, so the stream has to be there and usable before any row
/// runs.
///
/// The CONDITION is what is waited for rather than a span of the clock: a create arms a transition
/// the emulator's clock owes, and this looks again until the stream reports it has been made or
/// [`ACTIVE_DEADLINE`] has passed.
async fn usable_stream(router: &MultiServiceRouter, stream: &str) {
    kinesis(
        router,
        stream,
        "CreateStream",
        &serde_json::json!({"StreamName": stream, "ShardCount": 1}),
    )
    .await;
    let deadline = std::time::Instant::now() + ACTIVE_DEADLINE;
    loop {
        let summary = kinesis(
            router,
            stream,
            "DescribeStreamSummary",
            &serde_json::json!({"StreamName": stream}),
        )
        .await;
        let status = summary["StreamDescriptionSummary"]["StreamStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status == STREAM_ACTIVE {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the stream {stream:?} must reach {STREAM_ACTIVE}, it reports {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// This account, as every ARN below names it.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The IAM role ARN of this account that `name` names. An IAM ARN carries no Region.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", account())
}

/// The ARN of the Kinesis data stream `name`.
fn stream_arn(name: &str) -> String {
    format!("arn:aws:kinesis:{REGION}:{}:stream/{name}", account())
}

/// The ARN of the log group `name`, with the trailing `:*` that covers its streams when
/// `wildcard_suffix` is set — the two forms the `arn` and `logGroupArn` members of one log group
/// carry. Source: `LogGroup$arn` ("this version of the ARN includes a trailing :* after the log
/// group name") and `LogGroup$logGroupArn`.
fn log_group_arn(name: &str, wildcard_suffix: bool) -> String {
    let suffix = if wildcard_suffix { ":*" } else { "" };
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{name}{suffix}",
        account()
    )
}

/// The ARN `PutDestination` derives for the logical destination `name`. Source:
/// `TagResource$resourceArn` — "The ARN format of a destination is
/// arn:aws:logs:Region:account-id:destination:destination-name".
fn destination_arn(name: &str) -> String {
    format!("arn:aws:logs:{REGION}:{}:destination:{name}", account())
}

/// A trust document admitting this service's principal, carrying `condition` as its statement's
/// `Condition` element (`""` for a statement with none).
fn trust(condition: &str) -> String {
    let element = if condition.is_empty() {
        String::new()
    } else {
        format!(",\"Condition\":{condition}")
    };
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"logs.amazonaws.com\"}},\
         \"Action\":\"sts:AssumeRole\"{element}}}]}}"
    )
}

/// A permissions policy allowing the record write on `resource`. Source: `PutDestination$roleArn` —
/// "grants CloudWatch Logs permissions to call the Amazon Kinesis PutRecord operation on the
/// destination stream".
fn delivery_policy(resource: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":\"kinesis:PutRecord\",\"Resource\":\"{resource}\"}}]}}"
    )
}

/// One row: what IAM holds for the row's role, and whether each put that names it is served.
struct Row {
    case: &'static str,
    /// Names this row's role, log group and logical destination, so no row collides with another.
    name: &'static str,
    /// The trust document the role is created with, or `None` for a role IAM holds nothing under.
    trust: Option<String>,
    /// The permissions policy attached to the role, or `None` for a role carrying none.
    permissions: Option<String>,
    /// Whether the filter put must configure the filter.
    filter_configured: bool,
    /// For a row whose filter put is REFUSED, whether what refused it is the WRITE the role is not
    /// allowed to make (the role is one this service may assume for the log group, so the
    /// destination's own service answered the authorization question) rather than the ASSUME it
    /// could not make at all. Unread for a row whose filter put is served.
    filter_refused_by_the_write: bool,
    /// Whether the destination put must configure the destination.
    destination_configured: bool,
}

fn rows() -> Vec<Row> {
    vec![
        // The recorded case for the role nothing holds: a put naming a role that has not been
        // created is refused by both puts.
        Row {
            case: "a role IAM holds nothing under",
            name: "absent",
            trust: None,
            permissions: None,
            filter_configured: false,
            filter_refused_by_the_write: false,
            destination_configured: false,
        },
        Row {
            case: "a role trusted unconditionally and allowed the write on the target",
            name: "plain",
            trust: Some(trust("")),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: true,
            filter_refused_by_the_write: false,
            destination_configured: true,
        },
        Row {
            case: "a role carrying no permissions policy at all",
            name: "no-permissions",
            trust: Some(trust("")),
            permissions: None,
            filter_configured: false,
            filter_refused_by_the_write: true,
            destination_configured: false,
        },
        // The recorded case for the mis-scoped permissions: the write is allowed somewhere else,
        // so the test delivery to THIS target could not be made.
        Row {
            case: "a role allowed the write on another stream only",
            name: "other-stream",
            trust: Some(trust("")),
            permissions: Some(delivery_policy(&stream_arn(OTHER_STREAM))),
            filter_configured: false,
            filter_refused_by_the_write: true,
            destination_configured: false,
        },
        Row {
            case: "a role allowed the write on any resource",
            name: "wildcard-resource",
            trust: Some(trust("")),
            permissions: Some(delivery_policy("*")),
            filter_configured: true,
            filter_refused_by_the_write: false,
            destination_configured: true,
        },
        // The resource the assume is made FOR differs between the two puts, so a trust narrowed to
        // one of them serves that put and refuses the other.
        Row {
            case: "a trust narrowed to this log group by the ARN form carrying the wildcard",
            name: "group-wildcard-arn",
            trust: Some(trust(&format!(
                "{{\"ArnLike\":{{\"aws:SourceArn\":\"{}\"}}}}",
                log_group_arn("/aws/emulator/group-wildcard-arn", true)
            ))),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: true,
            filter_refused_by_the_write: false,
            destination_configured: false,
        },
        Row {
            case: "a trust narrowed to this log group by the ARN form without the wildcard",
            name: "group-bare-arn",
            trust: Some(trust(&format!(
                "{{\"StringEquals\":{{\"aws:SourceArn\":\"{}\"}}}}",
                log_group_arn("/aws/emulator/group-bare-arn", false)
            ))),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: true,
            filter_refused_by_the_write: false,
            destination_configured: false,
        },
        // The recorded case for the narrowed trust: the role is trusted for another log group, so
        // the filter put on THIS one names a role this service could not assume for it.
        Row {
            case: "a trust narrowed to another log group",
            name: "other-group",
            trust: Some(trust(&format!(
                "{{\"ArnLike\":{{\"aws:SourceArn\":\"{}\"}}}}",
                log_group_arn(OTHER_GROUP, true)
            ))),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: false,
            filter_refused_by_the_write: false,
            destination_configured: false,
        },
        Row {
            case: "a trust narrowed to this logical destination",
            name: "destination-scoped",
            trust: Some(trust(&format!(
                "{{\"StringEquals\":{{\"aws:SourceArn\":\"{}\"}}}}",
                destination_arn("dst-destination-scoped")
            ))),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: false,
            filter_refused_by_the_write: false,
            destination_configured: true,
        },
        Row {
            case: "a trust narrowed to this account",
            name: "this-account",
            trust: Some(trust(&format!(
                "{{\"StringEquals\":{{\"aws:SourceAccount\":\"{}\"}}}}",
                engine::emulator_account_id()
            ))),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: true,
            filter_refused_by_the_write: false,
            destination_configured: true,
        },
        Row {
            case: "a trust narrowed to another account",
            name: "other-account",
            trust: Some(trust(&format!(
                "{{\"StringEquals\":{{\"aws:SourceAccount\":\"{OTHER_ACCOUNT}\"}}}}"
            ))),
            permissions: Some(delivery_policy(&stream_arn(TARGET))),
            filter_configured: false,
            filter_refused_by_the_write: false,
            destination_configured: false,
        },
    ]
}

/// The log group this row's filter is put on.
fn group_of(row: &Row) -> String {
    format!("/aws/emulator/{}", row.name)
}

/// The logical destination this row's `PutDestination` configures.
fn destination_of(row: &Row) -> String {
    format!("dst-{}", row.name)
}

/// The sentence `PutSubscriptionFilter` refuses a delivery whose test message it could not even
/// ATTEMPT with — the role is one it could not assume, so no service answered anything about the
/// write: fixed text whose one variable part is the KIND of stream the filter names.
fn stream_refusal() -> String {
    "Could not deliver test message to specified Kinesis stream. Check if the given Kinesis \
     stream is in ACTIVE state."
        .to_string()
}

/// The name of the session a write to a subscription destination is made as: a role is acted as
/// through a session, which is the identity an authorization refusal of the write is about.
const DELIVERY_SESSION: &str = "CloudWatchLogsSubscriptionDelivery";

/// The sentence `PutSubscriptionFilter` refuses a delivery the role may be assumed for but is NOT
/// ALLOWED with: the delivery it could not make, then the authorization answer — the session the
/// write is made as for the role NAMED `role`, the action the stream's own service authorizes the
/// write under, the stream the record was to be put on, and IAM's default deny, nothing readable
/// granting the write.
fn withheld_write_refusal(role: &str) -> String {
    format!(
        "Could not deliver test message to specified Kinesis stream. User: arn:aws:sts::{}:\
         assumed-role/{role}/{DELIVERY_SESSION} is not authorized to perform: kinesis:PutRecord \
         on resource: {} because no identity-based policy allows the kinesis:PutRecord action",
        engine::emulator_account_id(),
        stream_arn(TARGET)
    )
}

/// The sentence `PutDestination` refuses a destination it could not validate with: fixed text for
/// the class, naming neither the target nor the role.
const DESTINATION_REFUSAL: &str =
    "Could not deliver test message to specified destination. Check if the destination is valid.";

/// The filter names the log group holds, in the order it reports them.
async fn held_filters(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<String> {
    let held = logs_ok(
        router,
        case,
        "DescribeSubscriptionFilters",
        &serde_json::json!({"logGroupName": group}),
    )
    .await;
    held["subscriptionFilters"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|filter| filter["filterName"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The destination names the account holds under `prefix`.
async fn held_destinations(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let described = logs_ok(
        router,
        case,
        "DescribeDestinations",
        &serde_json::json!({"DestinationNamePrefix": prefix}),
    )
    .await;
    described["destinations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|destination| {
            destination["destinationName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_delivery_is_configured_only_under_a_role_iam_holds_admits_and_allows() {
    let router = emulator();
    let rows = rows();

    // Both streams exist and are usable before any row runs, so the only thing deciding a row is
    // what IAM holds for its role.
    usable_stream(&router, TARGET).await;
    usable_stream(&router, OTHER_STREAM).await;

    for row in &rows {
        if let Some(document) = &row.trust {
            iam(
                &router,
                row.case,
                "CreateRole",
                &[
                    ("RoleName", row.name),
                    ("AssumeRolePolicyDocument", document.as_str()),
                ],
            )
            .await;
        }
        if let Some(document) = &row.permissions {
            iam(
                &router,
                row.case,
                "PutRolePolicy",
                &[
                    ("RoleName", row.name),
                    ("PolicyName", "delivery"),
                    ("PolicyDocument", document.as_str()),
                ],
            )
            .await;
        }
        logs_ok(
            &router,
            row.case,
            "CreateLogGroup",
            &serde_json::json!({"logGroupName": group_of(row)}),
        )
        .await;
    }

    for row in &rows {
        let case = row.case;
        let group = group_of(row);

        // The filter's own `roleArn`: the assume is made for the LOG GROUP the filter delivers
        // from.
        let (status, answered) = logs(
            &router,
            "PutSubscriptionFilter",
            &serde_json::json!({
                "logGroupName": group,
                "filterName": FILTER,
                "filterPattern": "",
                "destinationArn": stream_arn(TARGET),
                "roleArn": role_arn(row.name),
            }),
        )
        .await;
        if row.filter_configured {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the filter put to be accepted, got {status} {answered}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the filter put to be refused, got {status} {answered}"
            );
            let code = error_code(&answered);
            assert_eq!(
                code, INVALID_PARAMETER,
                "case {case:?}: expected {INVALID_PARAMETER} from the filter put, got {code} \
                 {answered}"
            );
            let expected = if row.filter_refused_by_the_write {
                withheld_write_refusal(row.name)
            } else {
                stream_refusal()
            };
            assert_eq!(
                answered["message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?} from the filter put, got {answered}"
            );
        }
        let held = held_filters(&router, case, &group).await;
        let expected: Vec<String> = if row.filter_configured {
            vec![FILTER.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            held, expected,
            "case {case:?}: expected the group to hold {expected:?}, got {held:?}"
        );

        // The same rule over the other put that names a role this service delivers under, whose
        // assume is made for the DESTINATION it configures.
        let destination = destination_of(row);
        let (status, answered) = logs(
            &router,
            "PutDestination",
            &serde_json::json!({
                "destinationName": destination,
                "targetArn": stream_arn(TARGET),
                "roleArn": role_arn(row.name),
            }),
        )
        .await;
        if row.destination_configured {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the destination put to be accepted, got {status} \
                 {answered}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the destination put to be refused, got {status} \
                 {answered}"
            );
            let code = error_code(&answered);
            assert_eq!(
                code, INVALID_PARAMETER,
                "case {case:?}: expected {INVALID_PARAMETER} from the destination put, got \
                 {code} {answered}"
            );
            assert_eq!(
                answered["message"].as_str(),
                Some(DESTINATION_REFUSAL),
                "case {case:?}: expected {DESTINATION_REFUSAL:?} from the destination put, got \
                 {answered}"
            );
        }
        let held = held_destinations(&router, case, &destination).await;
        let expected: Vec<String> = if row.destination_configured {
            vec![destination.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(
            held, expected,
            "case {case:?}: expected the account to hold {expected:?}, got {held:?}"
        );
    }
}
