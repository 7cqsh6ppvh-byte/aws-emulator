// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::MSK::ClusterPolicy` really attaches that
//! resource-based policy to the Amazon MSK cluster its `ClusterArn` names, so that service's
//! own `GetClusterPolicy` answers with the declared document and the version it stored it at.
//!
//! The rule under test: **a resource type this emulator admits in a template is MATERIALISED
//! in the service that owns it — the provider's create makes the owning service's own call, so
//! what the stack publishes for the resource is what that service answered and that service's
//! own reads resolve it; a stack reporting CREATE_COMPLETE therefore never leaves a declared
//! resource that does not exist there.** Two crates have to agree for that to hold
//! (CloudFormation makes the call; Amazon MSK serves it, stores the document and mints the
//! version), so the suite lives here rather than in either crate.
//!
//! The rows differ along what the rule generalises over: whether the template is written in
//! JSON or YAML, which intrinsic the policy reads the cluster with (`Ref`, `Fn::GetAtt … Arn`),
//! whether the document itself carries an intrinsic (an `Fn::Sub` principal, an `Fn::GetAtt`
//! resource), how many statements it carries, whether an `Action` is one string or a list,
//! whether the document states a `Version`, the Region the stack deploys in, and which
//! intrinsic each output reads the attachment with (`Ref`, `Fn::GetAtt … CurrentVersion`,
//! `Fn::Sub`).
//!
//! Every expected value is computed here from what the row declares, except the cluster ARN
//! and the policy's version, which are Amazon MSK's to mint: what is checked about those is
//! that ONE value appears everywhere the stack reports the attachment, and that that service's
//! own read of the cluster resolves it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module." The
// same encoder escapes an ARN for a non-greedy URI label, which is what an SDK sends.
use super::query_wire::{element, elements, form_encode, outputs_of, physical_ids_of};

/// How long a poll in this suite waits for a status the emulator's clock owes a stack before
/// it calls the run a failure: far longer than any span this emulator owes a transition, so the
/// deadline says nothing about how fast the host runs.
const SETTLED_DEADLINE: Duration = Duration::from_secs(60);

/// The cadence an unsettled read is taken again at — a probing interval, not a bound on the
/// transition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The single account id this emulator mints every ARN under.
const ACCOUNT: &str = "000000000000";

/// Amazon MSK's own sentence for a cluster policy it holds none of, which a read of the
/// attachment a deleted stack had made answers under HTTP 404 (the apostrophe is U+2019, as
/// that service writes it).
const NO_SUCH_POLICY: &str = "The requested resource doesn\u{2019}t exist.";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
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

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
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

