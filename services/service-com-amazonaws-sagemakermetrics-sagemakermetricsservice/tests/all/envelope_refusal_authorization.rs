// SPDX-License-Identifier: CC0-1.0

//! The ORDER this service answers its two kinds of whole-call refusal in: IAM's decision
//! about the CALLER first, then anything this service judges about the request itself.
//!
//! The rule under test: AWS decides authorization at the IAM layer, ahead of the service
//! looking at what the request named, so a caller whose identity-based policies do not allow
//! `sagemaker:<OperationName>` on a resource the request addresses is answered
//! `403 AccessDeniedException` with IAM's own sentence and is told NOTHING about the request —
//! whether or not this service would also refuse that request's envelope. The same request
//! from a permitted caller is answered exactly the envelope refusal this service derives from
//! it, unchanged in status, error code, body member and sentence.
//!
//! The rows span every envelope refusal this service answers (a member carrying no value at
//! every spelling of nothing, a member whose JSON type its shape cannot be read from at the
//! body's top level and nested in a batch item, and a batch past the item bound) for both
//! operations, crossed with callers IAM refuses for each of its two rules and a caller it
//! permits. Each drives the real wire path (`MultiServiceRouter::dispatch`) against this
//! service mounted beside IAM and STS, so the caller's policies are the ones those services
//! wrote.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::state::MAX_ITEMS_PER_REQUEST;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// An epoch second the data points in these bodies are written at.
const T0: i64 = 1_700_000_000;

/// The Region every call below is signed for, and so the Region of the resource ARNs the
/// decisions are taken against.
pub(crate) const REGION: &str = "us-east-1";

/// The access-key id the IAM and STS setup calls present: neither service holds a record for
/// it, so it resolves to the account's own ambient identity, which holds no IAM policies.
pub(crate) const ACCOUNT_KEY: &str = "AKIDEXAMPLE";

/// The namespace SageMaker publishes this service's actions under, which is also its SigV4
/// signing name and the namespace of the resource ARNs a decision is taken against.
pub(crate) const ACTION_PREFIX: &str = "sagemaker";

/// The code and the status an authorization refusal carries.
pub(crate) const ACCESS_DENIED: &str = "AccessDeniedException";
pub(crate) const ACCESS_DENIED_STATUS: u16 = 403;

/// The `RoleSessionName` every `AssumeRole` below asks for — the last segment of the
/// assumed-role ARN a refusal names as the principal.
const SESSION: &str = "probe";

/// The trial component the rows that NAME one address.
const COMPONENT: &str = "tc-envelope-authz";

/// A SigV4 `Authorization` header whose credential scope names `access_key_id`, `region` and
/// `signing_name`. Request authentication is off in these tests, so the signature is not
/// checked; the scope is what the caller's identity and the ARN Region are read from.
pub(crate) fn authorization_header(
    access_key_id: &str,
    region: &str,
    signing_name: &str,
) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20261029/{region}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// One emulator with this service mounted beside the two services a CALLER's own identity is
/// made with — IAM, which holds the principals and the documents in force on them, and STS,
/// which mints the sessions — all on ONE shared engine, as the assembled emulator mounts them.
pub(crate) fn emulator_with_identity_services() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what these tests pin.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    router
}

/// What one call answered: the status, the error code (the restJson1 `__type` and the
/// `x-amzn-errortype` header, which must agree) and the parsed body.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) error_type: Option<String>,
    pub(crate) header_error_type: Option<String>,
    pub(crate) body: Value,
}

impl Answer {
    /// A body member as text, or `None` when the body does not carry it. Case matters: the
    /// member a refusal states its sentence in is part of the contract.
    pub(crate) fn member(&self, name: &str) -> Option<&str> {
        self.body.get(name).and_then(Value::as_str)
    }

    /// The `message` member of an error body, or the empty string when it carries none.
    pub(crate) fn message(&self) -> &str {
        self.member("message").unwrap_or("")
    }
}

/// Dispatch one restJson1 request, with `body` sent exactly as written and `access_key_id` in
/// its SigV4 credential scope — which is where the caller's identity is read from.
pub(crate) async fn call_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    path: &str,
    body: &str,
) -> Answer {
    call_bytes_as(
        router,
        access_key_id,
        method,
        path,
        bytes::Bytes::from(body.to_owned()),
    )
    .await
}

