// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation-provisioned METERED REST api, driven on the emulator a customer STARTS:
//! the built binary, on its own port, with request authentication on, reached over TLS — the
//! stack's own calls signed, the keyed invokes of the deployed stage carrying no credential at
//! all, as a client calling an api key-protected endpoint sends them.
//!
//! The RULE under test: **a usage plan's `quota` is a BUDGET of requests per metering period
//! counted per `(usage plan, API key)` pair, and the plan's own usage data is "indexed over
//! the API keys in a usage plan" (`Usage$items`) from the moment the plan meters a key — so
//! `GetUsage` reports that key's daily `[used, remaining]` log before the key has sent
//! anything, the deployed stage serves the keyed requests the period still has room for, and
//! it refuses every later one carrying that key with the quota's own gateway response (HTTP
//! 429, the message "Limit Exceeded", never the throttle's "Too Many Requests").**
//!
//! The rows differ along what the rule generalises over: WHICH of the two addresses this
//! emulator serves one deployed stage at each keyed call reaches it by — the api's own
//! `execute-api` host, and that endpoint carried in the path behind the reserved data-plane
//! prefix — since the period's budget belongs to the `(plan, key)` pair and not to the
//! address a client happened to be handed.
//!
//! Three crates have to agree for that to hold on a RUNNING emulator — CloudFormation makes
//! the control-plane calls, API Gateway serves them, enforces the quota at the invoke URL and
//! answers the usage read, and the router mounts all of it on one engine — and the
//! configuration a client runs differs from a router a test assembles in its own process: the
//! credentials are verified, every call arrives over its own TLS connection, and one process
//! serves the control plane and the api's own `execute-api` host. This suite is the one that
//! pins the whole sequence THERE; what the metering generalises over is spanned in process by
//! `crate::cloudformation_usage_plan_quota_metering` and by the API Gateway crate's own
//! `usage_plan_report_index` and `usage_plan_usage_report` suites. ONE start, ONE deployment,
//! since starting the binary costs what starting the emulator costs.

use serde_json::{json, Value};
use service_com_amazonaws_apigateway_backplanecontrolservice::state::{
    usage_date_string, usage_today,
};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, output, Started, REGION};

/// The stage the template deploys, which the plan meters.
const STAGE: &str = "prod";

/// The quota the template states: three requests a day, which is what the keyed calls below
/// are admitted against.
const QUOTA_LIMIT: i64 = 3;

/// The body a request past the period's budget is refused with, in full: the `QUOTA_EXCEEDED`
/// gateway response's own message, which is what tells a spent quota apart from the throttle's
/// `Too Many Requests`.
const LIMIT_EXCEEDED: &str = "Limit Exceeded";

/// The message the THROTTLE answers with, which no row here may ever be refused with.
const TOO_MANY_REQUESTS: &str = "Too Many Requests";

/// The stack a client deploys: the api, the key-required `MOCK` method under a resource of
/// its own, the deployment and stage that serve it, and the key, plan and association that
/// meter it — the plan naming the stage through `Ref`, as a template that deploys both does.
fn template(name: &str) -> String {
    json!({
        "Resources": {
            "RestApi": {
                "Type": "AWS::ApiGateway::RestApi",
                "Properties": { "Name": name }
            },
            "UsageResource": {
                "Type": "AWS::ApiGateway::Resource",
                "Properties": {
                    "RestApiId": { "Ref": "RestApi" },
                    "ParentId": { "Fn::GetAtt": ["RestApi", "RootResourceId"] },
                    "PathPart": "usage"
                }
            },
            "Method": {
                "Type": "AWS::ApiGateway::Method",
                "Properties": {
                    "RestApiId": { "Ref": "RestApi" },
                    "ResourceId": { "Ref": "UsageResource" },
                    "HttpMethod": "GET",
                    "AuthorizationType": "NONE",
                    "ApiKeyRequired": true,
                    "Integration": {
                        "Type": "MOCK",
                        "RequestTemplates": { "application/json": "{\"statusCode\": 200}" },
                        "IntegrationResponses": [{ "StatusCode": "200" }]
                    },
                    "MethodResponses": [{ "StatusCode": "200" }]
                }
            },
            "Deployment": {
                "Type": "AWS::ApiGateway::Deployment",
                "DependsOn": ["Method"],
                "Properties": { "RestApiId": { "Ref": "RestApi" } }
            },
            "ApiStage": {
                "Type": "AWS::ApiGateway::Stage",
                "Properties": {
                    "RestApiId": { "Ref": "RestApi" },
                    "DeploymentId": { "Ref": "Deployment" },
                    "StageName": STAGE
                }
            },
            "MyApiKey": {
                "Type": "AWS::ApiGateway::ApiKey",
                "Properties": { "Enabled": true }
            },
            "MyUsagePlan": {
                "Type": "AWS::ApiGateway::UsagePlan",
                "Properties": {
                    "ApiStages": [
                        { "ApiId": { "Ref": "RestApi" }, "Stage": { "Ref": "ApiStage" } }
                    ],
                    "Quota": { "Limit": QUOTA_LIMIT, "Period": "DAY" }
                }
            },
            "PlanKey": {
                "Type": "AWS::ApiGateway::UsagePlanKey",
                "Properties": {
                    "KeyId": { "Ref": "MyApiKey" },
                    "KeyType": "API_KEY",
                    "UsagePlanId": { "Ref": "MyUsagePlan" }
                }
            }
        },
        "Outputs": {
            "ApiId": { "Value": { "Ref": "RestApi" } },
            "StageName": { "Value": { "Ref": "ApiStage" } },
            "PlanId": { "Value": { "Ref": "MyUsagePlan" } },
            "KeyId": { "Value": { "Ref": "MyApiKey" } }
        }
    })
    .to_string()
}

