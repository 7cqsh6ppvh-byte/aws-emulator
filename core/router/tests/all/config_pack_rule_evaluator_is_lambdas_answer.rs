// SPDX-License-Identifier: CC0-1.0

//! WHICH Config Custom Lambda rule a conformance pack's deployment can create.
//!
//! RULE: a conformance pack's deployment CREATES the Config rules its template declares,
//! and a Config Custom Lambda rule is evaluated by the AWS Lambda function the template
//! points it at — so a function Config could not invoke is a rule nothing would ever
//! evaluate, which is exactly what `PutConfigRule` refuses a caller for
//! (`InsufficientPermissionsException`: "the Lambda function cannot be invoked. Check the
//! function ARN, and check the function's permissions"). A pack declaring such a rule
//! therefore deploys NOTHING: it settles in the modelled `CREATE_FAILED` state with the
//! reason, no CloudFormation stack and none of its rules created. A pack whose declared
//! evaluator Lambda holds AND whose own resource-based policy admits the Config service
//! principal deploys: `CREATE_COMPLETE`, a stack ARN, and the rule readable through
//! `DescribeConfigRules`.
//!
//! This suite lives beside the router because the rule spans two services: the decision is
//! Config's, the facts it decides on are Lambda's — whether the account holds the function,
//! and what that function's own policy allows. Each row therefore asks LAMBDA first, for the
//! very function the template declares, and then requires Config's deployment outcome to
//! agree with that answer, so the two cannot drift apart.
//!
//! The rows differ along what the rule generalises over: a function the account does not
//! hold at all, a function it holds that admits nobody, a function it holds whose policy
//! carries the documented grant, and — as the control that the refusal is about the
//! evaluator rather than about custom rules — an Amazon Web Services-owned rule, which
//! Config evaluates itself and whose deployment asks Lambda nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for: the Region Config asks AWS Lambda about a
/// function in is the one the request's credential scope names.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix of Config (that crate's `OPERATIONS.md`).
const CONFIG_TARGET_PREFIX: &str = "StarlingDoveService";

/// The account id every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// A role ARN inside Lambda's `Role` pattern, for the functions created below.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/evaluator-exec";

/// A deployment package as `Code.ZipFile` carries it: base64 in a JSON body. Nothing here
/// runs the function, so the content is a fixed valid archive rather than a built one.
const ZIP_FILE: &str = "UEsDBAoAAAAAAAAAAAA=";

/// The resource type a conformance pack template declares a Config rule as, from
/// `PutConformancePack`'s own model doc.
const CONFIG_RULE_TYPE: &str = "AWS::Config::ConfigRule";

/// The `Owner` of a rule evaluated by a function of the account's own, and of one evaluated
/// by Config itself (`com.amazonaws.configservice#Owner`).
const OWNER_CUSTOM_LAMBDA: &str = "CUSTOM_LAMBDA";
/// See [`OWNER_CUSTOM_LAMBDA`].
const OWNER_AWS: &str = "AWS";

/// A Config managed rule identifier the control row names.
const MANAGED_IDENTIFIER: &str = "S3_BUCKET_VERSIONING_ENABLED";

/// The service principal Config invokes a rule's evaluator as, which is the principal the
/// function's own resource-based policy has to admit.
const CONFIG_SERVICE_PRINCIPAL: &str = "config.amazonaws.com";

/// The action invoking an evaluator is (`AddPermission$Action`).
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The `ConformancePackState` values a settled deployment reports
/// (`com.amazonaws.configservice#ConformancePackState`).
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const CREATE_FAILED: &str = "CREATE_FAILED";
/// See [`CREATE_COMPLETE`].
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";

/// How long a deployment is given to settle: far more than the span the service owes, so a
/// loaded host cannot fail this suite.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often the deployment is looked at again while it is in flight.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// What Lambda holds for the function a row's template declares, and so what Config's
/// deployment of that row must decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// The account holds no function of that name.
    Nothing,
    /// The account holds the function, and its policy admits nobody.
    FunctionOnly,
    /// The account holds the function and its policy carries the documented grant to the
    /// Config service principal.
    FunctionAndGrant,
}

/// One row: the case, the pack and rule it deploys, the evaluator the template declares
/// (`None` for the Amazon Web Services-owned control), what Lambda holds for it, and
/// whether the deployment is expected to be performed.
struct Row {
    case: &'static str,
    pack: &'static str,
    rule: &'static str,
    evaluator: Option<&'static str>,
    held: Held,
    deploys: bool,
}