/// As [`call_as`], with the body sent as the BYTES it is: a suite whose case is a body that is
/// not text at all sends one through here, and `call_as` is this call with the text encoded.
pub(crate) async fn call_bytes_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    path: &str,
    body: bytes::Bytes,
) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://metrics.sagemaker.{REGION}.amazonaws.com{path}"
        ))
        .header("host", format!("metrics.sagemaker.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            authorization_header(access_key_id, REGION, ACTION_PREFIX),
        )
        .body(body)
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header_error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|e| {
            panic!(
                "{method} {path}: response body is not JSON ({e}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    Answer {
        status,
        error_type: parsed
            .get("__type")
            .and_then(Value::as_str)
            .map(str::to_string),
        header_error_type,
        body: parsed,
    }
}

/// Percent-encode one `application/x-www-form-urlencoded` component, leaving only RFC 3986's
/// unreserved characters literal — so a policy document's braces and quotes survive the round
/// trip.
pub(crate) fn form_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The text of the first `<name>…</name>` element of an awsQuery response.
pub(crate) fn xml_element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// One awsQuery call to IAM or STS, made with the account's own credential, that must be
/// served.
pub(crate) async fn aws_query(
    router: &MultiServiceRouter,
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
        .uri(format!("https://{signing_name}.amazonaws.com/"))
        .header("host", format!("{signing_name}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            authorization_header(ACCOUNT_KEY, REGION, signing_name),
        )
        .body(bytes::Bytes::from(body))
        .expect("build the awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup {action}: the call must succeed, got {status} with {text}"
    );
    text
}

/// A caller: the access key id its requests present, and the principal a refusal names.
pub(crate) struct Principal {
    pub(crate) access_key_id: String,
    pub(crate) arn: String,
}

/// Create an IAM role carrying `policies` as its inline policies, assume it through STS, and
/// answer the session's access key id with the session ARN.
pub(crate) async fn assumed_role(
    router: &MultiServiceRouter,
    role_name: &str,
    policies: &[String],
) -> Principal {
    let account = engine::emulator_account_id();
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{account}:root")},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    aws_query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    for (index, policy) in policies.iter().enumerate() {
        aws_query(
            router,
            "iam",
            "2010-05-08",
            "PutRolePolicy",
            &[
                ("RoleName", role_name.to_string()),
                ("PolicyName", format!("inline-{index}")),
                ("PolicyDocument", policy.clone()),
            ],
        )
        .await;
    }
    let assumed = aws_query(
        router,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", format!("arn:aws:iam::{account}:role/{role_name}")),
            ("RoleSessionName", SESSION.to_string()),
        ],
    )
    .await;
    Principal {
        access_key_id: xml_element(&assumed, "AccessKeyId")
            .unwrap_or_else(|| panic!("AssumeRole answers an AccessKeyId, got {assumed}")),
        arn: xml_element(&assumed, "Arn")
            .unwrap_or_else(|| panic!("AssumeRole answers the session's Arn, got {assumed}")),
    }
}

/// One identity-based policy document carrying one statement.
pub(crate) fn statement(effect: &str, actions: &[&str], resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": effect, "Action": actions, "Resource": resource}],
    })
    .to_string()
}

/// The ARN of a trial component of THIS account, spelled here rather than read off the crate
/// under test — as SageMaker's Service Authorization Reference spells the
/// `experiment-trial-component` resource type.
pub(crate) fn component_arn(component: &str) -> String {
    format!(
        "arn:aws:{ACTION_PREFIX}:{REGION}:{}:experiment-trial-component/{component}",
        engine::emulator_account_id()
    )
}

/// The sentence IAM refuses a request with, stated here rather than read off the crate under
/// test: who was refused, which action, on which resource, and which of IAM's rules refused
/// it. A request that addresses no resource of its own carries no resource clause, because
/// there is nothing to name.
pub(crate) fn denial(
    principal: &str,
    operation: &str,
    resource: Option<&str>,
    explicit_deny: bool,
) -> String {
    let action = format!("{ACTION_PREFIX}:{operation}");
    let on_resource = match resource {
        Some(resource) => format!(" on resource: {resource}"),
        None => String::new(),
    };
    let reason = if explicit_deny {
        "with an explicit deny in an identity-based policy".to_string()
    } else {
        format!("because no identity-based policy allows the {action} action")
    };
    format!("User: {principal} is not authorized to perform: {action}{on_resource} {reason}")
}