/// Call one Amazon MSK operation over its restJson1 wire, signed for `region`. That service
/// signs under `kafka`, which is also its endpoint prefix.
async fn kafka(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => Bytes::from(serde_json::to_vec(document).expect("a JSON body")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("kafka.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("kafka", region))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// The URI the three cluster-policy operations are bound to, with the ARN escaped as a
/// non-greedy `@httpLabel` is sent.
fn policy_uri(cluster_arn: &str) -> String {
    format!("/v1/clusters/{}/policy", form_encode(cluster_arn))
}

/// `GetClusterPolicy` on `cluster_arn`.
async fn get_cluster_policy(
    router: &MultiServiceRouter,
    region: &str,
    cluster_arn: &str,
) -> (u16, Value) {
    kafka(router, region, "GET", &policy_uri(cluster_arn), None).await
}

/// The document a `GetClusterPolicy` answer carries, parsed — the policy as a client reads it.
fn reported_document(answered: &Value) -> Value {
    answered
        .get("policy")
        .and_then(Value::as_str)
        .and_then(|policy| serde_json::from_str(policy).ok())
        .unwrap_or(Value::Null)
}

/// Poll the Amazon MSK read of `cluster_arn` until that service reports the cluster `ACTIVE`,
/// which is the state it accepts a delete of one from.
///
/// The same reason [`stack_settled`] polls: a created cluster is `CREATING` for the span that
/// service owes its activation, which a client waits out by looking again rather than by
/// sleeping a fixed time.
async fn cluster_active(
    router: &MultiServiceRouter,
    region: &str,
    cluster_arn: &str,
    case: &str,
) {
    let uri = format!("/api/v2/clusters/{}", form_encode(cluster_arn));
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let (status, answered) = kafka(router, region, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the Amazon MSK read of the cluster the stack \
             published, got {status} with body {answered}"
        );
        if answered.pointer("/clusterInfo/state").and_then(Value::as_str) == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster never reported ACTIVE, last read {answered}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll `DescribeStacks` until the stack's operation has SETTLED — a status no further
/// transition follows — and hand that read back.
///
/// Waits for the CONDITION rather than for a span: a stack leaves its in-flight status on a
/// clock, so a suite that slept a fixed time would pass or fail on how fast the host runs.
async fn stack_settled(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    case: &str,
) -> (String, String) {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body \
             {described}"
        );
        let reported = elements(&described, "StackStatus")
            .into_iter()
            .next()
            .unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return (reported, described);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack {stack} never settled, last read {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every `ResourceStatusReason` the stack's events carry, which is where a refusal the owning
/// service answered travels — quoted when a stack did not reach the status a row expects.
async fn failure_reasons(router: &MultiServiceRouter, region: &str, stack: &str) -> Vec<String> {
    let (_, events) = cloudformation(
        router,
        region,
        "DescribeStackEvents",
        &[("StackName", stack)],
    )
    .await;
    elements(&events, "ResourceStatusReason")
}

/// One row of the table: a template declaring a cluster and a policy on it, and what the rule
/// says the cluster must then carry.
struct Row {
    case: &'static str,
    /// The Region the row deploys in — also the Region the cluster and its policy live in,
    /// since the ARN carries it and Amazon MSK keys a cluster by Region.
    region: &'static str,
    /// The template body, in the form the row writes it (JSON or YAML).
    template: fn() -> String,
    /// The `ClusterName` the template declares, which the ARN the stack publishes carries.
    cluster_name: &'static str,
    /// The policy document the cluster must carry, as a function of the ARN Amazon MSK minted
    /// for the cluster — the value an intrinsic inside the document resolves to.
    expected_document: fn(&str) -> Value,
    /// The output keys whose value must be the cluster ARN: the cluster's own `Ref` and the
    /// attachment's, which is the cluster the policy is on.
    cluster_arn_outputs: &'static [&'static str],
    /// The output keys whose value must be the version Amazon MSK stored the policy at, each
    /// written with a different intrinsic over the same attribute.
    version_outputs: &'static [&'static str],
}

/// The principal every row grants to: this account's root, as the recorded templates write it.
fn root_principal() -> String {
    format!("arn:aws:iam::{ACCOUNT}:root")
}

const ROWS: &[Row] = &[
    Row {
        case: "a policy on the cluster read through Ref, one statement, an Fn::GetAtt resource, \
               JSON, Ref and Fn::GetAtt CurrentVersion",
        region: "us-east-1",
        template: || {
            json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "MskCluster": {
                        "Type": "AWS::MSK::Cluster",
                        "Properties": {
                            "ClusterName": "policed-orders",
                            "KafkaVersion": "3.9.x",
                            "NumberOfBrokerNodes": 2,
                            "BrokerNodeGroupInfo": {
                                "InstanceType": "kafka.t3.small",
                                "ClientSubnets": ["subnet-0a1b2c3d", "subnet-4e5f6a7b"],
                                "SecurityGroups": ["sg-0123456789abcdef0"]
                            }
                        }
                    },
                    "MskClusterPolicy": {
                        "Type": "AWS::MSK::ClusterPolicy",
                        "Properties": {
                            "ClusterArn": { "Ref": "MskCluster" },
                            "Policy": {
                                "Version": "2012-10-17",
                                "Statement": [{
                                    "Sid": "AllowSameAccountDescribe",
                                    "Effect": "Allow",
                                    "Principal": {
                                        "AWS": {
                                            "Fn::Sub":
                                                "arn:${AWS::Partition}:iam::${AWS::AccountId}:root"
                                        }
                                    },
                                    "Action": "kafka:DescribeClusterV2",
                                    "Resource": { "Fn::GetAtt": ["MskCluster", "Arn"] }
                                }]
                            }
                        }
                    }
                },
                "Outputs": {
                    "ClusterArn": { "Value": { "Ref": "MskCluster" } },
                    "PolicyRef": { "Value": { "Ref": "MskClusterPolicy" } },
                    "PolicyVersion": {
                        "Value": { "Fn::GetAtt": ["MskClusterPolicy", "CurrentVersion"] }
                    }
                }
            })
            .to_string()
        },
        cluster_name: "policed-orders",
        expected_document: |cluster_arn| {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Sid": "AllowSameAccountDescribe",
                    "Effect": "Allow",
                    "Principal": { "AWS": root_principal() },
                    "Action": "kafka:DescribeClusterV2",
                    "Resource": cluster_arn
                }]
            })
        },
        cluster_arn_outputs: &["ClusterArn", "PolicyRef"],
        version_outputs: &["PolicyVersion"],
    },
    Row {
        case: "a policy on the cluster read through Fn::GetAtt Arn, two statements, an Action \
               list, no Version element, YAML, Fn::GetAtt CurrentVersion",
        region: "eu-west-1",
        template: || {
            [
                "Resources:",
                "  MskCluster:",
                "    Type: AWS::MSK::Cluster",
                "    Properties:",
                "      ClusterName: policed-events",
                "      KafkaVersion: 3.8.x",
                "      NumberOfBrokerNodes: 1",
                "      BrokerNodeGroupInfo:",
                "        InstanceType: kafka.t3.small",
                "        ClientSubnets:",
                "          - subnet-11111111",
                "  MskClusterPolicy:",
                "    Type: AWS::MSK::ClusterPolicy",
                "    Properties:",
                "      ClusterArn: !GetAtt MskCluster.Arn",
                "      Policy:",
                "        Statement:",
                "          - Sid: AllowDescribe",
                "            Effect: Allow",
                "            Principal:",
                "              AWS: arn:aws:iam::000000000000:root",
                "            Action:",
                "              - kafka:DescribeCluster",
                "              - kafka:GetBootstrapBrokers",
                "            Resource: '*'",
                "          - Sid: AllowConnect",
                "            Effect: Allow",
                "            Principal:",
                "              AWS: arn:aws:iam::000000000000:root",
                "            Action: kafka-cluster:Connect",
                "            Resource: '*'",
                "Outputs:",
                "  ClusterArn:",
                "    Value: !GetAtt MskCluster.Arn",
                "  PolicyRef:",
                "    Value: !Ref MskClusterPolicy",
                "  PolicyVersion:",
                "    Value: !GetAtt MskClusterPolicy.CurrentVersion",
                "",
            ]
            .join("\n")
        },
        cluster_name: "policed-events",
        expected_document: |_| {
            json!({
                "Statement": [
                    {
                        "Sid": "AllowDescribe",
                        "Effect": "Allow",
                        "Principal": { "AWS": root_principal() },
                        "Action": ["kafka:DescribeCluster", "kafka:GetBootstrapBrokers"],
                        "Resource": "*"
                    },
                    {
                        "Sid": "AllowConnect",
                        "Effect": "Allow",
                        "Principal": { "AWS": root_principal() },
                        "Action": "kafka-cluster:Connect",
                        "Resource": "*"
                    }
                ]
            })
        },
        cluster_arn_outputs: &["ClusterArn", "PolicyRef"],
        version_outputs: &["PolicyVersion"],
    },
    Row {
        case: "a policy whose document is a plain statement list, JSON, the version read \
               through Fn::GetAtt and composed through Fn::Sub",
        region: "ap-southeast-2",
        template: || {
            json!({
                "Resources": {
                    "MskCluster": {
                        "Type": "AWS::MSK::Cluster",
                        "Properties": {
                            "ClusterName": "policed-ledger",
                            "KafkaVersion": "3.9.x",
                            "NumberOfBrokerNodes": 3,
                            "BrokerNodeGroupInfo": {
                                "InstanceType": "kafka.m5.large",
                                "ClientSubnets": [
                                    "subnet-aaaaaaaa",
                                    "subnet-bbbbbbbb",
                                    "subnet-cccccccc"
                                ]
                            }
                        }
                    },
                    "MskClusterPolicy": {
                        "Type": "AWS::MSK::ClusterPolicy",
                        "Properties": {
                            "ClusterArn": { "Fn::GetAtt": ["MskCluster", "Arn"] },
                            "Policy": {
                                "Version": "2012-10-17",
                                "Statement": [{
                                    "Effect": "Allow",
                                    "Principal": { "AWS": "arn:aws:iam::000000000000:root" },
                                    "Action": ["kafka:DescribeClusterV2", "kafka:ListScramSecrets"],
                                    "Resource": "*"
                                }]
                            }
                        }
                    }
                },
                "Outputs": {
                    "ClusterArn": { "Value": { "Ref": "MskCluster" } },
                    "PolicyRef": { "Value": { "Ref": "MskClusterPolicy" } },
                    "PolicyVersion": {
                        "Value": { "Fn::GetAtt": ["MskClusterPolicy", "CurrentVersion"] }
                    },
                    "PolicyVersionComposed": {
                        "Value": {
                            "Fn::Sub": [
                                "${Version}",
                                {
                                    "Version": {
                                        "Fn::GetAtt": ["MskClusterPolicy", "CurrentVersion"]
                                    }
                                }
                            ]
                        }
                    }
                }
            })
            .to_string()
        },
        cluster_name: "policed-ledger",
        expected_document: |_| {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "AWS": root_principal() },
                    "Action": ["kafka:DescribeClusterV2", "kafka:ListScramSecrets"],
                    "Resource": "*"
                }]
            })
        },
        cluster_arn_outputs: &["ClusterArn", "PolicyRef"],
        version_outputs: &["PolicyVersion", "PolicyVersionComposed"],
    },
];

