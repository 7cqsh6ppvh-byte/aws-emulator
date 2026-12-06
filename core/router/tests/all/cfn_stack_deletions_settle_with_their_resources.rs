// SPDX-License-Identifier: CC0-1.0

//! What a client polling a CloudFormation TEARDOWN is made to wait for.
//!
//! The RULE under test, one level above the recorded case: **a stack deletion owes the removal
//! of the stack's resources in the services that own them and nothing else, so it reports its
//! terminal `DELETE_COMPLETE` to the next read taken once they are gone — not one span of
//! CloudFormation's own later — while a deletion whose resource its owning service is still
//! bringing down goes on reporting `DELETE_IN_PROGRESS` until that service no longer holds
//! it.** A span added after the resources are gone shows a client nothing (it is shorter than
//! the interval anything polls a teardown on) and costs it a whole poll interval per stack, so
//! an estate torn down stack by stack never converges inside the budget a deploy tool gives
//! it.
//!
//! The recorded case is the teardown leg of a multi-stack search-indexing estate, whose
//! eleven legs are graded inside one budget. Here the rule is driven over what it generalises
//! over rather than over that one estate: every row of
//! [`a_deletion_concludes_as_soon_as_its_resources_are_gone`] is a stack of resources whose
//! owning services dispose of them within the call, and each one's `DELETE_COMPLETE` is read
//! ONCE, with no poll loop and no wait — and then checked against the owning services, so the
//! status is only reported because the resources really are gone.
//! [`an_operation_is_held_by_a_resource_its_service_is_still_bringing_up`] is the other half:
//! an Amazon OpenSearch Service domain, which that service takes a span of its own to bring
//! up, holds its stack `CREATE_IN_PROGRESS` for exactly as long as it is not up.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The engine release the deployed domain runs.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// How long a wait on a condition another service's clock owes may take before it is a
/// failure rather than a hang, and how often to look again. Generous on purpose: the outcome
/// must not depend on how fast the host runs.
const DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The emulator as it is ASSEMBLED, on one engine: the services that own the declared types
/// answer the stack's own in-process calls.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One CloudFormation call over its awsQuery wire, answered with the status and the XML body.
async fn cfn(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One `X-Amz-Target` RPC call of the service whose signing name is `signing_name`.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One REST call with no body, answered with the status and whatever JSON it carried.
async fn rest(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("authorization", authorization(signing_name))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, body)
}

/// `CreateStack`, polled to `CREATE_COMPLETE`; answers the stack's own `StackId`.
///
/// The wait is on the CONDITION — a status that is not `…_IN_PROGRESS` — looked at again
/// until it holds or [`DEADLINE`] passes, so nothing is waited out.
async fn deployed(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) -> String {
    let (status, body) = cfn(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack({stack:?}) must be accepted, got {status} with {body}"
    );
    let stack_id = opt_element(&body, "StackId").unwrap_or_default();
    assert!(
        !stack_id.is_empty(),
        "case {case:?}: CreateStack({stack:?}) must publish a StackId, got {body}"
    );
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (code, answer) = cfn(router, "DescribeStacks", &[("StackName", &stack_id)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack:?}) must answer, got {code} with {answer}"
        );
        let reported = opt_element(&answer, "StackStatus").unwrap_or_default();
        if reported == "CREATE_COMPLETE" {
            return stack_id;
        }
        assert!(
            reported.ends_with("_IN_PROGRESS"),
            "case {case:?}: the deployment must complete, got {reported:?} with {answer}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: stack {stack:?} must reach CREATE_COMPLETE; last {reported:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `StackStatus` a read by stack id reports, or `None` where the read is refused.
async fn reported_status(router: &MultiServiceRouter, stack_id: &str) -> Option<String> {
    let (code, body) = cfn(router, "DescribeStacks", &[("StackName", stack_id)]).await;
    (code == 200)
        .then(|| opt_element(&body, "StackStatus"))
        .flatten()
}

/// What a row declares, and how to ask the service that owns it whether it is still there.
#[derive(Debug, Clone, Copy)]
enum Owned {
    /// `AWS::S3::Bucket`, asked of Amazon S3 with a `HeadBucket`.
    Bucket,
    /// `AWS::Logs::LogGroup`, asked of Amazon CloudWatch Logs with `DescribeLogGroups`.
    LogGroup,
    /// `AWS::CloudWatch::Alarm`, asked of Amazon CloudWatch with `DescribeAlarms`.
    Alarm,
}

impl Owned {
    /// The resource as a template declares it, under the physical name `name`.
    fn declared(self, name: &str) -> Value {
        match self {
            Self::Bucket => json!({
                "Type": "AWS::S3::Bucket",
                "Properties": {"BucketName": name},
            }),
            Self::LogGroup => json!({
                "Type": "AWS::Logs::LogGroup",
                "Properties": {"LogGroupName": name, "RetentionInDays": 7},
            }),
            Self::Alarm => json!({
                "Type": "AWS::CloudWatch::Alarm",
                "Properties": {
                    "AlarmName": name,
                    "Namespace": "TeardownProbe",
                    "MetricName": "Documents",
                    "Statistic": "Sum",
                    "Period": 60,
                    "EvaluationPeriods": 1,
                    "Threshold": 0,
                    "ComparisonOperator": "GreaterThanThreshold",
                    "ActionsEnabled": false,
                },
            }),
        }
    }

    /// Whether the service that OWNS this kind of resource still holds `name`.
    async fn still_held(self, router: &MultiServiceRouter, name: &str) -> bool {
        match self {
            Self::Bucket => {
                let (status, _) = rest(router, "s3", "HEAD", &format!("/{name}")).await;
                status == 200
            }
            Self::LogGroup => {
                let (_, answered) = rpc(
                    router,
                    "logs",
                    "Logs_20140328",
                    "DescribeLogGroups",
                    &json!({"logGroupNamePrefix": name}),
                )
                .await;
                answered["logGroups"]
                    .as_array()
                    .is_some_and(|groups| !groups.is_empty())
            }
            Self::Alarm => {
                let (_, answered) = rpc(
                    router,
                    "monitoring",
                    "GraniteServiceVersion20100801",
                    "DescribeAlarms",
                    &json!({"AlarmNames": [name]}),
                )
                .await;
                answered["MetricAlarms"]
                    .as_array()
                    .is_some_and(|alarms| !alarms.is_empty())
            }
        }
    }
}

/// One row: a stack of resources every owning service disposes of within the call that
/// deletes them.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The declared resources, each with the physical name the row gives it.
    resources: &'static [(Owned, &'static str)],
}