/// One well-formed data point.
fn point(step: i32) -> Value {
    json!({
        "MetricName": "loss",
        "Timestamp": T0 + i64::from(step),
        "Step": step,
        "Value": 7.5,
    })
}

/// One well-formed query over `COMPONENT`.
fn query() -> Value {
    json!({
        "MetricName": "loss",
        "ResourceArn": component_arn(COMPONENT),
        "MetricStat": "Last",
        "Period": "IterationNumber",
        "XAxisType": "IterationNumber",
    })
}

/// What a PERMITTED caller is answered for one of these requests: the envelope refusal this
/// service derives from the request itself — its status, its error code, and the body member
/// its constant sentence travels in (or no detail member at all).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Served {
    pub(crate) status: u16,
    pub(crate) code: &'static str,
    pub(crate) detail: Option<(&'static str, &'static str)>,
}

/// The three constant sentences and the three codes the envelope refusals carry, as a caller
/// reads them off the wire.
pub(crate) const INVALID_RESOURCE: Served = Served {
    status: 400,
    code: "ValidationException",
    detail: Some(("message", "Invalid resource.")),
};
pub(crate) const UNHANDLED: Served = Served {
    status: 500,
    code: "InternalFailure",
    detail: Some(("message", "Unhandled internal failure")),
};
pub(crate) const NO_DETAIL: Served = Served {
    status: 500,
    code: "InternalFailure",
    detail: None,
};
/// A value whose JSON type its member's shape cannot be read from: HTTP 400 with `sentence`
/// in the body member spelled `Message`.
const fn unreadable(sentence: &'static str) -> Served {
    Served {
        status: 400,
        code: "SerializationException",
        detail: Some(("Message", sentence)),
    }
}

/// The sentence each class of unreadable value earns, naming the CLASS of JSON that arrived
/// and nothing of the value itself.
const BOOLEAN_ARRIVED: &str = "BOOLEAN_VALUE is not an expected Json type";
const NUMBER_ARRIVED: &str = "NUMBER_VALUE is not an expected Json type";
const TEXT_ARRIVED: &str = "STRING_VALUE is not an expected Json type";

/// One request whose envelope this service refuses: how a caller sends it, the resource the
/// IAM decision for it is taken against (`None` when it addresses none of its own), and what a
/// permitted caller is answered.
struct Row {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    body: String,
    resource: Option<String>,
    served: Served,
}

