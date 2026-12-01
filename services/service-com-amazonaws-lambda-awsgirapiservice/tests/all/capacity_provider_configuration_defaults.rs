// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the configuration a capacity provider RUNS UNDER, which is what
//! every operation that answers a `CapacityProvider` reports.
//!
//! The rule under test: a capacity provider's scaling, its instance requirements and its
//! telemetry are always in force, so a read reports them with the service's own default for
//! each member the request left unset — the scaling mode `Auto`, the single instance
//! architecture `x86_64`, the log group `/aws/lambda/capacity-provider/<provider name>` (the
//! default the model's `CapacityProviderLoggingConfig$LogGroup` documentation states) and the
//! system log level `INFO` — while a member Lambda holds no default for (the propagated tags,
//! the encryption key) stays absent until a caller names one. A member the request DID state
//! is reported exactly as supplied, and the same answer comes back from the create, from
//! `GetCapacityProvider`, from an update and from a `ListCapacityProviders` entry.
//!
//! The rows differ along what the rule generalises over: which of the three structures the
//! request states, which member inside each of them it states, each value the two enums
//! declare, a custom log group, and a request that states none of them at all.
//!
//! [`with_configuration_defaults`] is the rule written once: the suites that compare a
//! reported provider against the request that configured it
//! ([`crate::capacity_providers`], [`crate::capacity_provider_bounds`] and
//! [`crate::capacity_provider_update`]) read it from here, so one rule cannot be stated two
//! ways.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateCapacityProvider` and `ListCapacityProviders` are bound, from
/// `smithy_query(query="operation", operation="CreateCapacityProvider")`
/// (`POST /2025-11-30/capacity-providers`).
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`,
/// which is what routes a request here. Nothing in it is verified: the harness turns request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed operator role ARN, satisfying the model's `RoleArn` pattern
/// (`^arn:(aws[a-zA-Z-]*)?:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`).
const OPERATOR_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-capacity";

/// The one `CapacityProviderPredefinedMetricType` the model declares.
const PREDEFINED_METRIC: &str = "LambdaCapacityProviderAverageCPUUtilization";

/// The `ScalingMode` a provider scales under until a caller names the other one, from the
/// model's `CapacityProviderScalingMode` enum (`smithy_query(query="shape",
/// shape="CapacityProviderScalingMode")`: `Auto | Manual`).
pub(crate) const DEFAULT_SCALING_MODE: &str = "Auto";

/// The other mode that enum declares, so a row can differ in the mode it names.
const OTHER_SCALING_MODE: &str = "Manual";

/// The single instance architecture a provider launches compute under until a caller names
/// one: the default value AWS documents for the instruction set a Lambda workload runs on,
/// whose value set is the model's `Architecture` enum (`smithy_query(query="shape",
/// shape="Architecture")`: `x86_64 | arm64`).
pub(crate) const DEFAULT_ARCHITECTURE: &str = "x86_64";

/// The other architecture that enum declares.
const OTHER_ARCHITECTURE: &str = "arm64";

/// The level a provider's system logs are filtered at until a caller names one ("Default:
/// INFO", which AWS documents for the member; the value set is the model's `SystemLogLevel`
/// enum — `smithy_query(query="shape", shape="SystemLogLevel")`: `DEBUG | INFO | WARN`).
pub(crate) const DEFAULT_SYSTEM_LOG_LEVEL: &str = "INFO";

/// The default CloudWatch log group of the capacity provider `provider`, which the model's
/// `CapacityProviderLoggingConfig$LogGroup` documentation states: "By default, Lambda capacity
/// providers send logs to a default log group named
/// `/aws/lambda/capacity-provider/<capacity provider name>`."
pub(crate) fn default_log_group(provider: &str) -> String {
    format!("/aws/lambda/capacity-provider/{provider}")
}

/// `configuration` as the provider `provider` REPORTS it: every member it states, plus the
/// service default for each member of the three always-in-force structures it leaves unset.
///
/// This is the rule itself, so the suites that compare a reported provider against the
/// request that configured it all apply it from here.
pub(crate) fn with_configuration_defaults(configuration: &Value, provider: &str) -> Value {
    let mut effective = configuration.clone();
    let Value::Object(members) = &mut effective else {
        return effective;
    };

    let mut scaling = object_of(members.get("CapacityProviderScalingConfig"));
    scaling
        .entry("ScalingMode")
        .or_insert_with(|| json!(DEFAULT_SCALING_MODE));
    members.insert(
        "CapacityProviderScalingConfig".to_string(),
        Value::Object(scaling),
    );

    let mut requirements = object_of(members.get("InstanceRequirements"));
    requirements
        .entry("Architectures")
        .or_insert_with(|| json!([DEFAULT_ARCHITECTURE]));
    members.insert(
        "InstanceRequirements".to_string(),
        Value::Object(requirements),
    );

    let mut telemetry = object_of(members.get("TelemetryConfig"));
    let mut logging = object_of(telemetry.get("LoggingConfig"));
    logging
        .entry("SystemLogLevel")
        .or_insert_with(|| json!(DEFAULT_SYSTEM_LOG_LEVEL));
    logging
        .entry("LogGroup")
        .or_insert_with(|| json!(default_log_group(provider)));
    telemetry.insert("LoggingConfig".to_string(), Value::Object(logging));
    members.insert("TelemetryConfig".to_string(), Value::Object(telemetry));

    effective
}

/// The members of `value` when it is an object, and no members at all otherwise — which is
/// what an absent structure contributes.
fn object_of(value: Option<&Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(members)) => members.clone(),
        _ => Map::new(),
    }
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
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

    /// The `CapacityProvider` the create, the read and the update all answer with.
    fn provider(&self) -> Value {
        self.json()
            .get("CapacityProvider")
            .cloned()
            .unwrap_or(Value::Null)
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

/// Dispatch one JSON request.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// The three structures the rule is about, as one answer reports them.
fn reported_structures(answer: &Answer) -> Value {
    let provider = answer.provider();
    json!({
        "CapacityProviderScalingConfig": provider["CapacityProviderScalingConfig"].clone(),
        "InstanceRequirements": provider["InstanceRequirements"].clone(),
        "TelemetryConfig": provider["TelemetryConfig"].clone(),
    })
}

/// The same three structures as the rule says the provider `provider` must report them,
/// given the body that configured it.
fn expected_structures(configured: &Value, provider: &str) -> Value {
    let effective = with_configuration_defaults(configured, provider);
    json!({
        "CapacityProviderScalingConfig": effective["CapacityProviderScalingConfig"].clone(),
        "InstanceRequirements": effective["InstanceRequirements"].clone(),
        "TelemetryConfig": effective["TelemetryConfig"].clone(),
    })
}

/// A create request body for `provider` with the members of `extras` merged in.
fn create_request(provider: &str, extras: &Value) -> Value {
    let mut body = json!({
        "CapacityProviderName": provider,
        "VpcConfig": { "SubnetIds": ["subnet-10000000"], "SecurityGroupIds": [] },
        "PermissionsConfig": { "CapacityProviderOperatorRoleArn": OPERATOR_ROLE },
    });
    if let (Value::Object(target), Value::Object(members)) = (&mut body, extras) {
        for (member, value) in members {
            target.insert(member.clone(), value.clone());
        }
    }
    body
}

/// One row: the optional configuration a create states, and the provider it is stored under.
struct DefaultsCase {
    name: &'static str,
    provider: &'static str,
    extras: Value,
}

/// The rows. Each states a different part of the three always-in-force structures — none of
/// them, one member of one, every member of one, each value of each enum, a log group of the
/// caller's own — so every member that carries a default is exercised both defaulted and
/// supplied.
fn defaults_cases() -> Vec<DefaultsCase> {
    vec![
        DefaultsCase {
            name: "nothing but the required configuration",
            provider: "defaults-provider",
            extras: json!({}),
        },
        DefaultsCase {
            name: "a scaling configuration that names no mode",
            provider: "no-mode-provider",
            extras: json!({ "CapacityProviderScalingConfig": { "MaxVCpuCount": 12 } }),
        },
        DefaultsCase {
            name: "a scaling configuration naming the other mode the enum declares",
            provider: "manual-provider",
            extras: json!({
                "CapacityProviderScalingConfig": {
                    "MaxVCpuCount": 12,
                    "ScalingMode": OTHER_SCALING_MODE,
                    "ScalingPolicies": [{
                        "PredefinedMetricType": PREDEFINED_METRIC,
                        "TargetValue": 42.5,
                    }],
                },
            }),
        },
        DefaultsCase {
            name: "instance requirements that name no architecture",
            provider: "no-architecture-provider",
            extras: json!({
                "InstanceRequirements": { "ExcludedInstanceTypes": ["t2.nano"] },
            }),
        },
        DefaultsCase {
            name: "instance requirements naming the other architecture the enum declares",
            provider: "arm-provider",
            extras: json!({
                "InstanceRequirements": {
                    "Architectures": [OTHER_ARCHITECTURE],
                    "AllowedInstanceTypes": ["c7g.large"],
                },
            }),
        },
        DefaultsCase {
            name: "a telemetry configuration naming only a log group of the caller's own",
            provider: "own-group-provider",
            extras: json!({
                "TelemetryConfig": { "LoggingConfig": { "LogGroup": "/custom/capacity" } },
            }),
        },
        DefaultsCase {
            name: "a telemetry configuration naming only the highest level of detail",
            provider: "debug-provider",
            extras: json!({
                "TelemetryConfig": { "LoggingConfig": { "SystemLogLevel": "DEBUG" } },
            }),
        },
        DefaultsCase {
            name: "a telemetry configuration naming both halves",
            provider: "configured-telemetry-provider",
            extras: json!({
                "TelemetryConfig": {
                    "LoggingConfig": { "SystemLogLevel": "WARN", "LogGroup": "provider-logs" },
                },
            }),
        },
        DefaultsCase {
            name: "every one of the three structures, each stated whole",
            provider: "fully-configured-provider",
            extras: json!({
                "CapacityProviderScalingConfig": {
                    "MaxVCpuCount": 64,
                    "ScalingMode": DEFAULT_SCALING_MODE,
                    "ScalingPolicies": [{
                        "PredefinedMetricType": PREDEFINED_METRIC,
                        "TargetValue": 55.5,
                    }],
                },
                "InstanceRequirements": { "Architectures": [DEFAULT_ARCHITECTURE] },
                "TelemetryConfig": {
                    "LoggingConfig": { "SystemLogLevel": "INFO", "LogGroup": "/aws/lambda/cp" },
                },
            }),
        },
    ]
}

#[tokio::test]
async fn a_provider_reports_the_configuration_it_runs_under_on_every_read() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for case in defaults_cases() {
        let request = create_request(case.provider, &case.extras);
        let expected = expected_structures(&request, case.provider);

        let created = call(&router, "POST", CAPACITY_PROVIDERS_URI, &request).await;
        assert_eq!(
            created.status,
            202,
            "case {:?}: expected 202 from CreateCapacityProvider, got {} {}",
            case.name,
            created.status,
            created.text()
        );
        assert_eq!(
            reported_structures(&created),
            expected,
            "case {:?}: the create must answer the configuration in effect {expected}, got {}",
            case.name,
            created.text()
        );

        // The same configuration comes back out of the store, so what the create answered
        // was the record rather than a one-off rendering of the request.
        let read = call(
            &router,
            "GET",
            &format!("{CAPACITY_PROVIDERS_URI}/{}", case.provider),
            &Value::Null,
        )
        .await;
        assert_eq!(
            (read.status, reported_structures(&read)),
            (200, expected.clone()),
            "case {:?}: GetCapacityProvider must report {expected}, got {} {}",
            case.name,
            read.status,
            read.text()
        );

        // A member there is no default for is reported only when a caller named one: no
        // provider here stated a tag propagation or an encryption key, so neither is there.
        for absent in ["PropagateTags", "KmsKeyArn"] {
            assert_eq!(
                read.provider().get(absent),
                None,
                "case {:?}: expected no {absent} on a provider that stated none, got {}",
                case.name,
                read.text()
            );
        }
    }

    // Every provider created above is reported in the listing exactly as the single-record
    // read reports it — one projection, so a client enumerating providers can filter on the
    // configuration they run under.
    let listed = call(&router, "GET", CAPACITY_PROVIDERS_URI, &Value::Null).await;
    assert_eq!(
        listed.status,
        200,
        "expected 200 from ListCapacityProviders, got {} {}",
        listed.status,
        listed.text()
    );
    let entries = match listed.json().get("CapacityProviders") {
        Some(Value::Array(entries)) => entries.clone(),
        other => panic!("expected a CapacityProviders list, got {other:?}"),
    };
    for case in defaults_cases() {
        let request = create_request(case.provider, &case.extras);
        let expected = expected_structures(&request, case.provider);
        let read = call(
            &router,
            "GET",
            &format!("{CAPACITY_PROVIDERS_URI}/{}", case.provider),
            &Value::Null,
        )
        .await;
        let entry = entries
            .iter()
            .find(|entry| entry["CapacityProviderArn"] == read.provider()["CapacityProviderArn"])
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the listing must report the provider, got {}",
                    case.name,
                    listed.text()
                )
            });
        let listed_structures = json!({
            "CapacityProviderScalingConfig": entry["CapacityProviderScalingConfig"].clone(),
            "InstanceRequirements": entry["InstanceRequirements"].clone(),
            "TelemetryConfig": entry["TelemetryConfig"].clone(),
        });
        assert_eq!(
            listed_structures, expected,
            "case {:?}: the listing entry must report {expected}, got {listed_structures}",
            case.name
        );
    }
}