/// One read of the plan's usage data over the interval `from` through `through`, narrowed to
/// `key`, as a client reads it: a signed control-plane call answered as JSON.
fn usage_of(
    emulator: &Started,
    case: &str,
    plan: &str,
    key: &str,
    from: &str,
    through: &str,
) -> Value {
    let (status, body) = emulator.call(
        "apigateway",
        "GET",
        &format!("/usageplans/{plan}/usage?startDate={from}&endDate={through}&keyId={key}"),
        &[("content-type", "application/json")],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetUsage, got {status} with {body}"
    );
    serde_json::from_str(&body).unwrap_or(Value::Null)
}

#[test]
fn a_stack_declared_quota_meters_the_keyed_calls_of_the_emulator_a_client_starts() {
    let case = "a stack-provisioned metered api on a started emulator";
    let emulator = Started::start();
    let stack = "started-usage-plan-quota";
    let outputs = deployed(&emulator, case, stack, &template(&format!("{stack}-api")));
    let api = output(&outputs, case, "ApiId");
    let stage = output(&outputs, case, "StageName");
    let plan = output(&outputs, case, "PlanId");
    let key = output(&outputs, case, "KeyId");
    assert_eq!(
        stage, STAGE,
        "case {case:?}: the stack must publish the stage it deployed, got {stage:?}"
    );

    // The key's VALUE is what a client presents, and only a read that asks for it carries it.
    let (status, body) = emulator.call(
        "apigateway",
        "GET",
        &format!("/apikeys/{key}?includeValue=true"),
        &[("content-type", "application/json")],
        Vec::new(),
    );
    let read: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let value = read["value"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: GetApiKey must carry the key's value, got {status} with {body}")
        })
        .to_string();

    // The interval a client reads: yesterday through today, each its own metering period for a
    // DAY quota, so both days open with the plan's whole budget.
    let today = usage_date_string(usage_today());
    let yesterday = usage_date_string(usage_today().pred_opt().expect("a day before today"));

    // BEFORE any keyed call: the plan already meters the key the stack associated, so its
    // usage data is indexed by that key — the days it has sent nothing on, against the whole
    // budget each of those periods opens with.
    let idle = usage_of(&emulator, case, &plan, &key, &yesterday, &today);
    assert_eq!(
        (
            idle["usagePlanId"].as_str(),
            idle["startDate"].as_str(),
            idle["endDate"].as_str()
        ),
        (Some(plan.as_str()), Some(yesterday.as_str()), Some(today.as_str())),
        "case {case:?}: the report must name the plan and the interval it covers, got {idle}"
    );
    assert_eq!(
        idle["values"][&key],
        json!([[0, QUOTA_LIMIT], [0, QUOTA_LIMIT]]),
        "case {case:?}: the metered key must be indexed before it has sent anything, got {idle}"
    );

    // The keyed calls: every one inside the period's budget is served by the method's
    // integration, and the next is refused by the quota — carrying no credential at all, and
    // ALTERNATING the two addresses this emulator serves one stage at (the api's own
    // `execute-api` host, and that endpoint carried in the path behind the reserved
    // data-plane prefix), because the budget belongs to the `(plan, key)` pair and not to
    // whichever address the client reached the stage by.
    let host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let sent = QUOTA_LIMIT + 1;
    let mut answered = Vec::new();
    for ordinal in 0..sent {
        let host_style = ordinal % 2 == 0;
        let (addressed, path) = if host_style {
            (host.clone(), format!("/{stage}/usage"))
        } else {
            (
                emulator.authority(),
                format!("/_aws/execute-api/{api}/{stage}/usage"),
            )
        };
        answered.push(emulator.unsigned(
            &addressed,
            "GET",
            &path,
            &[("x-api-key", value.as_str())],
            Vec::new(),
        ));
    }
    for (ordinal, (status, body)) in answered.iter().enumerate() {
        let inside = i64::try_from(ordinal).expect("a request count") < QUOTA_LIMIT;
        if inside {
            assert_eq!(
                *status,
                200,
                "case {case:?}: request {} of {sent} is inside the period's budget and must be \
                 served, got {status} with {body:?}; the log:\n{}",
                ordinal + 1,
                emulator.log()
            );
        } else {
            assert_eq!(
                *status,
                429,
                "case {case:?}: request {} of {sent} is past the period's budget and must be \
                 refused, got {status} with {body:?}",
                ordinal + 1
            );
            let refusal: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            assert_eq!(
                refusal,
                json!({ "message": LIMIT_EXCEEDED }),
                "case {case:?}: request {} of {sent} must carry the quota's own refusal, never \
                 the throttle's {TOO_MANY_REQUESTS:?}, got {body:?}",
                ordinal + 1
            );
        }
    }

    // And the report counts exactly what the stage counted: today's requests against the
    // budget they left, with yesterday's own period untouched.
    let spent = usage_of(&emulator, case, &plan, &key, &yesterday, &today);
    assert_eq!(
        spent["values"][&key],
        json!([[0, QUOTA_LIMIT], [QUOTA_LIMIT, 0]]),
        "case {case:?}: the report must count the served requests and the quota they left, got \
         {spent}"
    );
}
