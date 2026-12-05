// SPDX-License-Identifier: CC0-1.0

//! The ORDER this service lists an enumerated type's VALUE SET in when it refuses a value
//! outside that set.
//!
//! RULE: a value outside an enumerated type's set is refused with the modelled
//! `ValidationException` (HTTP 400) whose message names the rejected value as the request
//! sent it, the member path the value arrived at, and the whole set the type admits — and
//! that set is listed in the one order AWS states for the enum SHAPE, which is neither the
//! order the model declares the enum in nor ascending order. The order belongs to the shape
//! and not to the operation, the member or the binding: every member targeting one enum is
//! stated alike, at any depth and in any operation.
//!
//! The rows differ along what the rule generalises over: WHICH enum carries the value (six
//! shapes, each with its own recorded order), WHICH operation and member the value arrived at
//! (a header-bound member, a top-level body member, a member of a nested structure, a member
//! of a structure inside a list), WHICH POSITION of a list the offending element sits at, and
//! HOW the value is outside the set (a word of no enum, a declared value in the wrong case, a
//! declared value carrying trailing space, a prefix of a declared one, a value a sibling enum
//! declares). The CONTROL rows send every value each enum DOES declare, so the sentence is
//! the answer to a value outside the set and not to the operation — and the stores that hold
//! such a value are read back through their own reads, so an admitted value is persisted and
//! not merely accepted.
//!
//! Each `STATED_*` order is RECORDED from an AWS answer rather than computed; the shape's
//! declared set beside it comes from `smithy_query(query="shape", shape=…)`.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`,
/// which is what routes a request here. Nothing in it is verified: the harness turns request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// The modelled error a value outside an enumerated type's set is refused with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The requirement clause a refusal about an enumerated type opens with — the sentence no
/// answer to an ADMITTED value may carry.
const ENUM_CLAUSE: &str = "Member must satisfy enum value set:";

/// Where `CreateFunction` is bound, and the prefix every per-function route below extends.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the capacity-provider operations are bound.
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// Where the code-signing-configuration operations are bound.
const CODE_SIGNING_CONFIGS_URI: &str = "/2020-04-22/code-signing-configs";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// A well-formed capacity-provider operator role ARN.
const OPERATOR_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-capacity";

/// A well-formed signing-profile version ARN, for the publishers a code-signing
/// configuration allows.
const SIGNING_PROFILE: &str =
    "arn:aws:signer:us-east-1:000000000000:/signing-profiles/ProfileA/0000000a";

/// The function every per-function row addresses. A refused request stores nothing, so one
/// function carries every refusal row.
const PROBE_FUNCTION: &str = "enum-order-probe";

/// `LogType`'s declared value set (`smithy_query(query="shape", shape="LogType")`).
const DECLARED_LOG_TYPES: &[&str] = &["Tail", "None"];

/// The order AWS lists `LogType`'s value set in.
const STATED_LOG_TYPES: &str = "[Tail, None]";

/// `SystemLogLevel`'s declared value set
/// (`smithy_query(query="shape", shape="SystemLogLevel")`).
const DECLARED_SYSTEM_LOG_LEVELS: &[&str] = &["DEBUG", "INFO", "WARN"];

/// The order AWS lists `SystemLogLevel`'s value set in.
const STATED_SYSTEM_LOG_LEVELS: &str = "[WARN, INFO, DEBUG]";

/// `CapacityProviderPredefinedMetricType`'s declared value set
/// (`smithy_query(query="shape", shape="CapacityProviderPredefinedMetricType")`).
const DECLARED_METRIC_TYPES: &[&str] = &[
    "LambdaCapacityProviderAverageCPUUtilization",
    "LambdaCapacityProviderAverageGPUUtilization",
];

/// The order AWS lists `CapacityProviderPredefinedMetricType`'s value set in.
const STATED_METRIC_TYPES: &str = "[LambdaCapacityProviderAverageGPUUtilization, \
                                   LambdaCapacityProviderAverageCPUUtilization]";

/// `CodeSigningPolicy`'s declared value set
/// (`smithy_query(query="shape", shape="CodeSigningPolicy")`).
const DECLARED_CODE_SIGNING_POLICIES: &[&str] = &["Warn", "Enforce"];

