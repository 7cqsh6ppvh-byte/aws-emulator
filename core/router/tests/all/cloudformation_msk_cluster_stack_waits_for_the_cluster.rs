// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an Amazon MSK cluster reports its create COMPLETE
//! only once Amazon MSK reports that cluster `ACTIVE`.
//!
//! The rule under test: **a resource whose owning service answers its create with the
//! resource in a non-terminal state is CREATE_COMPLETE only once that service's own read
//! reports it ready — so the stack stays CREATE_IN_PROGRESS for as long as that service
//! reports the resource coming up, and a client that reads the resource the instant the
//! stack reports success finds it usable.** Both of an MSK cluster's published types are in
//! that position: `CreateCluster` and `CreateClusterV2` each answer the cluster `CREATING`,
//! and Amazon MSK refuses `GetBootstrapBrokers`, `CreateTopic` and
//! `BatchAssociateScramSecret` on a cluster that is not `ACTIVE`, so a stack that reported
//! success while the cluster was still `CREATING` would hand a deploy pipeline a resource
//! every next call of it is refused. Two crates have to agree for the rule to hold
//! (CloudFormation holds the resource open and polls; Amazon MSK serves the read and moves
//! the state), so the suite lives here rather than in either crate.
//!
//! The two implications are checked in the order that makes each of them race-free, since
//! neither state ever goes backwards: the stack's status is read FIRST and the cluster's
//! state after it, so a cluster still `CREATING` at the later instant was `CREATING` at the
//! earlier one (and the stack must have been in progress then), while a stack already
//! COMPLETE at the earlier instant must read `ACTIVE` at the later one.
//!
//! The rows differ along what the rule generalises over: which of the two published cluster
//! types the template declares, how many broker nodes a provisioned cluster asks for and
//! under which instance type and Kafka version, which client authentication it carries, the
//! Region the stack is deployed in, and whether the template is written in JSON or YAML.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
// The same encoder escapes an ARN for a non-greedy URI label, which is what an SDK sends.
use super::query_wire::{elements, form_encode, opt_element};

/// How long the suite waits for a stack to leave CREATE_IN_PROGRESS before it calls the run
/// a failure: far longer than any span this emulator owes a transition, so the deadline says
/// nothing about how fast the host runs.
const SETTLED_DEADLINE: Duration = Duration::from_secs(60);

/// The cadence an unsettled read is taken again at — a probing interval, not a bound on the
/// transition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The status CloudFormation reports a stack whose create has not finished in.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";

/// The status it reports one whose create finished successfully in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `ClusterState` Amazon MSK reports a cluster it is still provisioning in, and the one
/// it reports a cluster that is up in (`ClusterState` = ACTIVE, CREATING, DELETING, FAILED,
/// HEALING, MAINTENANCE, REBOOTING_BROKER, UPDATING).
const CLUSTER_CREATING: &str = "CREATING";
/// See [`CLUSTER_CREATING`].
const CLUSTER_ACTIVE: &str = "ACTIVE";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way
/// (the credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_kafka_kafka::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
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
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one Amazon MSK read over its restJson1 wire, signed for `region`. The service signs
/// under `kafka`, which is also its endpoint prefix.
async fn kafka(router: &MultiServiceRouter, region: &str, path: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(path)
        .header("host", format!("kafka.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("kafka", region))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The `ClusterInfo.State` Amazon MSK's v2 read reports for `cluster_arn` — the read that
/// serves a cluster of either published type.
async fn cluster_state(
    router: &MultiServiceRouter,
    region: &str,
    cluster_arn: &str,
    case: &str,
) -> String {
    let uri = format!("/api/v2/clusters/{}", form_encode(cluster_arn));
    let (status, answer) = kafka(router, region, &uri).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeClusterV2 on {cluster_arn}, got \
         {status} with body {answer}"
    );
    answer
        .pointer("/clusterInfo/state")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no clusterInfo.state in {answer}"))
        .to_string()
}

/// The physical resource id the stack reports for the single resource its template declares,
/// or `None` while it reports none yet — the ARN Amazon MSK minted for the cluster.
async fn cluster_arn_of(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
    case: &str,
) -> Option<String> {
    let (status, resources) = cloudformation(
        router,
        region,
        "DescribeStackResources",
        &[("StackName", stack_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with body \
         {resources}"
    );
    elements(&resources, "PhysicalResourceId")
        .into_iter()
        .find(|reported| reported.starts_with("arn:aws:kafka:"))
}

/// Which kind of cluster a row declares — carried so the row's expectations can name it.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Provisioned,
    Serverless,
}

/// One row of the table: a template declaring one MSK cluster, and the Region it deploys in.
struct Row {
    case: &'static str,
    region: &'static str,
    kind: Kind,
    template: fn() -> String,
    /// The `ClusterName` the template declares, which the cluster the stack created must
    /// report — so the state asserted about is really this row's cluster.
    expected_name: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a provisioned cluster, 2 brokers, kafka.m5.large, SASL/SCRAM, JSON",
        region: "us-west-2",
        kind: Kind::Provisioned,
        template: || {
            json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "MskCluster": {
                        "Type": "AWS::MSK::Cluster",
                        "Properties": {
                            "ClusterName": "cfn-waits-provisioned",
                            "KafkaVersion": "3.9.x",
                            "NumberOfBrokerNodes": 2,
                            "BrokerNodeGroupInfo": {
                                "InstanceType": "kafka.m5.large",
                                "ClientSubnets": ["subnet-0a1b2c3d", "subnet-4e5f6a7b"],
                                "SecurityGroups": ["sg-0123456789abcdef0"]
                            },
                            "ClientAuthentication": {
                                "Sasl": { "Scram": { "Enabled": true } }
                            }
                        }
                    }
                },
                "Outputs": {
                    "ClusterArn": { "Value": { "Ref": "MskCluster" } }
                }
            })
            .to_string()
        },
        expected_name: "cfn-waits-provisioned",
    },
    Row {
        case: "a provisioned cluster, 1 broker, kafka.t3.small, no client authentication, \
               YAML",
        region: "eu-west-1",
        kind: Kind::Provisioned,
        template: || {
            [
                "Resources:",
                "  MskCluster:",
                "    Type: AWS::MSK::Cluster",
                "    Properties:",
                "      ClusterName: cfn-waits-single-broker",
                "      KafkaVersion: 3.8.x",
                "      NumberOfBrokerNodes: 1",
                "      BrokerNodeGroupInfo:",
                "        InstanceType: kafka.t3.small",
                "        ClientSubnets:",
                "          - subnet-11111111",
                "Outputs:",
                "  ClusterArn:",
                "    Value: !GetAtt MskCluster.Arn",
                "",
            ]
            .join("\n")
        },
        expected_name: "cfn-waits-single-broker",
    },
    Row {
        case: "a serverless cluster, one VpcConfig, SASL/IAM, JSON",
        region: "us-east-2",
        kind: Kind::Serverless,
        template: || {
            json!({
                "Resources": {
                    "MskServerless": {
                        "Type": "AWS::MSK::ServerlessCluster",
                        "Properties": {
                            "ClusterName": "cfn-waits-serverless",
                            "ClientAuthentication": {
                                "Sasl": { "Iam": { "Enabled": true } }
                            },
                            "VpcConfigs": [
                                {
                                    "SubnetIds": ["subnet-22222222", "subnet-33333333"],
                                    "SecurityGroups": ["sg-22222222"]
                                }
                            ]
                        }
                    }
                },
                "Outputs": {
                    "ClusterArn": { "Value": { "Ref": "MskServerless" } }
                }
            })
            .to_string()
        },
        expected_name: "cfn-waits-serverless",
    },
];

