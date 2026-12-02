// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack really creates the Amazon Kinesis Data Streams resources it declares
//! BESIDE a data stream: the enhanced-fan-out consumer an `AWS::Kinesis::StreamConsumer`
//! registers, the resource-based policy an `AWS::Kinesis::ResourcePolicy` attaches and the
//! delivery channel an `AWS::Kinesis::Channel` provisions.
//!
//! The rule under test: **a resource type Amazon Web Services publishes belongs to the catalogue
//! a submitted template is held to, and a stack reports such a resource as created only where
//! the service that owns it created it — so every value the type publishes resolves against what
//! that service answered, and deleting the stack releases the resource there.** Two crates have
//! to agree for that to hold (CloudFormation makes the calls, Kinesis serves them), so the suite
//! lives here: a crate-local test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: WHICH of the three types the stack
//! declares, whether the declaration names the resource or leaves the name to CloudFormation,
//! which resource a policy is attached to (a stream, a registered consumer), and the Region the
//! stack is deployed in. Every stack reads its resources back through the type's own `Outputs`,
//! which is what a client hands to the next stack — so an output carrying no value is a failure
//! of this suite.
//!
//! The awsQuery form encoder and the XML readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode, opt_element, outputs_of, pairs_of};

/// How long the suite goes on asking whether what it waits for has happened, and how often. The
/// deadline is generous: what every rule here is about is the state a service settles in, never
/// how fast it gets there.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const BETWEEN_LOOKS: Duration = Duration::from_millis(25);

/// The `StackStatus` a stack that deployed everything it declared settles in, and the one it
/// settles in when a resource of it failed.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The `ConsumerStatus`/`ChannelStatus` a resource that service has finished bringing up is
/// reported in.
const ACTIVE: &str = "ACTIVE";

/// The emulator the suite drives: the services the flow spans, on ONE engine, exactly as
/// `core/router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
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

/// Call one awsQuery operation of `service` in `region`.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service, region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one CloudFormation operation, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", "2010-05-15", region, action, members).await
}