/// The table. The rows differ in WHICH services own the resources a teardown has to remove
/// and in HOW MANY of them one stack declares — one resource of one service, several of one
/// service, and a set spread across three — because that is what the rule generalises over:
/// a deletion is concluded by the removals it owes, whatever and however many they are.
const ROWS: &[Row] = &[
    Row {
        case: "one resource, of one owning service",
        stack: "teardown-one",
        resources: &[(Owned::Bucket, "teardown-one-bucket")],
    },
    Row {
        case: "two resources of the same owning service",
        stack: "teardown-pair",
        resources: &[
            (Owned::LogGroup, "/teardown/pair-first"),
            (Owned::LogGroup, "/teardown/pair-second"),
        ],
    },
    Row {
        case: "resources spread across three owning services",
        stack: "teardown-estate",
        resources: &[
            (Owned::Bucket, "teardown-estate-bucket"),
            (Owned::LogGroup, "/teardown/estate"),
            (Owned::Alarm, "teardown-estate-alarm"),
        ],
    },
];

/// RULE: a deletion whose resources the owning services have disposed of reports
/// `DELETE_COMPLETE` to the NEXT read — the one taken straight after the call, with no poll
/// loop and no wait — and the name it was deployed under stops resolving. The status is
/// backed: every resource the stack declared is gone in the service that owned it.
#[tokio::test]
async fn a_deletion_concludes_as_soon_as_its_resources_are_gone() {
    let router = build_router();
    for row in ROWS {
        let case = row.case;
        let template = json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": row
                .resources
                .iter()
                .enumerate()
                .map(|(index, (owned, name))| {
                    (format!("Declared{index}"), owned.declared(name))
                })
                .collect::<serde_json::Map<String, Value>>(),
        })
        .to_string();
        let stack_id = deployed(&router, case, row.stack, &template).await;

        // The premise: every declared resource really is in the service that owns it, so the
        // teardown below has something to remove.
        for (owned, name) in row.resources {
            assert!(
                owned.still_held(&router, name).await,
                "case {case:?}: the deployment must leave {name:?} in the service that owns \
                 it ({owned:?})"
            );
        }

        let (status, body) = cfn(&router, "DeleteStack", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack({:?}) must be accepted, got {status} with {body}",
            row.stack
        );

        // THE RULE: the very next read reports the deletion concluded.
        let reported = reported_status(&router, &stack_id).await;
        assert_eq!(
            reported.as_deref(),
            Some("DELETE_COMPLETE"),
            "case {case:?}: the read taken straight after the accepted delete must report \
             DELETE_COMPLETE, got {reported:?}"
        );

        // ...and it is not a status that outran the work: every resource is gone in the
        // service that owned it.
        for (owned, name) in row.resources {
            assert!(
                !owned.still_held(&router, name).await,
                "case {case:?}: {name:?} must be gone in the service that owns it ({owned:?}) \
                 by the time the stack reports DELETE_COMPLETE"
            );
        }

        // ...and the NAME resolves to no stack, which is what a deleted stack answers ("if
        // the stack has been deleted, you must specify the unique stack ID").
        let (code, answer) = cfn(&router, "DescribeStacks", &[("StackName", row.stack)]).await;
        assert_eq!(
            code, 400,
            "case {case:?}: the deleted stack's name must resolve nothing, got {code} with \
             {answer}"
        );
    }
}