/// Every envelope refusal this service answers, for both operations and at every spelling of
/// the fault that earns it.
fn rows() -> Vec<Row> {
    let arn = component_arn(COMPONENT);
    let sent = |body: Value| body.to_string();
    let over_bound_points: Vec<Value> = (0..=MAX_ITEMS_PER_REQUEST)
        .map(|step| point(i32::try_from(step).expect("a small step")))
        .collect();
    let over_bound_queries: Vec<Value> = (0..=MAX_ITEMS_PER_REQUEST).map(|_| query()).collect();
    vec![
        Row {
            case: "put: no trial component member",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"MetricData": [point(0)]})),
            resource: None,
            served: INVALID_RESOURCE,
        },
        Row {
            case: "put: the trial component is null",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": Value::Null, "MetricData": [point(0)]})),
            resource: None,
            served: INVALID_RESOURCE,
        },
        Row {
            case: "put: the trial component is blank",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": "   ", "MetricData": [point(0)]})),
            resource: None,
            served: INVALID_RESOURCE,
        },
        Row {
            case: "put: the trial component is a flag",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": true, "MetricData": [point(0)]})),
            resource: None,
            served: unreadable(BOOLEAN_ARRIVED),
        },
        Row {
            case: "put: no metric data member",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": COMPONENT})),
            resource: Some(arn.clone()),
            served: UNHANDLED,
        },
        Row {
            case: "put: no data points at all",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": COMPONENT, "MetricData": []})),
            resource: Some(arn.clone()),
            served: UNHANDLED,
        },
        Row {
            case: "put: a batch one point past the item bound",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(
                json!({"TrialComponentName": COMPONENT, "MetricData": over_bound_points}),
            ),
            resource: Some(arn.clone()),
            served: UNHANDLED,
        },
        Row {
            case: "put: the metric data is text",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": COMPONENT, "MetricData": "STRING_VALUE"})),
            resource: Some(arn.clone()),
            served: unreadable(TEXT_ARRIVED),
        },
        Row {
            case: "put: a point's measurement is text",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({
                "TrialComponentName": COMPONENT,
                "MetricData": [{
                    "MetricName": "loss",
                    "Timestamp": T0,
                    "Step": 0,
                    "Value": "not-a-number",
                }],
            })),
            resource: Some(arn.clone()),
            served: unreadable(TEXT_ARRIVED),
        },
        Row {
            case: "get: no queries member",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({})),
            resource: None,
            served: NO_DETAIL,
        },
        Row {
            case: "get: the queries are null",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": Value::Null})),
            resource: None,
            served: NO_DETAIL,
        },
        Row {
            case: "get: no queries at all",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": []})),
            resource: None,
            served: NO_DETAIL,
        },
        Row {
            case: "get: no body at all",
            method: "POST",
            path: "/BatchGetMetrics",
            body: String::new(),
            resource: None,
            served: NO_DETAIL,
        },
        Row {
            case: "get: the queries are a number",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": 7})),
            resource: None,
            served: unreadable(NUMBER_ARRIVED),
        },
        Row {
            case: "get: a batch one query past the item bound",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": over_bound_queries})),
            resource: Some(arn.clone()),
            served: UNHANDLED,
        },
        Row {
            case: "get: a query's series name is a flag",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": [{
                "MetricName": false,
                "ResourceArn": arn.clone(),
                "MetricStat": "Last",
                "Period": "IterationNumber",
                "XAxisType": "IterationNumber",
            }]})),
            resource: Some(arn),
            served: unreadable(BOOLEAN_ARRIVED),
        },
    ]
}

/// The operation a path addresses, which is the last segment of the IAM action asked about.
fn operation_of(path: &str) -> &str {
    path.trim_start_matches('/')
}

/// Every sentence this service's envelope refusals state, so a refused caller can be shown to
/// read none of them.
const ENVELOPE_SENTENCES: &[&str] = &[
    "Invalid resource.",
    "Unhandled internal failure",
    "is not an expected Json type",
];

/// Assert `answer` is the authorization refusal `principal` is owed, and that it reports
/// nothing this service judged about the request.
fn assert_denied(case: &str, answer: &Answer, principal: &str, row: &Row, explicit_deny: bool) {
    let operation = operation_of(row.path);
    assert_eq!(
        answer.status, ACCESS_DENIED_STATUS,
        "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} ({:?})",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected __type {ACCESS_DENIED}, got {:?}",
        answer.error_type
    );
    assert_eq!(
        answer.header_error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected x-amzn-errortype {ACCESS_DENIED}, got {:?}",
        answer.header_error_type
    );
    assert_eq!(
        answer.message(),
        denial(
            principal,
            operation,
            row.resource.as_deref(),
            explicit_deny
        ),
        "case {case:?}: expected IAM's own sentence, got {:?}",
        answer.message()
    );
    for sentence in ENVELOPE_SENTENCES {
        assert!(
            !answer.message().contains(sentence),
            "case {case:?}: a refused caller is told nothing about its request, got {:?}",
            answer.body
        );
    }
    assert_eq!(
        answer.member("Message"),
        None,
        "case {case:?}: the refusal states its sentence under the lowercase member alone, \
         got {:?}",
        answer.body
    );
}