/// Call one IAM operation. IAM is a partition-wide service, so its credential scope names
/// `us-east-1` whatever Region a stack deploys in.
async fn iam(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> (u16, String) {
    query(router, "iam", "2010-05-08", "us-east-1", action, members).await
}

/// Call one Amazon Kinesis Data Streams operation over its awsJson1_1 wire, signed for `region`.
async fn kinesis(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("kinesis.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Kinesis_20131202.{operation}"))
        .header("authorization", authorization("kinesis", region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// Create the bucket a delivery channel writes to, outside any stack: what this suite is about
/// is the Kinesis resources a stack declares, so the destination is a fixture.
///
/// `us-east-1` is the one Region a `CreateBucket` may state no location constraint for — and
/// must not: "If you don't specify a Region, the bucket is created in the US East (N. Virginia)
/// Region", which is what that service holds a constraint naming it to.
async fn create_bucket(router: &MultiServiceRouter, region: &str, bucket: &str) {
    let body = match region {
        "us-east-1" => String::new(),
        region => format!(
            "<CreateBucketConfiguration><LocationConstraint>{region}\
             </LocationConstraint></CreateBucketConfiguration>"
        ),
    };
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("/{bucket}"))
        .header("host", format!("s3.{region}.amazonaws.com"))
        .header("authorization", authorization("s3", region))
        .body(Bytes::from(body.into_bytes()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "the destination bucket {bucket} must be created, got {}",
        String::from_utf8_lossy(response.body())
    );
}

/// The trust policy the delivery role carries, which is what lets that service assume it.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
  "Principal":{"Service":"kinesis.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The permissions that role carries, so the channel's deliveries are authorized.
const ROLE_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
  "Action":["s3:PutObject","kinesis:SubscribeToShard","kinesis:DescribeStreamSummary"],
  "Resource":"*"}]}"#;

/// Create the role a delivery channel runs as, outside any stack, and answer its ARN.
async fn create_delivery_role(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = iam(
        router,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", TRUST_POLICY)],
    )
    .await;
    assert_eq!(
        status, 200,
        "the delivery role {name} must be created, got {status} {body}"
    );
    let (status, body) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "delivery"),
            ("PolicyDocument", ROLE_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the delivery role's permissions must be written, got {status} {body}"
    );
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// Submit `template` as the stack `name` and answer its stack id.
async fn create_stack(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        region,
        "CreateStack",
        &[("StackName", name), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateStack must be accepted for a body declaring types AWS publishes, \
         got {status} {body}"
    );
    element(&body, "StackId")
}

/// The `StackStatus` the stack reports right now, with the answer it was read from.
async fn stack_status(router: &MultiServiceRouter, region: &str, stack: &str) -> (String, String) {
    let (_, body) = cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
    (opt_element(&body, "StackStatus").unwrap_or_default(), body)
}

/// Look at `stack` until it reports `wanted`, and answer the `DescribeStacks` answer it reported
/// it in. A stack that settles anywhere else fails the case, carrying the reasons its own
/// resources recorded — which is what says WHY it did not deploy.
async fn wait_for_stack(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    wanted: &str,
) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = stack_status(router, region, stack).await;
        if status == wanted {
            return body;
        }
        if Instant::now() >= deadline {
            let reasons = resource_reasons(router, region, stack).await;
            panic!("case {case:?}: expected the stack to reach {wanted}, it is {status:?}: {reasons:?}");
        }
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// Every resource of `stack` with the status and reason it last recorded, which is what a client
/// reads to learn why a deployment did not go through.
async fn resource_reasons(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
) -> Vec<(String, String)> {
    let (_, body) = cloudformation(
        router,
        region,
        "DescribeStackEvents",
        &[("StackName", stack)],
    )
    .await;
    pairs_of(&body, "LogicalResourceId", "ResourceStatusReason")
        .into_iter()
        .collect()
}

/// Look at `operation` until the record it reads reports `ACTIVE` at `pointer`.
async fn wait_until_active(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    body: &Value,
    pointer: &str,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, answered) = kinesis(router, region, operation, body).await;
        if status == 200 && answered.pointer(pointer).and_then(Value::as_str) == Some(ACTIVE) {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {operation} to report {ACTIVE} at {pointer}, got {status} \
             {answered}"
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// RULE, for the enhanced-fan-out consumer: a stack that declares one registers it with the
/// stream its `StreamARN` names, publishes the ARN that service generated as the consumer's
/// `Ref` and the status that service reports as `Fn::GetAtt ConsumerStatus`, and deregisters it
/// when the stack is deleted.
///
/// The rows differ along whether the declaration names the consumer and the Region the stack
/// deploys in.
#[tokio::test]
async fn a_stack_registers_the_stream_consumer_it_declares_and_publishes_what_kinesis_answered() {
    let rows: &[(&str, &str, &str, Option<&str>)] = &[
        (
            "a named consumer of a named stream",
            "us-east-1",
            "ksc-named",
            Some("orders-readers"),
        ),
        (
            "a consumer the template does not name, in another Region",
            "eu-west-1",
            "ksc-generated",
            None,
        ),
    ];
    for (case, region, stack, declared_name) in rows {
        let router = emulator();
        let stream = format!("{stack}-stream");
        let consumer_property = match declared_name {
            Some(name) => format!(r#""ConsumerName": "{name}","#),
            None => String::new(),
        };
        let template = format!(
            r#"{{"Resources": {{
                 "Stream": {{"Type": "AWS::Kinesis::Stream",
                   "Properties": {{"Name": "{stream}", "ShardCount": 1}}}},
                 "Consumer": {{"Type": "AWS::Kinesis::StreamConsumer",
                   "Properties": {{{consumer_property}
                     "StreamARN": {{"Fn::GetAtt": ["Stream", "Arn"]}}}}}}}},
               "Outputs": {{
                 "StreamArn": {{"Value": {{"Fn::GetAtt": ["Stream", "Arn"]}}}},
                 "ConsumerRef": {{"Value": {{"Ref": "Consumer"}}}},
                 "ConsumerName": {{"Value": {{"Fn::GetAtt": ["Consumer", "ConsumerName"]}}}},
                 "ConsumerStatusAttr": {{
                   "Value": {{"Fn::GetAtt": ["Consumer", "ConsumerStatus"]}}}}}}}}"#
        );
        let stack_id = create_stack(&router, region, stack, &template).await;
        let described = wait_for_stack(&router, case, region, &stack_id, CREATE_COMPLETE).await;

        // Every declared output carries a VALUE, which is what a client hands on.
        let outputs = outputs_of(&described);
        for key in [
            "StreamArn",
            "ConsumerRef",
            "ConsumerName",
            "ConsumerStatusAttr",
        ] {
            assert!(
                outputs.get(key).is_some_and(|value| !value.is_empty()),
                "case {case:?}: expected the output {key} to carry a resolved value, got \
                 {outputs:?}"
            );
        }

        // ...and each value is the one Amazon Kinesis Data Streams itself answers for the
        // consumer the stack registered.
        let stream_arn = outputs.get("StreamArn").cloned().unwrap_or_default();
        let consumer_arn = outputs.get("ConsumerRef").cloned().unwrap_or_default();
        let (status, listed) = kinesis(
            &router,
            region,
            "ListStreamConsumers",
            &json!({ "StreamARN": stream_arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the stream's consumers must be listable, got {status} {listed}"
        );
        let registered: Vec<String> = listed
            .get("Consumers")
            .and_then(Value::as_array)
            .map(|consumers| {
                consumers
                    .iter()
                    .filter_map(|consumer| {
                        consumer.get("ConsumerARN").and_then(Value::as_str)
                    })
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            registered.contains(&consumer_arn),
            "case {case:?}: expected Kinesis to list the consumer the stack published \
             ({consumer_arn}), it lists {registered:?}"
        );
        if let Some(name) = declared_name {
            assert_eq!(
                outputs.get("ConsumerName").map(String::as_str),
                Some(*name),
                "case {case:?}: expected the declared consumer name to be the one that service \
                 holds, got {outputs:?}"
            );
        }
        assert_eq!(
            outputs.get("ConsumerStatusAttr").map(String::as_str),
            Some(ACTIVE),
            "case {case:?}: expected the consumer's published status to be the one in force, got \
             {outputs:?}"
        );

        // The deletion half of the rule: the consumer is gone with the stack.
        let (status, body) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", &stack_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack must be accepted, got {status} {body}"
        );
        wait_for_stack(&router, case, region, &stack_id, DELETE_COMPLETE).await;
        let (status, answered) = kinesis(
            &router,
            region,
            "DescribeStreamConsumer",
            &json!({ "ConsumerARN": consumer_arn }),
        )
        .await;
        assert_ne!(
            status, 200,
            "case {case:?}: expected the consumer to be deregistered with the stack, Kinesis \
             still describes it: {answered}"
        );
    }
}

/// RULE, for the resource-based policy: a stack that declares one attaches the document to the
/// resource its `ResourceArn` names, so `GetResourcePolicy` answers with it, and removes it when
/// the stack is deleted.
///
/// The rows differ along WHICH resource the policy is attached to — a data stream, and a
/// registered consumer of one, the two kinds `PutResourcePolicy` takes.
#[tokio::test]
async fn a_stack_attaches_the_resource_policy_it_declares_to_the_resource_it_names() {
    let region = "us-east-1";
    let rows: &[(&str, &str, &str)] = &[
        (
            "a policy on the data stream the same stack creates",
            "kdp-stream",
            r#"{"Fn::GetAtt": ["Stream", "Arn"]}"#,
        ),
        (
            "a policy on the registered consumer the same stack creates",
            "kdp-consumer",
            r#"{"Ref": "Consumer"}"#,
        ),
    ];
    for (case, stack, arn_expression) in rows {
        let router = emulator();
        let stream = format!("{stack}-stream");
        let document = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Sid": "cross-account-read",
                "Effect": "Allow",
                "Principal": {"AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id())},
                "Action": ["kinesis:DescribeStreamSummary", "kinesis:SubscribeToShard"],
                "Resource": "*",
            }],
        });
        let template = format!(
            r#"{{"Resources": {{
                 "Stream": {{"Type": "AWS::Kinesis::Stream",
                   "Properties": {{"Name": "{stream}", "ShardCount": 1}}}},
                 "Consumer": {{"Type": "AWS::Kinesis::StreamConsumer",
                   "Properties": {{"ConsumerName": "{stack}-readers",
                     "StreamARN": {{"Fn::GetAtt": ["Stream", "Arn"]}}}}}},
                 "Policy": {{"Type": "AWS::Kinesis::ResourcePolicy",
                   "Properties": {{"ResourceArn": {arn_expression},
                     "ResourcePolicy": {document}}}}}}},
               "Outputs": {{
                 "PolicyRef": {{"Value": {{"Ref": "Policy"}}}}}}}}"#
        );
        let stack_id = create_stack(&router, region, stack, &template).await;
        let described = wait_for_stack(&router, case, region, &stack_id, CREATE_COMPLETE).await;
        let outputs = outputs_of(&described);
        let policed = outputs.get("PolicyRef").cloned().unwrap_or_default();
        assert!(
            policed.starts_with("arn:aws:kinesis:"),
            "case {case:?}: expected the policy's Ref to be the ARN it is attached to, got \
             {outputs:?}"
        );

        let (status, answered) = kinesis(
            &router,
            region,
            "GetResourcePolicy",
            &json!({ "ResourceARN": policed }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the attached policy must be readable, got {status} {answered}"
        );
        let reported: Value = answered
            .get("Policy")
            .and_then(Value::as_str)
            .and_then(|policy| serde_json::from_str(policy).ok())
            .unwrap_or(Value::Null);
        assert_eq!(
            reported.pointer("/Statement/0/Sid").and_then(Value::as_str),
            Some("cross-account-read"),
            "case {case:?}: expected the declared document to be the one attached, got {answered}"
        );

        // The deletion half: the policy is gone with the stack.
        let (status, body) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", &stack_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack must be accepted, got {status} {body}"
        );
        wait_for_stack(&router, case, region, &stack_id, DELETE_COMPLETE).await;
    }
}