/// Every row: the stack reaches CREATE_COMPLETE only with its cluster `ACTIVE`, and a read
/// taken the instant it reports that answers `ACTIVE` with no polling of its own.
#[tokio::test]
async fn a_stack_completes_only_once_its_msk_cluster_is_active() {
    let router = build_router();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let stack_name = format!("msk-readiness-stack-{index}");
        let template = (row.template)();

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", &stack_name), ("TemplateBody", &template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        // Poll for the CONDITION — the stack leaving CREATE_IN_PROGRESS — and check both
        // implications of the rule on every read. The stack's status is read BEFORE the
        // cluster's state, which is what makes each implication race-free: neither value
        // ever goes backwards.
        let deadline = Instant::now() + SETTLED_DEADLINE;
        let mut stack_status;
        loop {
            let (status, described) =
                cloudformation(&router, region, "DescribeStacks", &[("StackName", &stack_name)])
                    .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body \
                 {described}"
            );
            stack_status = opt_element(&described, "StackStatus").unwrap_or_default();

            // The cluster the stack created, read at a LATER instant than the status above.
            if let Some(cluster_arn) = cluster_arn_of(&router, region, &stack_name, case).await {
                let state = cluster_state(&router, region, &cluster_arn, case).await;
                if state == CLUSTER_CREATING {
                    // It was CREATING at the earlier instant too, so the stack had to be
                    // holding its create open then: this is the gate the rule asks for.
                    assert_eq!(
                        stack_status, CREATE_IN_PROGRESS,
                        "case {case:?}: the cluster {cluster_arn} still reads {state}, so the \
                         stack must still be {CREATE_IN_PROGRESS}, got {stack_status}"
                    );
                }
                if stack_status == CREATE_COMPLETE {
                    // It was COMPLETE at the earlier instant, so the cluster was ACTIVE then
                    // and still is: a client reading the cluster the instant the stack
                    // reports success finds it usable.
                    assert_eq!(
                        state, CLUSTER_ACTIVE,
                        "case {case:?}: the stack reported {CREATE_COMPLETE}, so the cluster \
                         {cluster_arn} must read {CLUSTER_ACTIVE}, got {state}"
                    );
                }
            }

            if stack_status != CREATE_IN_PROGRESS {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the stack {stack_name} never left {CREATE_IN_PROGRESS}, last \
                 read {described}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        assert_eq!(
            stack_status, CREATE_COMPLETE,
            "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {stack_status}"
        );

        // And the cluster the completed stack reports is this row's, still ACTIVE on a read
        // of its own: the resource a deploy pipeline goes on to use.
        let cluster_arn = cluster_arn_of(&router, region, &stack_name, case)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the completed stack reports no cluster ARN"));
        let uri = format!("/api/v2/clusters/{}", form_encode(&cluster_arn));
        let (status, answer) = kafka(&router, region, &uri).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeClusterV2, got {status} with body \
             {answer}"
        );
        let info = answer
            .get("clusterInfo")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no clusterInfo in {answer}"));
        assert_eq!(
            info.get("state").and_then(Value::as_str),
            Some(CLUSTER_ACTIVE),
            "case {case:?}: expected the cluster of a completed stack to be {CLUSTER_ACTIVE}, \
             got {info}"
        );
        assert_eq!(
            info.get("clusterName").and_then(Value::as_str),
            Some(row.expected_name),
            "case {case:?}: expected clusterName {:?}, got {info}",
            row.expected_name
        );
        let expected_type = match row.kind {
            Kind::Provisioned => "PROVISIONED",
            Kind::Serverless => "SERVERLESS",
        };
        assert_eq!(
            info.get("clusterType").and_then(Value::as_str),
            Some(expected_type),
            "case {case:?}: expected clusterType {expected_type:?}, got {info}"
        );
    }
}
