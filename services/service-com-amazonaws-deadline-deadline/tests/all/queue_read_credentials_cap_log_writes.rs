// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a credential `AssumeQueueRoleForRead` vends can DO at the
//! endpoint of the service that holds a queue's job logs.
//!
//! RULE: the credentials this operation vends are "scoped down to have read-only access"
//! (`smithy_query(query="doc", shape="AssumeQueueRoleForRead")`), and a session's permissions
//! are the intersection of the role's identity-based policies and the session policies the
//! mint passed (`AssumeRoleRequest$Policy`) — so a call signed with them that WRITES is
//! refused by the service serving it even where the queue role itself allows that write, while
//! a call that reads is served. The refusal is that service's authorization refusal,
//! `AccessDeniedException`, naming the principal the credential speaks for, the action and the
//! resource the request addressed, and the session policy as the document that withheld the
//! grant; the write reaches no handler, so the stream holds no event it carried.
//!
//! Two services have to agree for that to hold — this one vends the credential and records
//! the scope it was capped with, CloudWatch Logs serves the call made with it and is the gate
//! that reads that scope — so this is the suite that can pin it end to end, with the account's
//! IAM and token services mounted beside them to hold the role, its policies and the session.
//!
//! The rows span what the rule generalises over: which call is made (four writes and three
//! reads of the queue's own log group and stream, addressed by group and stream and by the
//! group alone) and which credential makes it — the credential this operation vends, against
//! the direct role session of the SAME role as the control that tells a missing cap from a
//! write path that does not work.

use serde_json::{json, Value};

use crate::farm_queue_job::{string_at, Emulator, DEFAULT_ACCESS_KEY_ID};

/// The Region every call here signs for, which is the one the harness builds its requests in —
/// and so the Region of the log-group ARN a refusal names.
const REGION: &str = "us-east-1";

/// The log stream the queue's logs are written to.
const STREAM: &str = "session-1";

/// The `RoleSessionName` the control session is minted under.
const CONTROL_SESSION: &str = "control";

/// The wire error code of an authorization refusal, as the AWS "Common Errors" table names it.
/// Stated here rather than read off either crate under test.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The emulator's account: every identity named here belongs to it.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// Percent-encode one `application/x-www-form-urlencoded` component, so a policy document's
/// braces and quotes survive the round trip to the query-protocol services.
fn form_encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// One awsQuery call to the account's IAM or token service, signed with `access_key_id`,
/// answering the response body as text.
async fn query(
    aws: &Emulator,
    access_key_id: &str,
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
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={access_key_id}/20231012/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed query request");
    let (status, answered) = aws.answered(request).await;
    let text = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {action:?}: the call must succeed, got {status} with {text}"
    );
    text
}

/// The text of the first `<name>…</name>` element of a query response.
fn xml_element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// One call to CloudWatch Logs, signed with `access_key_id`, answering `(status, body)`.
async fn logs(
    aws: &Emulator,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://logs.{REGION}.amazonaws.com/"))
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={access_key_id}/20231012/{REGION}/logs/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed json request");
    aws.send(request).await
}

/// A call to CloudWatch Logs with the account's own credential that must succeed.
async fn logs_ok(aws: &Emulator, operation: &str, body: &Value) -> Value {
    let (status, parsed) = logs(aws, DEFAULT_ACCESS_KEY_ID, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} {body}: expected HTTP 200, got {status} with {parsed}"
    );
    parsed
}

/// An IAM role the account holds, carrying one inline policy, answering its ARN.
async fn role_with_policy(aws: &Emulator, role_name: &str, policy: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{}:root", account())},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    query(
        aws,
        DEFAULT_ACCESS_KEY_ID,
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
        aws,
        DEFAULT_ACCESS_KEY_ID,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyName", "queue-logs".to_string()),
            ("PolicyDocument", policy.to_string()),
        ],
    )
    .await;
    format!("arn:aws:iam::{}:role/{role_name}", account())
}

/// A direct session of `role_arn`, minted by the token service with NO session policy — the
/// control credential, which the role's own policies alone decide.
async fn unscoped_session(aws: &Emulator, role_arn: &str) -> String {
    let assumed = query(
        aws,
        DEFAULT_ACCESS_KEY_ID,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", role_arn.to_string()),
            ("RoleSessionName", CONTROL_SESSION.to_string()),
        ],
    )
    .await;
    xml_element(&assumed, "AccessKeyId")
        .unwrap_or_else(|| panic!("AssumeRole answers an AccessKeyId, got {assumed}"))
}