/// RULE: a resource-based policy whose statements name another service's actions describes a
/// grant Amazon Kinesis Data Streams could never enforce, so that service refuses the attach and
/// the resource fails with its refusal — nothing of the stack is left policed.
///
/// The rows differ along WHERE the foreign action sits: the only action of the one statement, one
/// action beside this service's own, and the only action of a SECOND statement.
#[tokio::test]
async fn a_policy_naming_another_services_actions_fails_the_resource_with_that_services_refusal() {
    let region = "us-east-1";
    let own = json!(["kinesis:DescribeStreamSummary"]);
    let rows: &[(&str, &str, Value)] = &[
        (
            "a foreign action alone",
            "kdp-foreign-only",
            json!([{"Effect": "Allow", "Principal": {"AWS": "*"},
                    "Action": ["s3:GetObject"], "Resource": "*"}]),
        ),
        (
            "a foreign action beside this service's own",
            "kdp-foreign-beside",
            json!([{"Effect": "Allow", "Principal": {"AWS": "*"},
                    "Action": ["kinesis:DescribeStreamSummary", "firehose:PutRecord"],
                    "Resource": "*"}]),
        ),
        (
            "a foreign action in a second statement",
            "kdp-foreign-second",
            json!([
                {"Effect": "Allow", "Principal": {"AWS": "*"}, "Action": own, "Resource": "*"},
                {"Effect": "Allow", "Principal": {"AWS": "*"},
                 "Action": "logs:PutLogEvents", "Resource": "*"},
            ]),
        ),
    ];
    for (case, stack, statements) in rows {
        let router = emulator();
        let stream = format!("{stack}-stream");
        let document = json!({"Version": "2012-10-17", "Statement": statements});
        let template = format!(
            r#"{{"Resources": {{
                 "Stream": {{"Type": "AWS::Kinesis::Stream",
                   "Properties": {{"Name": "{stream}", "ShardCount": 1}}}},
                 "Policy": {{"Type": "AWS::Kinesis::ResourcePolicy",
                   "Properties": {{"ResourceArn": {{"Fn::GetAtt": ["Stream", "Arn"]}},
                     "ResourcePolicy": {document}}}}}}}}}"#
        );
        let stack_id = create_stack(&router, region, stack, &template).await;
        let settled = wait_for_settled(&router, region, &stack_id).await;
        assert_eq!(
            settled, "ROLLBACK_COMPLETE",
            "case {case:?}: expected a policy that service refuses to roll the stack back, it \
             settled {settled:?}"
        );
        let reasons = resource_reasons(&router, region, &stack_id).await;
        let policy_reason = reasons
            .iter()
            .find(|(logical_id, _)| logical_id == "Policy")
            .map(|(_, reason)| reason.clone())
            .unwrap_or_default();
        assert!(
            policy_reason.contains("Policy validation error"),
            "case {case:?}: expected the resource to carry that service's own refusal, got \
             {reasons:?}"
        );

        // Nothing was left attached: the stream the stack rolled back carries no policy.
        let (status, answered) = kinesis(
            &router,
            region,
            "GetResourcePolicy",
            &json!({ "ResourceARN": format!("arn:aws:kinesis:{region}:{}:stream/{stream}",
                                            engine::emulator_account_id()) }),
        )
        .await;
        assert_ne!(
            status, 200,
            "case {case:?}: expected no policy to be left attached, Kinesis reports {answered}"
        );
    }
}