/// Config and AWS Lambda over ONE shared engine, as the assembled router mounts them, so
/// Config's in-process callback reaches this very Lambda.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_configservice_starlingdoveservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(engine),
    );
    router
}

/// The SigV4 credential scope that routes a request to `signing_name` in [`REGION`]; the
/// signature itself is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One `awsJson1_1` Config call, as its status and parsed body.
async fn config(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("config.{REGION}.amazonaws.com"))
        .header("authorization", authorization("config"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{CONFIG_TARGET_PREFIX}.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A Config call required to answer 200.
async fn config_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = config(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Lambda call at `uri`, as its status and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = match &body {
        Some(body) => bytes::Bytes::from(body.to_string()),
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("authorization", authorization("lambda"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A conformance pack template declaring one Config rule: `evaluator` names the function a
/// Custom Lambda rule is evaluated by, and a row that names none declares an Amazon Web
/// Services-owned rule instead.
fn template(rule: &str, evaluator: Option<&str>) -> String {
    let source = match evaluator {
        Some(function) => json!({
            "Owner": OWNER_CUSTOM_LAMBDA,
            "SourceIdentifier": function,
        }),
        None => json!({ "Owner": OWNER_AWS, "SourceIdentifier": MANAGED_IDENTIFIER }),
    };
    json!({
        "Resources": {
            "OnlyRule": {
                "Type": CONFIG_RULE_TYPE,
                "Properties": { "ConfigRuleName": rule, "Source": source },
            },
        },
    })
    .to_string()
}

/// The one `ConformancePackStatusDetails` entry for `pack`, once its deployment has
/// settled — a CONDITION, polled, because the span the deployment takes belongs to the
/// service.
async fn settled(router: &MultiServiceRouter, case: &str, pack: &str) -> Value {
    let give_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = config_ok(
            router,
            case,
            "DescribeConformancePackStatus",
            &json!({ "ConformancePackNames": [pack] }),
        )
        .await;
        let entries = body["ConformancePackStatusDetails"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected ConformancePackStatusDetails, got {body}")
            });
        let [entry] = entries.as_slice() else {
            panic!("case {case:?}: expected exactly one status detail for {pack:?}, got {body}");
        };
        if entry["ConformancePackState"].as_str() != Some(CREATE_IN_PROGRESS) {
            return entry.clone();
        }
        assert!(
            Instant::now() < give_up_at,
            "case {case:?}: the deployment of {pack:?} never settled, last status {entry}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The names of every Config rule this account holds.
async fn rule_names(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let body = config_ok(router, case, "DescribeConfigRules", &json!({})).await;
    body["ConfigRules"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected ConfigRules, got {body}"))
        .iter()
        .map(|rule| {
            rule["ConfigRuleName"]
                .as_str()
                .unwrap_or("<no ConfigRuleName>")
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_packs_custom_lambda_rule_is_deployed_exactly_when_lambda_admits_the_invocation() {
    let rows: [Row; 4] = [
        Row {
            case: "a function the account does not hold",
            pack: "absent-evaluator-pack",
            rule: "absent-evaluator-rule",
            evaluator: Some("pack-evaluator-absent"),
            held: Held::Nothing,
            deploys: false,
        },
        Row {
            case: "a function whose policy admits nobody",
            pack: "ungranted-evaluator-pack",
            rule: "ungranted-evaluator-rule",
            evaluator: Some("pack-evaluator-ungranted"),
            held: Held::FunctionOnly,
            deploys: false,
        },
        Row {
            case: "a function whose policy admits Config",
            pack: "granted-evaluator-pack",
            rule: "granted-evaluator-rule",
            evaluator: Some("pack-evaluator-granted"),
            held: Held::FunctionAndGrant,
            deploys: true,
        },
        Row {
            case: "an Amazon Web Services-owned rule, which Config evaluates itself",
            pack: "managed-rule-pack",
            rule: "managed-rule",
            evaluator: None,
            held: Held::Nothing,
            deploys: true,
        },
    ];

    for row in rows {
        let router = router();

        // What AWS Lambda — the only component that can answer it — holds for the function
        // this row declares. Every expectation about Config below is checked against THIS
        // answer, so the two services cannot disagree about one function.
        let mut declared = row.evaluator.map(str::to_string);
        if let Some(function) = row.evaluator {
            if row.held != Held::Nothing {
                let (status, created) = lambda(
                    &router,
                    "POST",
                    "/2015-03-31/functions",
                    Some(json!({
                        "FunctionName": function,
                        "Role": ROLE_ARN,
                        "Runtime": "python3.12",
                        "Handler": "index.handler",
                        "Code": { "ZipFile": ZIP_FILE },
                    })),
                )
                .await;
                assert_eq!(
                    status, 201,
                    "case {:?}: expected HTTP 201 from Lambda CreateFunction, got {status} \
                     with {created}",
                    row.case
                );
                let arn = created["FunctionArn"].as_str().unwrap_or_else(|| {
                    panic!(
                        "case {:?}: CreateFunction must mint an ARN, got {created}",
                        row.case
                    )
                });
                assert_eq!(
                    arn,
                    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{function}"),
                    "case {:?}: expected the modelled function ARN, got {arn:?}",
                    row.case
                );
                // The template declares the rule's evaluator the way AWS documents it: "the
                // Amazon Resource Name (ARN) that Lambda assigns to the function".
                declared = Some(arn.to_string());
            }
            if row.held == Held::FunctionAndGrant {
                let (status, granted) = lambda(
                    &router,
                    "POST",
                    &format!("/2015-03-31/functions/{function}/policy"),
                    Some(json!({
                        "StatementId": "config-rule-invoke",
                        "Action": INVOKE_ACTION,
                        "Principal": CONFIG_SERVICE_PRINCIPAL,
                    })),
                )
                .await;
                assert_eq!(
                    status, 201,
                    "case {:?}: expected HTTP 201 from Lambda AddPermission, got {status} \
                     with {granted}",
                    row.case
                );
            }
            // Lambda's own read of the function, which is what Config asks it.
            let (status, described) = lambda(
                &router,
                "GET",
                &format!("/2015-03-31/functions/{function}/configuration"),
                None,
            )
            .await;
            let expected_status = if row.held == Held::Nothing { 404 } else { 200 };
            assert_eq!(
                status, expected_status,
                "case {:?}: Lambda must answer {expected_status} for {function}, got {status} \
                 with {described}",
                row.case
            );
        }

        config_ok(
            &router,
            row.case,
            "PutConformancePack",
            &json!({
                "ConformancePackName": row.pack,
                "TemplateBody": template(row.rule, declared.as_deref()),
            }),
        )
        .await;

        let detail = settled(&router, row.case, row.pack).await;
        let held = rule_names(&router, row.case).await;

        if row.deploys {
            assert_eq!(
                detail["ConformancePackState"].as_str(),
                Some(CREATE_COMPLETE),
                "case {:?}: a deployment Config can perform completes, got {detail}",
                row.case
            );
            assert!(
                detail["StackArn"].as_str().is_some()
                    && detail["ConformancePackStatusReason"].is_null(),
                "case {:?}: the performed deployment created the stack and carries no reason, \
                 got {detail}",
                row.case
            );
            // The rule it created is Config's own, under the name Config gives a pack's
            // rule: the declared name, suffixed with the pack's id.
            let pack_id = detail["ConformancePackId"].as_str().unwrap_or_else(|| {
                panic!("case {:?}: expected the pack id, got {detail}", row.case)
            });
            assert_eq!(
                held,
                vec![format!("{}-{pack_id}", row.rule)],
                "case {:?}: expected the declared rule deployed under Config's name for it, \
                 got {held:?}",
                row.case
            );
        } else {
            assert_eq!(
                detail["ConformancePackState"].as_str(),
                Some(CREATE_FAILED),
                "case {:?}: a deployment Config cannot perform is {CREATE_FAILED}, got {detail}",
                row.case
            );
            let reason = detail["ConformancePackStatusReason"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {:?}: expected a failure reason, got {detail}", row.case)
                });
            assert!(
                reason.contains(row.rule)
                    && declared
                        .as_deref()
                        .is_some_and(|function| reason.contains(function)),
                "case {:?}: the reason names the declared rule and the function Config could \
                 not invoke, got {reason:?}",
                row.case
            );
            assert!(
                detail.get("StackArn").is_none(),
                "case {:?}: a deployment that created no stack reports no StackArn member at \
                 all, got {detail}",
                row.case
            );
            assert!(
                held.is_empty(),
                "case {:?}: a deployment that failed creates no Config rule, got {held:?}",
                row.case
            );
        }
    }
}