/// The order AWS lists `CodeSigningPolicy`'s value set in.
const STATED_CODE_SIGNING_POLICIES: &str = "[Enforce, Warn]";

/// `FunctionUrlAuthType`'s declared value set
/// (`smithy_query(query="shape", shape="FunctionUrlAuthType")`).
const DECLARED_AUTH_TYPES: &[&str] = &["NONE", "AWS_IAM"];

/// The order AWS lists `FunctionUrlAuthType`'s value set in.
const STATED_AUTH_TYPES: &str = "[AWS_IAM, NONE]";

/// `RecursiveLoop`'s declared value set
/// (`smithy_query(query="shape", shape="RecursiveLoop")`).
const DECLARED_RECURSIVE_LOOPS: &[&str] = &["Allow", "Terminate"];

/// The order AWS lists `RecursiveLoop`'s value set in.
const STATED_RECURSIVE_LOOPS: &str = "[Terminate, Allow]";

/// One request this suite dispatches: the route, the document it carries and any header the
/// member under test is bound to.
struct Request {
    method: &'static str,
    uri: String,
    body: Value,
    headers: Vec<(&'static str, String)>,
}

impl Request {
    /// A request carrying `body` and no header of its own.
    fn new(method: &'static str, uri: String, body: Value) -> Self {
        Self {
            method,
            uri,
            body,
            headers: Vec::new(),
        }
    }