/// Look at `stack` until it reports a status that is not in progress, and answer it.
async fn wait_for_settled(router: &MultiServiceRouter, region: &str, stack: &str) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, _) = stack_status(router, region, stack).await;
        if !status.is_empty() && !status.ends_with("_IN_PROGRESS") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "expected the stack {stack} to settle, it is {status:?}"
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// RULE: the same refusal is reported when the policy is ADDED BY AN UPDATE rather than by the
/// create — a resource an update adds is a resource CloudFormation creates, so the failure is
/// recorded on it as a `CREATE_FAILED` of its own and the stack rolls back.
#[tokio::test]
async fn a_policy_an_update_adds_carries_its_refusal_on_the_resource_the_update_created() {
    let case = "a foreign-service action in a policy an update adds";
    let region = "us-east-1";
    let stack = "kdp-update-add";
    let router = emulator();
    let stream = format!("{stack}-stream");
    let stream_only = format!(
        r#"{{"Resources": {{
             "Stream": {{"Type": "AWS::Kinesis::Stream",
               "Properties": {{"Name": "{stream}", "ShardCount": 1}}}}}}}}"#
    );
    let stack_id = create_stack(&router, region, stack, &stream_only).await;
    wait_for_stack(&router, case, region, &stack_id, CREATE_COMPLETE).await;

    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Principal": {"AWS": "*"},
                       "Action": ["s3:GetObject"], "Resource": "*"}],
    });
    let with_policy = format!(
        r#"{{"Resources": {{
             "Stream": {{"Type": "AWS::Kinesis::Stream",
               "Properties": {{"Name": "{stream}", "ShardCount": 1}}}},
             "Policy": {{"Type": "AWS::Kinesis::ResourcePolicy",
               "Properties": {{"ResourceArn": {{"Fn::GetAtt": ["Stream", "Arn"]}},
                 "ResourcePolicy": {document}}}}}}}}}"#
    );
    let (status, body) = cloudformation(
        &router,
        region,
        "UpdateStack",
        &[("StackName", &stack_id), ("TemplateBody", &with_policy)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateStack must be accepted for a body declaring a type AWS publishes, \
         got {status} {body}"
    );
    let settled = wait_for_settled(&router, region, &stack_id).await;
    assert_eq!(
        settled, "UPDATE_ROLLBACK_COMPLETE",
        "case {case:?}: expected the update to roll back, it settled {settled:?}"
    );
    let failed = failed_resource_reasons(&router, region, &stack_id, "CREATE_FAILED").await;
    let policy_reason = failed
        .iter()
        .find(|(logical_id, _)| logical_id == "Policy")
        .map(|(_, reason)| reason.clone())
        .unwrap_or_default();
    assert!(
        policy_reason.contains("Policy validation error"),
        "case {case:?}: expected one CREATE_FAILED row for the policy the update added, carrying \
         that service's own refusal, got {failed:?} among {:?}",
        stack_event_rows(&router, region, &stack_id).await
    );
}