/// Every row: the stack attaches the declared policy to the cluster it declares, Amazon MSK's
/// own `GetClusterPolicy` answers with that document and the version the attachment is at, the
/// stack publishes both, a later `PutClusterPolicy` on the same cluster replaces the document
/// under a new version, and deleting the stack leaves the cluster carrying no policy.
#[tokio::test]
async fn a_stack_attaches_the_msk_cluster_policy_its_template_declares() {
    for (index, row) in ROWS.iter().enumerate() {
        let router = build_router();
        let case = row.case;
        let region = row.region;
        let stack_name = format!("msk-policy-stack-{index}");
        let template = (row.template)();

        let (status, created) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", &stack_name), ("TemplateBody", &template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
        );
        // The stack's own id, which is how a DELETED stack is still readable.
        let stack_id = element(&created, "StackId");

        let (stack_status, described) = stack_settled(&router, region, &stack_name, case).await;
        assert_eq!(
            stack_status, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {stack_status:?} \
             with reasons {:?}",
            failure_reasons(&router, region, &stack_name).await
        );

        // The identity of each declared resource, as a client reads it out of
        // DescribeStackResources: the cluster's is the ARN Amazon MSK minted, and the
        // attachment's is that same ARN — the cluster the policy is on.
        let (status, resources) = cloudformation(
            &router,
            region,
            "DescribeStackResources",
            &[("StackName", &stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with \
             body {resources}"
        );
        let identities: BTreeMap<String, String> = physical_ids_of(&resources);
        let cluster_arn = identities
            .get("MskCluster")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no cluster resource in {resources}"));
        let prefix = format!("arn:aws:kafka:{region}:{ACCOUNT}:cluster/{}/", row.cluster_name);
        assert!(
            cluster_arn.starts_with(&prefix),
            "case {case:?}: expected a cluster ARN starting {prefix:?}, got {cluster_arn:?}"
        );
        assert_eq!(
            identities.get("MskClusterPolicy"),
            Some(&cluster_arn),
            "case {case:?}: the attachment's identity is the cluster it is on, got {identities:?}"
        );

        // Amazon MSK itself reports the declared document on that cluster, at a version only
        // it can mint.
        let (status, answered) = get_cluster_policy(&router, region, &cluster_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetClusterPolicy on the cluster the stack \
             published, got {status} with body {answered}"
        );
        assert_eq!(
            reported_document(&answered),
            (row.expected_document)(&cluster_arn),
            "case {case:?}: expected the declared policy on the cluster, got {answered}"
        );
        let version = answered
            .get("currentVersion")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !version.is_empty(),
            "case {case:?}: expected a CurrentVersion for the attached policy, got {answered}"
        );

        // What the stack publishes for the attachment is what that service answered: the
        // cluster it is on, and the version the document is stored at.
        let outputs = outputs_of(&described);
        for key in row.cluster_arn_outputs {
            assert_eq!(
                outputs.get(*key),
                Some(&cluster_arn),
                "case {case:?}: expected output {key:?} to be the cluster ARN {cluster_arn:?}, \
                 got {:?}",
                outputs.get(*key)
            );
        }
        for key in row.version_outputs {
            assert_eq!(
                outputs.get(*key).map(String::as_str),
                Some(version.as_str()),
                "case {case:?}: expected output {key:?} to be the stored version {version:?}, \
                 got {:?}",
                outputs.get(*key)
            );
        }

        // A client's own PutClusterPolicy on the same cluster replaces the document, quoting
        // the version the stack's attachment left it at, and answers the next version — the
        // identically-shaped versioned result an attachment made by a stack produces.
        let replacement = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Sid": "ReplacedByTheClient",
                "Effect": "Allow",
                "Principal": { "AWS": root_principal() },
                "Action": "kafka:GetBootstrapBrokers",
                "Resource": cluster_arn.clone()
            }]
        });
        let (status, replaced) = kafka(
            &router,
            region,
            "PUT",
            &policy_uri(&cluster_arn),
            Some(&json!({
                "policy": replacement.to_string(),
                "currentVersion": version.clone()
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from PutClusterPolicy quoting the version the \
             stack left the policy at, got {status} with body {replaced}"
        );
        let next = replaced
            .get("currentVersion")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !next.is_empty() && next != version,
            "case {case:?}: expected a new version for the replacement, got {next:?} against \
             {version:?}"
        );
        let (status, after) = get_cluster_policy(&router, region, &cluster_arn).await;
        assert_eq!(
            (status, reported_document(&after)),
            (200, replacement),
            "case {case:?}: expected the replacement to be the policy the cluster carries, got \
             {after}"
        );

        // Deleting the stack takes the attachment away with the cluster it was on. Amazon MSK
        // accepts a delete of a cluster only once it has finished creating it, which a client
        // waits out by reading the cluster again.
        cluster_active(&router, region, &cluster_arn, case).await;
        let (status, deleted) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", &stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
        );
        let (deleted_status, read) = stack_settled(&router, region, &stack_id, case).await;
        assert_eq!(
            deleted_status, "DELETE_COMPLETE",
            "case {case:?}: expected the stack's deletion to finish, got {deleted_status:?} in \
             {read}"
        );
        let (status, gone) = get_cluster_policy(&router, region, &cluster_arn).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the policy to be gone with the stack, got {status} with \
             body {gone}"
        );
        assert_eq!(
            gone.get("message").and_then(Value::as_str),
            Some(NO_SUCH_POLICY),
            "case {case:?}: expected Amazon MSK's sentence for a policy it holds none of, got \
             {gone}"
        );
    }
}