/// The principal `access_key_id` speaks for, as the token service reports it for that
/// credential — which is the principal a refusal of a call signed with it must name.
async fn caller_arn(aws: &Emulator, access_key_id: &str) -> String {
    let reported = query(
        aws,
        access_key_id,
        "sts",
        "2011-06-15",
        "GetCallerIdentity",
        &[],
    )
    .await;
    xml_element(&reported, "Arn")
        .unwrap_or_else(|| panic!("GetCallerIdentity answers an Arn, got {reported}"))
}

/// The ARN CloudWatch Logs names a call on the log STREAM `stream` of the log group `group`
/// by. Spelled here independently of both crates under test.
fn stream_resource(group: &str, stream: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{group}:log-stream:{stream}",
        account()
    )
}

/// The ARN CloudWatch Logs names a call on the log GROUP `group` by: the group's own ARN,
/// carrying no `log-stream:` segment at all.
fn group_resource(group: &str) -> String {
    format!("arn:aws:logs:{REGION}:{}:log-group:{group}", account())
}

/// The ARN a policy statement names every log group this service opens, and everything under
/// them, by.
fn queue_log_groups() -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:/aws/deadline/*",
        account()
    )
}

/// The whole sentence an authorization refusal carries, stated here independently of both
/// crates under test.
fn not_authorized(principal: &str, action: &str, resource: &str, reason: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} {reason}"
    )
}

/// The reason clause of a call the SESSION POLICIES in force on the credential do not allow.
fn no_scope_allows(action: &str) -> String {
    format!("because no session policy allows the {action} action")
}

/// The wire error code an answer reports, or `None` for an answer that is no error body.
fn reported_code(body: &Value) -> Option<String> {
    let raw = body.get("__type").and_then(Value::as_str)?;
    Some(raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string())
}

/// Wall-clock milliseconds, the unit every CloudWatch Logs timestamp carries — inside the
/// window that service accepts an event within.
fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_millis(),
    )
    .expect("the epoch milliseconds fit in an i64")
}

/// One call under test: the operation, the body, and the resource the request addresses.
struct Called {
    operation: &'static str,
    body: Value,
    resource: String,
}

/// The messages the stream of `group` holds, read with the account's own credential — which is
/// scoped by nothing, so it reports what the store really holds.
async fn stored(aws: &Emulator, group: &str) -> Vec<String> {
    let page = logs_ok(
        aws,
        "GetLogEvents",
        &json!({"logGroupName": group, "logStreamName": STREAM}),
    )
    .await;
    page["events"]
        .as_array()
        .unwrap_or_else(|| panic!("GetLogEvents reports an events list, got {page}"))
        .iter()
        .map(|event| {
            event["message"]
                .as_str()
                .unwrap_or_else(|| panic!("an event carries a message, got {event}"))
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn vended_read_credentials_are_refused_every_write_of_the_queues_log_group() {
    let aws = Emulator::with_cloud_watch_logs_and_identity();

    // The queue role may do ANYTHING with the log groups this service opens, so whatever
    // withholds a call below is the scope the vend capped the session with and nothing else.
    let role_arn = role_with_policy(
        &aws,
        "DeadlineQueueLogs",
        &json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "logs:*",
                "Resource": queue_log_groups(),
            }],
        })
        .to_string(),
    )
    .await;

    let farm_id = aws.farm("queue-read-credentials").await;
    let (status, created) = aws
        .post(
            &format!("/2023-10-12/farms/{farm_id}/queues"),
            json!({"displayName": "queue-read-credentials", "roleArn": role_arn}),
        )
        .await;
    assert_eq!(
        status, 200,
        "CreateQueue: expected 200, got {status} with {created}"
    );
    let queue_id = string_at(&created, "queueId");
    // The group creating the queue opened, named from the two ids and nothing else.
    let group = format!("/aws/deadline/{farm_id}/{queue_id}");
    logs_ok(
        &aws,
        "CreateLogStream",
        &json!({"logGroupName": &group, "logStreamName": STREAM}),
    )
    .await;

    // The control: a direct session of the SAME role, minted with no scope, writes — so the
    // write path works and a refusal below is the cap rather than a broken path.
    let control = unscoped_session(&aws, &role_arn).await;
    let (status, answered) = logs(
        &aws,
        &control,
        "PutLogEvents",
        &json!({
            "logGroupName": &group,
            "logStreamName": STREAM,
            "logEvents": [{"timestamp": now_ms(), "message": "by the role itself"}],
        }),
    )
    .await;
    assert_eq!(
        (status, reported_code(&answered)),
        (200, None),
        "case \"a direct session of the queue role\": expected the write to be served, got \
         {status} with {answered}"
    );

    // The credential under test, vended by this operation.
    let (status, vended) = aws
        .get(&format!(
            "/2023-10-12/farms/{farm_id}/queues/{queue_id}/read-roles"
        ))
        .await;
    assert_eq!(
        status, 200,
        "AssumeQueueRoleForRead: expected 200, got {status} with {vended}"
    );
    let read_key = string_at(
        vended
            .get("credentials")
            .unwrap_or_else(|| panic!("the answer carries credentials, got {vended}")),
        "accessKeyId",
    );
    // Who the vended credential speaks for: the assumed-role session of the queue's role, as
    // the token service reports it — which is the principal every refusal below names.
    let principal = caller_arn(&aws, &read_key).await;
    assert_eq!(
        principal,
        format!(
            "arn:aws:sts::{}:assumed-role/DeadlineQueueLogs/{queue_id}",
            account()
        ),
        "expected the vended credential to speak for a session of the queue's role, got \
         {principal}"
    );

    // Every WRITE of the queue's log group is withheld from the vended credential: an ingest,
    // a create of another stream, a configuration write and a delete.
    let writes = vec![
        Called {
            operation: "PutLogEvents",
            body: json!({
                "logGroupName": &group,
                "logStreamName": STREAM,
                "logEvents": [{"timestamp": now_ms(), "message": "forged"}],
            }),
            resource: stream_resource(&group, STREAM),
        },
        Called {
            operation: "CreateLogStream",
            body: json!({"logGroupName": &group, "logStreamName": "session-2"}),
            resource: stream_resource(&group, "session-2"),
        },
        Called {
            operation: "PutRetentionPolicy",
            body: json!({"logGroupName": &group, "retentionInDays": 7}),
            resource: group_resource(&group),
        },
        Called {
            operation: "DeleteLogStream",
            body: json!({"logGroupName": &group, "logStreamName": STREAM}),
            resource: stream_resource(&group, STREAM),
        },
    ];
    for call in &writes {
        let case = call.operation;
        let (status, answered) = logs(&aws, &read_key, call.operation, &call.body).await;
        assert_eq!(
            (status, reported_code(&answered).as_deref()),
            (400, Some(ACCESS_DENIED)),
            "case {case:?}: expected the write to be refused as unauthorized, got {status} with \
             {answered}"
        );
        let action = format!("logs:{}", call.operation);
        let expected = not_authorized(
            &principal,
            &action,
            &call.resource,
            &no_scope_allows(&action),
        );
        let stated = answered
            .get("message")
            .or_else(|| answered.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message, got {answered}"));
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the refusal {expected:?}, got {stated:?}"
        );
    }

    // Every READ of the same group is served to the same credential.
    let reads = vec![
        Called {
            operation: "GetLogEvents",
            body: json!({"logGroupName": &group, "logStreamName": STREAM}),
            resource: stream_resource(&group, STREAM),
        },
        Called {
            operation: "DescribeLogStreams",
            body: json!({"logGroupName": &group}),
            resource: group_resource(&group),
        },
        Called {
            operation: "FilterLogEvents",
            body: json!({"logGroupName": &group}),
            resource: group_resource(&group),
        },
    ];
    for call in &reads {
        let case = call.operation;
        let (status, answered) = logs(&aws, &read_key, call.operation, &call.body).await;
        assert_eq!(
            (status, reported_code(&answered)),
            (200, None),
            "case {case:?}: expected the read to be served, got {status} with {answered}"
        );
    }

    // The refused writes reached no handler: the stream holds the control event alone, and it
    // is still there for the vended credential to read.
    let held = stored(&aws, &group).await;
    assert_eq!(
        held,
        vec!["by the role itself".to_string()],
        "expected the stream to hold only the event the control session wrote, got {held:?}"
    );
}