/// Every event of `stack`, as the `(logical id, status, reason)` triples a client reads.
async fn stack_event_rows(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
) -> Vec<(String, String, String)> {
    let (_, body) = cloudformation(
        router,
        region,
        "DescribeStackEvents",
        &[("StackName", stack)],
    )
    .await;
    crate::query_wire::blocks_of(&body, "member")
        .into_iter()
        .filter_map(|event| {
            Some((
                opt_element(event, "LogicalResourceId")?,
                opt_element(event, "ResourceStatus").unwrap_or_default(),
                opt_element(event, "ResourceStatusReason").unwrap_or_default(),
            ))
        })
        .collect()
}

/// Every resource of `stack` that recorded `status`, with the reason it recorded for it.
async fn failed_resource_reasons(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    status: &str,
) -> Vec<(String, String)> {
    let (_, body) = cloudformation(
        router,
        region,
        "DescribeStackEvents",
        &[("StackName", stack)],
    )
    .await;
    crate::query_wire::blocks_of(&body, "member")
        .into_iter()
        .filter(|event| opt_element(event, "ResourceStatus").as_deref() == Some(status))
        .filter_map(|event| {
            Some((
                opt_element(event, "LogicalResourceId")?,
                opt_element(event, "ResourceStatusReason").unwrap_or_default(),
            ))
        })
        .collect()
}