/// The template the update rows deploy: a cluster, and a policy on it carrying `statements`
/// where `policed` is true — a body with no policy resource at all where it is false.
fn update_template(policed: bool, action: &str) -> String {
    let cluster = json!({
        "Type": "AWS::MSK::Cluster",
        "Properties": {
            "ClusterName": "policed-updates",
            "KafkaVersion": "3.9.x",
            "NumberOfBrokerNodes": 1,
            "BrokerNodeGroupInfo": {
                "InstanceType": "kafka.t3.small",
                "ClientSubnets": ["subnet-0a1b2c3d"]
            }
        }
    });
    let mut resources = serde_json::Map::new();
    resources.insert("MskCluster".to_string(), cluster);
    if policed {
        resources.insert(
            "MskClusterPolicy".to_string(),
            json!({
                "Type": "AWS::MSK::ClusterPolicy",
                "Properties": {
                    "ClusterArn": { "Ref": "MskCluster" },
                    "Policy": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Sid": "AllowSameAccountAccess",
                            "Effect": "Allow",
                            "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
                            "Action": action,
                            "Resource": "*"
                        }]
                    }
                }
            }),
        );
    }
    json!({
        "Resources": Value::Object(resources),
        "Outputs": { "ClusterArn": { "Value": { "Ref": "MskCluster" } } }
    })
    .to_string()
}