    /// The same, with one header the member under test is bound to.
    fn with_header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_string()));
        self
    }
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for an empty body.
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "expected a JSON body, got {error}: {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    /// The wire error class of an error response: its `__type` member, or the header the
    /// protocol carries it in.
    fn error_code(&self) -> String {
        self.json()
            .get("__type")
            .and_then(Value::as_str)
            .map(|value| {
                value
                    .rsplit_once('#')
                    .map_or(value, |(_, name)| name)
                    .to_string()
            })
            .or_else(|| {
                self.headers
                    .get("x-amzn-errortype")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }

    /// The `message` of a wire error, however the protocol spells the member.
    fn message(&self) -> String {
        let body = self.json();
        body.get("message")
            .or_else(|| body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The body text, for a failure message.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one request.
async fn dispatch(router: &MultiServiceRouter, request: &Request) -> Answer {
    let payload = if request.body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&request.body).expect("the test request body must serialize")
    };
    let mut builder = http::Request::builder()
        .method(request.method)
        .uri(format!(
            "http://lambda.us-east-1.amazonaws.com{}",
            request.uri
        ))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json");
    for (name, value) in &request.headers {
        builder = builder.header(*name, value);
    }
    let built = builder
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(built).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// Dispatch one JSON request on `uri`.
async fn call(router: &MultiServiceRouter, method: &'static str, uri: &str, body: Value) -> Answer {
    dispatch(router, &Request::new(method, uri.to_string(), body)).await
}

/// Create the function `name`, so the per-function routes below address one that exists.
async fn create_function(router: &MultiServiceRouter, name: &str) {
    let package: Vec<u8> = (0..64u16)
        .map(|byte| u8::try_from(byte % 251).unwrap_or(0))
        .collect();
    let answer = call(
        router,
        "POST",
        FUNCTIONS_URI,
        json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": base64::engine::general_purpose::STANDARD.encode(&package) },
        }),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "setup: CreateFunction {name:?} must answer 201, got {} {}",
        answer.status,
        answer.text()
    );
}

/// How long a poll for a transition the CLOCK owes — a created function reaching `Active` —
/// is given before it is a failure. Generous on purpose: the test waits for the CONDITION, so
/// the budget only has to outlast a loaded host.
const ACTIVE_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// How long between two looks while waiting for that.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(50);

/// The state a function settles into, after the span a create owes
/// (`smithy_query(query="shape", shape="State")`).
const STATE_ACTIVE: &str = "Active";

/// The update status an in-flight configuration change reports while it is still running
/// (`smithy_query(query="shape", shape="LastUpdateStatus")`); a function reporting it refuses
/// the next change.
const UPDATE_IN_PROGRESS: &str = "InProgress";

/// Look at `GetFunctionConfiguration` until `name` is SETTLED — it reports [`STATE_ACTIVE`]
/// and no update still in progress — which is what a configuration UPDATE of it requires; a
/// wait longer than [`ACTIVE_BUDGET`] is a failure.
async fn await_function_settled(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVE_BUDGET;
    let mut last = (String::new(), String::new());
    while std::time::Instant::now() < deadline {
        let read = call(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            Value::Null,
        )
        .await;
        let body = read.json();
        last = (
            body["State"].as_str().unwrap_or_default().to_string(),
            body["LastUpdateStatus"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        if last.0 == STATE_ACTIVE && last.1 != UPDATE_IN_PROGRESS {
            return;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!(
        "case {case:?}: {name:?} never settled into {STATE_ACTIVE} with no update in progress, \
         last saw {last:?}"
    );
}

/// `Invoke` on the probe function, with `log_type` in the header the member is bound to
/// (`smithy_query(query="operation", operation="Invoke")`: `X-Amz-Log-Type`).
fn invoke(log_type: &str) -> Request {
    Request::new(
        "POST",
        format!("{FUNCTIONS_URI}/{PROBE_FUNCTION}/invocations"),
        json!({}),
    )
    .with_header("x-amz-log-type", log_type)
}

/// `InvokeWithResponseStream` on the probe function, carrying the same header — the other
/// operation that binds `LogType`.
fn invoke_with_response_stream(log_type: &str) -> Request {
    Request::new(
        "POST",
        format!("/2021-11-15/functions/{PROBE_FUNCTION}/response-streaming-invocations"),
        json!({}),
    )
    .with_header("x-amz-log-type", log_type)
}

/// `UpdateFunctionConfiguration` on the probe function, stating `system_log_level` inside
/// the nested `LoggingConfig`.
fn update_system_log_level(system_log_level: &str) -> Request {
    Request::new(
        "PUT",
        format!("{FUNCTIONS_URI}/{PROBE_FUNCTION}/configuration"),
        json!({
            "LoggingConfig": {
                "LogFormat": "JSON",
                "SystemLogLevel": system_log_level,
            }
        }),
    )
}

/// One target-tracking scaling policy on `metric`, within `TargetValue`'s `@range(0, 100)`.
fn scaling_policy(metric: &str) -> Value {
    json!({ "PredefinedMetricType": metric, "TargetValue": 50.0 })
}

/// `CreateCapacityProvider` named `name`, whose scaling configuration carries one policy per
/// entry of `metrics` — so a row can place the offending element at any position of the list.
fn create_capacity_provider(name: &str, metrics: &[&str]) -> Request {
    Request::new(
        "POST",
        CAPACITY_PROVIDERS_URI.to_string(),
        json!({
            "CapacityProviderName": name,
            "VpcConfig": { "SubnetIds": ["subnet-10000000"], "SecurityGroupIds": [] },
            "PermissionsConfig": { "CapacityProviderOperatorRoleArn": OPERATOR_ROLE },
            "CapacityProviderScalingConfig": {
                "ScalingPolicies": metrics.iter().copied().map(scaling_policy).collect::<Vec<_>>(),
            },
        }),
    )
}

/// `CreateCodeSigningConfig` whose nested `CodeSigningPolicies` carries `policy`.
fn create_code_signing_config(policy: &str) -> Request {
    Request::new(
        "POST",
        CODE_SIGNING_CONFIGS_URI.to_string(),
        json!({
            "AllowedPublishers": { "SigningProfileVersionArns": [SIGNING_PROFILE] },
            "CodeSigningPolicies": { "UntrustedArtifactOnDeployment": policy },
        }),
    )
}

/// `CreateFunctionUrlConfig` on `function`, stating `auth_type`.
fn create_function_url_config(function: &str, auth_type: &str) -> Request {
    Request::new(
        "POST",
        format!("/2021-10-31/functions/{function}/url"),
        json!({ "AuthType": auth_type }),
    )
}

/// `PutFunctionRecursionConfig` on `function`, stating `recursive_loop`.
fn put_recursion_config(function: &str, recursive_loop: &str) -> Request {
    Request::new(
        "PUT",
        format!("/2024-08-31/functions/{function}/recursion-config"),
        json!({ "RecursiveLoop": recursive_loop }),
    )
}

/// One row: a request whose one member carries a value its enum does not admit, and the
/// clause this service must answer it with.
struct Refused {
    case: &'static str,
    /// The value the request carries, which the clause quotes back.
    value: String,
    /// The member path the clause names.
    path: String,
    /// The value set the clause lists, in the order AWS states it.
    stated: &'static str,
    request: Request,
}

impl Refused {
    /// The whole message this row must be refused with.
    fn expected(&self) -> String {
        format!(
            "1 validation error detected: Value '{}' at '{}' failed to satisfy constraint: \
             {ENUM_CLAUSE} {}",
            self.value, self.path, self.stated
        )
    }
}

/// Shorthand for one refusal row.
fn refused(
    case: &'static str,
    value: &str,
    path: &str,
    stated: &'static str,
    request: Request,
) -> Refused {
    Refused {
        case,
        value: value.to_string(),
        path: path.to_string(),
        stated,
        request,
    }
}

/// The catalog of refusal rows: six enum shapes, each reached through a different kind of
/// member binding, each with several ways of being outside its set.
fn refusal_rows() -> Vec<Refused> {
    let mut rows = Vec::new();

    // `LogType`, bound to a HEADER of two operations — the order is the shape's, so both
    // state it alike.
    for (case, value) in [
        ("a log type of no enum, on the buffered invocation", "Full"),
        ("a declared log type in the wrong case", "tail"),
        ("a declared log type carrying trailing space", "Tail "),
        ("a prefix of a declared log type", "Non"),
        (
            "a value the sibling invocation-type enum declares",
            "DryRun",
        ),
    ] {
        rows.push(refused(
            case,
            value,
            "logType",
            STATED_LOG_TYPES,
            invoke(value),
        ));
    }
    for (case, value) in [
        (
            "a log type of no enum, on the response-streaming invocation",
            "Full",
        ),
        (
            "a declared log type in the wrong case, on the response-streaming invocation",
            "none",
        ),
    ] {
        rows.push(refused(
            case,
            value,
            "logType",
            STATED_LOG_TYPES,
            invoke_with_response_stream(value),
        ));
    }

    // `SystemLogLevel`, a member of a NESTED structure.
    for (case, value) in [
        (
            "a level the sibling application-log-level enum declares and this one does not",
            "ERROR",
        ),
        ("a declared level in the wrong case", "warn"),
    ] {
        rows.push(refused(
            case,
            value,
            "loggingConfig.systemLogLevel",
            STATED_SYSTEM_LOG_LEVELS,
            update_system_log_level(value),
        ));
    }

    // `CapacityProviderPredefinedMetricType`, a member of a structure inside a LIST: the
    // clause names the element's 1-based position, so the rows place it first and last.
    rows.push(refused(
        "a metric type of no enum, in the only scaling policy",
        "LambdaCapacityProviderAverageMemoryUtilization",
        "capacityProviderScalingConfig.scalingPolicies.1.member.predefinedMetricType",
        STATED_METRIC_TYPES,
        create_capacity_provider(
            "metric-type-first",
            &["LambdaCapacityProviderAverageMemoryUtilization"],
        ),
    ));
    rows.push(refused(
        "a declared metric type in the wrong case, in the second of two scaling policies",
        "lambdacapacityprovideraveragegpuutilization",
        "capacityProviderScalingConfig.scalingPolicies.2.member.predefinedMetricType",
        STATED_METRIC_TYPES,
        create_capacity_provider(
            "metric-type-second",
            &[
                "LambdaCapacityProviderAverageCPUUtilization",
                "lambdacapacityprovideraveragegpuutilization",
            ],
        ),
    ));

    // `CodeSigningPolicy`, a member of a nested structure.
    for (case, value) in [
        ("a policy word of no enum", "Block"),
        ("a declared policy in the wrong case", "ENFORCE"),
    ] {
        rows.push(refused(
            case,
            value,
            "codeSigningPolicies.untrustedArtifactOnDeployment",
            STATED_CODE_SIGNING_POLICIES,
            create_code_signing_config(value),
        ));
    }

    // `FunctionUrlAuthType`, a required top-level body member.
    for (case, value) in [
        ("a declared auth type in the wrong case", "aws_iam"),
        ("an auth type of no enum", "IAM"),
    ] {
        rows.push(refused(
            case,
            value,
            "authType",
            STATED_AUTH_TYPES,
            create_function_url_config(PROBE_FUNCTION, value),
        ));
    }

    // `RecursiveLoop`, a required top-level body member.
    for (case, value) in [
        ("a declared loop setting in the wrong case", "allow"),
        ("a loop setting of no enum", "Block"),
    ] {
        rows.push(refused(
            case,
            value,
            "recursiveLoop",
            STATED_RECURSIVE_LOOPS,
            put_recursion_config(PROBE_FUNCTION, value),
        ));
    }

    rows
}

#[tokio::test]
async fn a_value_outside_an_enums_set_is_refused_stating_that_set_in_awss_own_order() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, PROBE_FUNCTION).await;

    for row in refusal_rows() {
        let case = row.case;
        let answer = dispatch(&router, &row.request).await;
        assert_eq!(
            answer.status,
            400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status,
            answer.text()
        );
        let code = answer.error_code();
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {code:?}"
        );
        let expected = row.expected();
        let message = answer.message();
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// One control row: a value its enum DOES declare, which no clause about an enum value set
/// may be answered with.
struct Admitted {
    case: String,
    request: Request,
}

/// The catalog of control rows: every value each of the six enums declares, on the same
/// operations the refusal rows drive.
fn admitted_rows() -> Vec<Admitted> {
    let mut rows = Vec::new();
    for value in DECLARED_LOG_TYPES {
        rows.push(Admitted {
            case: format!("the declared log type {value:?} on the buffered invocation"),
            request: invoke(value),
        });
        rows.push(Admitted {
            case: format!("the declared log type {value:?} on the streaming invocation"),
            request: invoke_with_response_stream(value),
        });
    }
    for value in DECLARED_SYSTEM_LOG_LEVELS {
        rows.push(Admitted {
            case: format!("the declared system log level {value:?}"),
            request: update_system_log_level(value),
        });
    }
    for (index, value) in DECLARED_METRIC_TYPES.iter().enumerate() {
        rows.push(Admitted {
            case: format!("the declared metric type {value:?}"),
            request: create_capacity_provider(&format!("admitted-metric-{index}"), &[value]),
        });
    }
    for value in DECLARED_CODE_SIGNING_POLICIES {
        rows.push(Admitted {
            case: format!("the declared code signing policy {value:?}"),
            request: create_code_signing_config(value),
        });
    }
    for value in DECLARED_AUTH_TYPES {
        rows.push(Admitted {
            case: format!("the declared function url auth type {value:?}"),
            request: create_function_url_config(PROBE_FUNCTION, value),
        });
    }
    for value in DECLARED_RECURSIVE_LOOPS {
        rows.push(Admitted {
            case: format!("the declared recursive loop setting {value:?}"),
            request: put_recursion_config(PROBE_FUNCTION, value),
        });
    }
    rows
}

#[tokio::test]
async fn every_value_an_enum_declares_states_no_enum_value_set_at_all() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_function(&router, PROBE_FUNCTION).await;

    for row in admitted_rows() {
        let case = &row.case;
        let answer = dispatch(&router, &row.request).await;
        let message = answer.message();
        assert!(
            !message.contains(ENUM_CLAUSE),
            "case {case:?}: a value the enum declares must not be told it is outside the set, \
             got HTTP {} {message:?}",
            answer.status
        );
    }
}

#[tokio::test]
async fn an_admitted_value_is_stored_and_read_back_through_its_own_read() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // `CodeSigningPolicy`: each declared value is stored on its own configuration and read
    // back through `GetCodeSigningConfig`.
    for policy in DECLARED_CODE_SIGNING_POLICIES {
        let case = format!("code signing policy {policy:?}");
        let created = dispatch(&router, &create_code_signing_config(policy)).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected the modelled 201, got {} {}",
            created.status,
            created.text()
        );
        let arn = created.json()["CodeSigningConfig"]["CodeSigningConfigArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create answers an ARN: {}", created.text()))
            .to_string();
        let read = call(
            &router,
            "GET",
            &format!("{CODE_SIGNING_CONFIGS_URI}/{arn}"),
            Value::Null,
        )
        .await;
        let stored = read.json()["CodeSigningConfig"]["CodeSigningPolicies"]
            ["UntrustedArtifactOnDeployment"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            stored, *policy,
            "case {case:?}: expected the read to report {policy:?}, got {stored:?} in {}",
            read.text()
        );
    }

    // `CapacityProviderPredefinedMetricType`: both declared values on one provider's scaling
    // policies, read back through `GetCapacityProvider`.
    let case = "both declared metric types on one provider";
    let created = dispatch(
        &router,
        &create_capacity_provider("round-trip-metrics", DECLARED_METRIC_TYPES),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "case {case:?}: expected the modelled 202, got {} {}",
        created.status,
        created.text()
    );
    let read = call(
        &router,
        "GET",
        &format!("{CAPACITY_PROVIDERS_URI}/round-trip-metrics"),
        Value::Null,
    )
    .await;
    let reported: Vec<String> = read.json()["CapacityProvider"]["CapacityProviderScalingConfig"]
        ["ScalingPolicies"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|policy| {
            policy["PredefinedMetricType"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(
        reported,
        DECLARED_METRIC_TYPES
            .iter()
            .map(|value| (*value).to_string())
            .collect::<Vec<_>>(),
        "case {case:?}: expected the read to report {DECLARED_METRIC_TYPES:?}, got {reported:?} \
         in {}",
        read.text()
    );

    // `FunctionUrlAuthType`: one function per declared value, read back through
    // `GetFunctionUrlConfig`.
    for (index, auth_type) in DECLARED_AUTH_TYPES.iter().enumerate() {
        let case = format!("function url auth type {auth_type:?}");
        let function = format!("round-trip-url-{index}");
        create_function(&router, &function).await;
        let created = dispatch(&router, &create_function_url_config(&function, auth_type)).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected the modelled 201, got {} {}",
            created.status,
            created.text()
        );
        let read = call(
            &router,
            "GET",
            &format!("/2021-10-31/functions/{function}/url"),
            Value::Null,
        )
        .await;
        let stored = read.json()["AuthType"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            stored, *auth_type,
            "case {case:?}: expected the read to report {auth_type:?}, got {stored:?} in {}",
            read.text()
        );
    }

    // `RecursiveLoop`: both declared values put on one function in turn, each read back
    // through `GetFunctionRecursionConfig`.
    let function = "round-trip-recursion";
    create_function(&router, function).await;
    for recursive_loop in DECLARED_RECURSIVE_LOOPS {
        let case = format!("recursive loop {recursive_loop:?}");
        let put = dispatch(&router, &put_recursion_config(function, recursive_loop)).await;
        assert_eq!(
            put.status,
            200,
            "case {case:?}: expected the modelled 200, got {} {}",
            put.status,
            put.text()
        );
        let read = call(
            &router,
            "GET",
            &format!("/2024-08-31/functions/{function}/recursion-config"),
            Value::Null,
        )
        .await;
        let stored = read.json()["RecursiveLoop"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            stored, *recursive_loop,
            "case {case:?}: expected the read to report {recursive_loop:?}, got {stored:?} in {}",
            read.text()
        );
    }

    // `SystemLogLevel`: each declared level is stored on the function's logging
    // configuration and read back through `GetFunctionConfiguration`. A configuration update
    // is admitted only once the create's own span has elapsed, so the function is polled to
    // `Active` first.
    create_function(&router, PROBE_FUNCTION).await;
    await_function_settled(
        &router,
        "the function the logging configuration is put on",
        PROBE_FUNCTION,
    )
    .await;
    for level in DECLARED_SYSTEM_LOG_LEVELS {
        let case = format!("system log level {level:?}");
        let updated = dispatch(&router, &update_system_log_level(level)).await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: expected the modelled 200, got {} {}",
            updated.status,
            updated.text()
        );
        await_function_settled(&router, &case, PROBE_FUNCTION).await;
        let read = call(
            &router,
            "GET",
            &format!("{FUNCTIONS_URI}/{PROBE_FUNCTION}/configuration"),
            Value::Null,
        )
        .await;
        let stored = read.json()["LoggingConfig"]["SystemLogLevel"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            stored, *level,
            "case {case:?}: expected the read to report {level:?}, got {stored:?} in {}",
            read.text()
        );
    }
}