#[tokio::test]
async fn an_update_that_replaces_a_structure_reports_the_defaults_of_what_it_left_unset() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let provider = "updated-defaults-provider";
    let created = call(
        &router,
        "POST",
        CAPACITY_PROVIDERS_URI,
        &create_request(
            provider,
            &json!({
                "CapacityProviderScalingConfig": {
                    "MaxVCpuCount": 64,
                    "ScalingMode": OTHER_SCALING_MODE,
                },
                "TelemetryConfig": {
                    "LoggingConfig": { "SystemLogLevel": "WARN", "LogGroup": "/custom/capacity" },
                },
            }),
        ),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "the create must be accepted, got {} {}",
        created.status,
        created.text()
    );

    // An update replaces the member it states WHOLE, so what it leaves unset inside that
    // member is unset again — and therefore reported at its default.
    let update = json!({
        "CapacityProviderScalingConfig": { "MaxVCpuCount": 8 },
        "TelemetryConfig": { "LoggingConfig": { "SystemLogLevel": "DEBUG" } },
    });
    let updated = call(
        &router,
        "PUT",
        &format!("{CAPACITY_PROVIDERS_URI}/{provider}"),
        &update,
    )
    .await;
    assert_eq!(
        updated.status,
        202,
        "the update must be accepted, got {} {}",
        updated.status,
        updated.text()
    );
    let expected = expected_structures(&update, provider);
    assert_eq!(
        reported_structures(&updated),
        expected,
        "the update must answer the configuration in effect {expected}, got {}",
        updated.text()
    );

    // And it persisted: the read reports the same thing.
    let read = call(
        &router,
        "GET",
        &format!("{CAPACITY_PROVIDERS_URI}/{provider}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        (read.status, reported_structures(&read)),
        (200, expected.clone()),
        "the read must report {expected}, got {} {}",
        read.status,
        read.text()
    );
}