/// The document [`update_template`] declares for `action`, as Amazon MSK must report it.
fn update_document(action: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSameAccountAccess",
            "Effect": "Allow",
            "Principal": { "AWS": root_principal() },
            "Action": action,
            "Resource": "*"
        }]
    })
}

/// RULE, over the whole lifecycle of the attachment: the same `PutClusterPolicy` is the
/// provider's create and its update, so a stack update that changes the declared document
/// reaches the cluster the policy is on — quoting the version the stored policy is at, which is
/// the optimistic lock that call enforces — and a stack update that stops declaring the policy
/// takes it off the cluster while leaving the cluster itself alone.
#[tokio::test]
async fn a_stack_update_rewrites_and_removes_the_cluster_policy_it_declared() {
    let router = build_router();
    let region = "us-west-2";
    let case = "a declared policy rewritten and then removed by stack updates";
    let stack_name = "msk-policy-updates";

    let (status, created) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", &update_template(true, "kafka:DescribeCluster")),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
    );
    let (stack_status, described) = stack_settled(&router, region, stack_name, case).await;
    assert_eq!(
        stack_status, "CREATE_COMPLETE",
        "case {case:?}: expected CREATE_COMPLETE, got {stack_status:?} with reasons {:?}",
        failure_reasons(&router, region, stack_name).await
    );
    let cluster_arn = outputs_of(&described)
        .get("ClusterArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no ClusterArn output in {described}"));

    let (status, attached) = get_cluster_policy(&router, region, &cluster_arn).await;
    assert_eq!(
        (status, reported_document(&attached)),
        (200, update_document("kafka:DescribeCluster")),
        "case {case:?}: expected the created stack's document on the cluster, got {attached}"
    );
    let first_version = attached
        .get("currentVersion")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    // The UPDATE half: a changed document reaches the cluster, under a new version.
    let (status, updated) = cloudformation(
        &router,
        region,
        "UpdateStack",
        &[
            ("StackName", stack_name),
            (
                "TemplateBody",
                &update_template(true, "kafka:GetBootstrapBrokers"),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {updated}"
    );
    let (stack_status, _) = stack_settled(&router, region, stack_name, case).await;
    assert_eq!(
        stack_status, "UPDATE_COMPLETE",
        "case {case:?}: expected UPDATE_COMPLETE for the changed document, got \
         {stack_status:?} with reasons {:?}",
        failure_reasons(&router, region, stack_name).await
    );
    let (status, rewritten) = get_cluster_policy(&router, region, &cluster_arn).await;
    assert_eq!(
        (status, reported_document(&rewritten)),
        (200, update_document("kafka:GetBootstrapBrokers")),
        "case {case:?}: expected the updated document on the cluster, got {rewritten}"
    );
    let second_version = rewritten
        .get("currentVersion")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !second_version.is_empty() && second_version != first_version,
        "case {case:?}: expected the replacement to be stored at a new version, got \
         {second_version:?} against {first_version:?}"
    );

    // The REMOVAL half: a stack that stops declaring the policy leaves the cluster carrying
    // none, and the cluster itself is still there.
    let (status, removed) = cloudformation(
        &router,
        region,
        "UpdateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", &update_template(false, "")),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the removing UpdateStack, got {status} with \
         body {removed}"
    );
    let (stack_status, _) = stack_settled(&router, region, stack_name, case).await;
    assert_eq!(
        stack_status, "UPDATE_COMPLETE",
        "case {case:?}: expected UPDATE_COMPLETE for the removed policy, got {stack_status:?} \
         with reasons {:?}",
        failure_reasons(&router, region, stack_name).await
    );
    let (status, gone) = get_cluster_policy(&router, region, &cluster_arn).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the cluster to carry no policy once the stack stopped \
         declaring one, got {status} with body {gone}"
    );
    let (status, cluster) = kafka(
        &router,
        region,
        "GET",
        &format!("/api/v2/clusters/{}", form_encode(&cluster_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: removing the policy must leave the cluster itself alone, got {status} \
         with body {cluster}"
    );
}