/// Assert `answer` is the envelope refusal `row` earns, unchanged by the authorization step in
/// front of it.
fn assert_refused_at_the_envelope(case: &str, answer: &Answer, row: &Row) {
    assert_eq!(
        answer.status, row.served.status,
        "case {case:?}: expected HTTP {}, got {} ({:?})",
        row.served.status, answer.status, answer.body
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(row.served.code),
        "case {case:?}: expected __type {}, got {:?}",
        row.served.code,
        answer.error_type
    );
    match row.served.detail {
        Some((member, sentence)) => assert_eq!(
            answer.member(member),
            Some(sentence),
            "case {case:?}: expected {member} {sentence:?}, got {:?}",
            answer.body
        ),
        None => {
            for member in ["message", "Message"] {
                assert_eq!(
                    answer.member(member),
                    None,
                    "case {case:?}: this refusal states no detail, got {:?}",
                    answer.body
                );
            }
        }
    }
    // Whichever envelope refusal it is, it is not the authorization one: a permitted caller
    // is never told it is unauthorized.
    assert_ne!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: a permitted caller must not be refused by IAM, got {:?}",
        answer.body
    );
}

/// RULE: the IAM decision about the caller is taken before this service judges anything about
/// the request, so a caller no readable statement allows — and one an explicit deny refuses —
/// is answered `403 AccessDeniedException` with IAM's own sentence for the action and the
/// resources the request addresses, whatever this service would otherwise refuse that
/// request's envelope with.
#[tokio::test]
async fn an_unauthorized_caller_is_refused_before_its_envelope_is_judged() {
    let router = emulator_with_identity_services();
    // (case, the policies the caller's role carries, whether an explicit deny refuses it)
    let refused: Vec<(&str, Vec<String>, bool)> = vec![
        ("a role carrying no policy at all", Vec::new(), false),
        (
            "a role granted another service's actions",
            vec![statement("Allow", &["s3:*"], "*")],
            false,
        ),
        (
            "a role granted every SageMaker action with this service's denied",
            vec![
                statement("Allow", &["sagemaker:*"], "*"),
                statement(
                    "Deny",
                    &[
                        &format!("{ACTION_PREFIX}:BatchPutMetrics"),
                        &format!("{ACTION_PREFIX}:BatchGetMetrics"),
                    ],
                    "*",
                ),
            ],
            true,
        ),
    ];

    for (index, (grant, policies, explicit_deny)) in refused.into_iter().enumerate() {
        let caller = assumed_role(&router, &format!("smm-envelope-authz-{index}"), &policies).await;
        for row in rows() {
            let case = format!("{} / {grant}", row.case);
            let answer = call_as(
                &router,
                &caller.access_key_id,
                row.method,
                row.path,
                &row.body,
            )
            .await;
            assert_denied(&case, &answer, &caller.arn, &row, explicit_deny);
        }
    }
}

/// RULE: the authorization step in front of the envelope refusal changes no refusal: a caller
/// IAM permits is answered exactly the status, error code, body member and constant sentence
/// this service derives from the request itself.
#[tokio::test]
async fn a_permitted_caller_still_reads_the_envelope_refusal() {
    let router = emulator_with_identity_services();
    // Two permitted roles — one granted every SageMaker action, one granted exactly this
    // service's two actions — on every resource, which is what covers both the component the
    // rows name and the wildcard a request addressing no resource of its own is judged
    // against.
    let every_action = assumed_role(
        &router,
        "smm-envelope-authz-allowed",
        &[statement("Allow", &["sagemaker:*"], "*")],
    )
    .await;
    let these_actions = assumed_role(
        &router,
        "smm-envelope-authz-two-actions",
        &[statement(
            "Allow",
            &[
                &format!("{ACTION_PREFIX}:BatchPutMetrics"),
                &format!("{ACTION_PREFIX}:BatchGetMetrics"),
            ],
            "*",
        )],
    )
    .await;
    // The account's own published credential holds no IAM policies, the position AWS account
    // root credentials are in, so it is permitted too.
    let permitted: Vec<(&str, &str)> = vec![
        (
            "a role granted every SageMaker action",
            &every_action.access_key_id,
        ),
        (
            "a role granted this service's two actions",
            &these_actions.access_key_id,
        ),
        ("the account's own published credential", ACCOUNT_KEY),
    ];

    for (grant, access_key_id) in permitted {
        for row in rows() {
            let case = format!("{} / {grant}", row.case);
            let answer = call_as(&router, access_key_id, row.method, row.path, &row.body).await;
            assert_refused_at_the_envelope(&case, &answer, &row);
        }
    }
}