/// RULE (the other half): a stack operation is held `*_IN_PROGRESS` for exactly as long as
/// the service that owns one of its resources has not reported that resource ready — the hold
/// is the owning service's own span, not one CloudFormation adds on top of it. An Amazon
/// OpenSearch Service domain takes such a span to come up, and its stack's create is reported
/// in progress for the whole of it.
///
/// This is what keeps the rule above honest: a conclusion the resources owe is reported as
/// soon as they are settled and not before.
#[tokio::test]
async fn an_operation_is_held_by_a_resource_its_service_is_still_bringing_up() {
    let case = "a stack whose domain Amazon OpenSearch Service is still bringing up";
    let router = build_router();
    let domain = "teardown-domain";
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "SearchDomain": {
                "Type": "AWS::OpenSearchService::Domain",
                "Properties": {
                    "DomainName": domain,
                    "EngineVersion": ENGINE_VERSION,
                    "ClusterConfig": {"InstanceType": "t3.small.search", "InstanceCount": 1},
                },
            },
        },
    })
    .to_string();
    let (status, body) = cfn(
        &router,
        "CreateStack",
        &[
            ("StackName", "teardown-search"),
            ("TemplateBody", &template),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} with {body}"
    );
    let stack_id = opt_element(&body, "StackId").unwrap_or_default();

    // Every sample, from the one taken straight after the call onwards, is held to the
    // relation the rule states: the stack is reported complete only once that service reports
    // the domain created and no longer processing, which is what its own API says ready is
    // (`DomainStatus$Created` "true if domain creation is complete", `DomainStatus$Processing`
    // "true if OpenSearch Service is processing configuration changes").
    let deadline = Instant::now() + DEADLINE;
    let mut samples = 0usize;
    loop {
        let reported = reported_status(&router, &stack_id).await;
        let (_, described) = rest(
            &router,
            "es",
            "GET",
            &format!("/2021-01-01/opensearch/domain/{domain}"),
        )
        .await;
        let reported_domain = &described["DomainStatus"];
        let up = reported_domain["Created"].as_bool().unwrap_or(false)
            && !reported_domain["Processing"].as_bool().unwrap_or(false);
        samples += 1;
        // The two reads above are taken one after the other, so the instant the domain's own
        // span comes due can fall BETWEEN them: the stack read is taken before that instant and
        // reports the create in progress, while the domain read taken after it reports the
        // domain up. That pair says nothing about the relation under test, so re-read the stack
        // AFTER the domain's read and hold the rule to a stack status read no earlier than the
        // domain status it is compared with.
        let reported = if up && reported.as_deref() == Some("CREATE_IN_PROGRESS") {
            reported_status(&router, &stack_id).await
        } else {
            reported
        };
        match reported.as_deref() {
            Some("CREATE_IN_PROGRESS") => assert!(
                !up,
                "case {case:?}: sample {samples}: the stack is still in progress, so the \
                 domain it is waiting for must not be reported up yet, got {described}"
            ),
            Some("CREATE_COMPLETE") => {
                assert!(
                    up,
                    "case {case:?}: sample {samples}: the stack must not be reported complete \
                     before Amazon OpenSearch Service reports the domain up, got {described}"
                );
                assert!(
                    samples > 1,
                    "case {case:?}: the read taken straight after the call must still report \
                     the create in progress, because the domain is still coming up; got \
                     {reported:?} on the first sample"
                );
                return;
            }
            other => panic!(
                "case {case:?}: sample {samples}: expected a create status, got {other:?}"
            ),
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the create must conclude once the domain is up; last {reported:?} \
             after {samples} samples"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}