/// RULE, for the delivery channel: a stack that declares one creates it in Amazon Kinesis Data
/// Streams, publishes the ARN that service minted as its `Ref` and the status it reports as
/// `Fn::GetAtt ChannelStatus`, and deletes it with the stack.
#[tokio::test]
async fn a_stack_creates_the_delivery_channel_it_declares_and_publishes_what_kinesis_answered() {
    let case = "a named channel delivering an on-demand stream to a general purpose bucket";
    let region = "us-east-1";
    let stack = "kch-channel";
    let bucket = "kch-destination";
    let router = emulator();
    create_bucket(&router, region, bucket).await;
    let role_arn = create_delivery_role(&router, "kch-delivery-role").await;
    let account = engine::emulator_account_id();
    let template = format!(
        r#"{{"Resources": {{
             "Stream": {{"Type": "AWS::Kinesis::Stream",
               "Properties": {{"Name": "{stack}-stream",
                 "StreamModeDetails": {{"StreamMode": "ON_DEMAND"}}}}}},
             "Channel": {{"Type": "AWS::Kinesis::Channel",
               "Properties": {{"ChannelName": "{stack}-channel",
                 "ServiceExecutionRoleARN": "{role_arn}",
                 "StreamConfigurationList": [
                   {{"StreamARN": {{"Fn::GetAtt": ["Stream", "Arn"]}},
                     "RecordConfiguration": {{"RecordFormatType": "JSON"}}}}],
                 "S3DestinationConfiguration": {{
                   "StorageConfiguration": {{"BucketARN": "arn:aws:s3:::{bucket}",
                     "ExpectedBucketOwner": "{account}",
                     "CompressionType": "NONE"}}}}}}}}}},
           "Outputs": {{
             "ChannelRef": {{"Value": {{"Ref": "Channel"}}}},
             "ChannelArn": {{"Value": {{"Fn::GetAtt": ["Channel", "ChannelARN"]}}}},
             "ChannelStatusAttr": {{
               "Value": {{"Fn::GetAtt": ["Channel", "ChannelStatus"]}}}}}}}}"#
    );
    let stack_id = create_stack(&router, region, stack, &template).await;
    let described = wait_for_stack(&router, case, region, &stack_id, CREATE_COMPLETE).await;
    let outputs = outputs_of(&described);
    let channel_arn = outputs.get("ChannelArn").cloned().unwrap_or_default();
    assert_eq!(
        outputs.get("ChannelRef"),
        outputs.get("ChannelArn"),
        "case {case:?}: expected the channel's Ref to be the ARN that service minted, got \
         {outputs:?}"
    );
    assert!(
        channel_arn.contains(":channel/"),
        "case {case:?}: expected the published handle to be a channel ARN, got {outputs:?}"
    );
    assert_eq!(
        outputs.get("ChannelStatusAttr").map(String::as_str),
        Some(ACTIVE),
        "case {case:?}: expected the channel's published status to be the one in force, got \
         {outputs:?}"
    );
    let described_channel = wait_until_active(
        &router,
        case,
        region,
        "DescribeChannel",
        &json!({ "ChannelARN": channel_arn }),
        "/ChannelDescription/ChannelStatus",
    )
    .await;
    assert_eq!(
        described_channel
            .pointer("/ChannelDescription/ChannelName")
            .and_then(Value::as_str),
        Some(format!("{stack}-channel").as_str()),
        "case {case:?}: expected the declared channel name to be the one Kinesis holds, got \
         {described_channel}"
    );

    // The deletion half: the channel is gone with the stack.
    let (status, body) =
        cloudformation(&router, region, "DeleteStack", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack must be accepted, got {status} {body}"
    );
    wait_for_stack(&router, case, region, &stack_id, DELETE_COMPLETE).await;
    let (status, answered) = kinesis(
        &router,
        region,
        "DescribeChannel",
        &json!({ "ChannelARN": channel_arn }),
    )
    .await;
    assert_ne!(
        status, 200,
        "case {case:?}: expected the channel to be deleted with the stack, Kinesis still \
         describes it: {answered}"
    );
}
