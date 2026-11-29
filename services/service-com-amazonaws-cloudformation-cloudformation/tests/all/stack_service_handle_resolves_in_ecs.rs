// SPDX-License-Identifier: CC0-1.0

//! The handle a stack PUBLISHES for an `AWS::ECS::Service` addresses that service in Amazon
//! ECS's own API.
//!
//! RULE under test: **a resource a stack reports created exists in the service that owns it,
//! under every spelling of the handle that service accepts for it** — so `DescribeServices`
//! given the ARN a completed stack published for its `AWS::ECS::Service`, or the service's
//! short name, or both of them in one call, reports the service in `services` with an EMPTY
//! `failures` list, and reports a `MISSING` failure only for a name the stack never created.
//!
//! `DescribeServices$services` takes "a list of services to describe" and `$cluster` "the short
//! name or full Amazon Resource Name (ARN)" of their cluster
//! (`smithy_query(query="operation",operation="DescribeServices",
//! model_path="services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/com-amazonaws-ecs-amazonec2containerservicev20141113.json")`),
//! which is what makes each spelling below one the API admits: the rule is that the handle the
//! STACK published is among them.
//!
//! Every case drives the real request path through one router — the CloudFormation calls over
//! the awsQuery wire, the Amazon ECS calls over `awsJson1_1` — so what is asserted is what a
//! client that deploys the template and then drives the service through the ECS API observes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_and_ecs_service_resources::ecs;
use crate::dynamodb_table_resources::failure_reasons;
use crate::stack_lifecycle::{
    acknowledging_iam, create_stack, output_value, router, settled_stack, xml_text, ACCOUNT_ID,
    REGION,
};

/// One deployed stack: what its `AWS::ECS::Service` declares, and how its declaration
/// addresses the cluster that hosts it.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `ServiceName` the declaration states, or `None` where CloudFormation names it.
    declared_name: Option<&'static str>,
    /// Whether the declaration addresses the cluster by the ARN `Fn::GetAtt` publishes for it
    /// rather than by the name a `Ref` returns — both of which `CreateService$cluster` admits.
    cluster_by_arn: bool,
    /// The `DesiredCount` the declaration states.
    desired_count: u32,
}

/// The rows differ along what the rule generalises over: whether the template NAMES the
/// service (so the handle carries a name CloudFormation decided), how the declaration spells
/// the cluster the service is created in, and how many tasks the scheduler keeps.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a named service, its cluster addressed by name",
            stack: "ecs-handle-named",
            declared_name: Some("orders"),
            cluster_by_arn: false,
            desired_count: 1,
        },
        Row {
            case: "a service CloudFormation names, its cluster addressed by name",
            stack: "ecs-handle-unnamed",
            declared_name: None,
            cluster_by_arn: false,
            desired_count: 3,
        },
        Row {
            case: "a named service, its cluster addressed by ARN",
            stack: "ecs-handle-cluster-arn",
            declared_name: Some("checkout"),
            cluster_by_arn: true,
            desired_count: 2,
        },
    ]
}

/// The template one row deploys: the cluster, the task definition its tasks run, the service
/// that keeps them, and the outputs that publish the handles a client reads back.
fn template(row: &Row) -> String {
    let mut properties = json!({
        "Cluster": if row.cluster_by_arn {
            json!({"Fn::GetAtt": ["Cluster", "Arn"]})
        } else {
            json!({"Ref": "Cluster"})
        },
        "TaskDefinition": {"Ref": "Task"},
        "DesiredCount": row.desired_count,
    });
    let members = properties
        .as_object_mut()
        .expect("the declaration is an object");
    if let Some(name) = row.declared_name {
        members.insert("ServiceName".to_string(), json!(name));
    }
    json!({
        "Resources": {
            "Cluster": {
                "Type": "AWS::ECS::Cluster",
                "Properties": {"ClusterName": format!("{}-cluster", row.stack)},
            },
            "Task": {
                "Type": "AWS::ECS::TaskDefinition",
                "Properties": {
                    "Family": format!("{}-task", row.stack),
                    "ContainerDefinitions": [{
                        "Name": "app",
                        "Image": "public.ecr.aws/nginx/nginx:latest",
                        "Memory": 128,
                    }],
                },
            },
            "Service": {"Type": "AWS::ECS::Service", "Properties": properties},
        },
        "Outputs": {
            "ClusterName": {"Value": {"Ref": "Cluster"}},
            "ClusterArn": {"Value": {"Fn::GetAtt": ["Cluster", "Arn"]}},
            "ServiceArn": {"Value": {"Ref": "Service"}},
            "ServiceName": {"Value": {"Fn::GetAtt": ["Service", "Name"]}},
        },
    })
    .to_string()
}

/// Deploy one row's template and answer the completed stack's `DescribeStacks` body.
///
/// The wait is for the CONDITION — a status that is no longer an operation in flight — under
/// the shared waiter's own generous deadline, never for a span of the clock.
async fn deployed(router: &MultiServiceRouter, case: &str, stack: &str, body: &str) -> String {
    let (status, answered) = create_stack(router, stack, body, &acknowledging_iam(&[])).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {answered}"
    );
    let described = settled_stack(router, case, stack).await;
    let reported = xml_text(&described, "StackStatus");
    assert_eq!(
        reported.as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the create to complete, got {reported:?} because {:?}",
        failure_reasons(router, stack).await
    );
    described
}

/// The handles one deployed stack published for its service and the cluster that hosts it.
struct Published {
    cluster_name: String,
    cluster_arn: String,
    service_arn: String,
    service_name: String,
}

impl Published {
    /// What the stack reports under its four outputs.
    fn of(case: &str, described: &str) -> Self {
        let published = Self {
            cluster_name: output_value(described, "ClusterName").unwrap_or_default(),
            cluster_arn: output_value(described, "ClusterArn").unwrap_or_default(),
            service_arn: output_value(described, "ServiceArn").unwrap_or_default(),
            service_name: output_value(described, "ServiceName").unwrap_or_default(),
        };
        for (output, value) in [
            ("ClusterName", &published.cluster_name),
            ("ClusterArn", &published.cluster_arn),
            ("ServiceArn", &published.service_arn),
            ("ServiceName", &published.service_name),
        ] {
            assert!(
                !value.is_empty(),
                "case {case:?}: expected the stack to publish {output}, got {value:?}"
            );
        }
        published
    }

    /// Every spelling of the published handle `DescribeServices` admits, as (case, request)
    /// pairs: the ARN the stack published, the service's short name, the two of them in ONE
    /// call (which name one service, so one answer), and the ARN inside a cluster addressed by
    /// its own ARN.
    fn addressings(&self) -> Vec<(&'static str, Value)> {
        vec![
            (
                "the ARN the stack published",
                json!({"cluster": &self.cluster_name, "services": [&self.service_arn]}),
            ),
            (
                "the service's short name",
                json!({"cluster": &self.cluster_name, "services": [&self.service_name]}),
            ),
            (
                "the short name and the ARN in one call",
                json!({
                    "cluster": &self.cluster_name,
                    "services": [&self.service_name, &self.service_arn],
                }),
            ),
            (
                "the ARN, in a cluster addressed by its own ARN",
                json!({"cluster": &self.cluster_arn, "services": [&self.service_arn]}),
            ),
        ]
    }
}

#[tokio::test]
async fn the_handle_a_stack_publishes_describes_the_service_in_ecs() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let described = deployed(&router, case, row.stack, &template(&row)).await;
        let published = Published::of(case, &described);

        // The handle is the service's own ARN: `Ref` "returns the Amazon Resource Name (ARN)"
        // for this type, and that ARN carries the cluster the service was created in.
        assert_eq!(
            published.service_arn,
            format!(
                "arn:aws:ecs:{REGION}:{ACCOUNT_ID}:service/{}/{}",
                published.cluster_name, published.service_name
            ),
            "case {case:?}: expected the published handle to be the service's own ARN, got {:?}",
            published.service_arn
        );
        if let Some(declared) = row.declared_name {
            assert_eq!(
                published.service_name, declared,
                "case {case:?}: expected the service to carry the declared name {declared:?}, \
                 got {:?}",
                published.service_name
            );
        }

        for (spelling, request) in published.addressings() {
            let case = format!("{case} addressed by {spelling}");
            let (status, document) = ecs(&router, "DescribeServices", &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from DescribeServices, got {status} with \
                 {document}"
            );
            let failures = document
                .get("failures")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                failures.is_empty(),
                "case {case:?}: expected no failures for the handle the stack published, got \
                 {failures:?}"
            );
            let services = document
                .get("services")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                services.len(),
                1,
                "case {case:?}: expected Amazon ECS to report exactly the one service the \
                 stack created, got {services:?}"
            );
            let service = &services[0];
            assert_eq!(
                service.get("serviceArn").and_then(Value::as_str),
                Some(published.service_arn.as_str()),
                "case {case:?}: expected the service Amazon ECS holds to be the one the stack \
                 published, got {service}"
            );
            assert_eq!(
                service.get("serviceName").and_then(Value::as_str),
                Some(published.service_name.as_str()),
                "case {case:?}: expected the service to carry the published name, got {service}"
            );
            assert_eq!(
                service.get("desiredCount").and_then(Value::as_u64),
                Some(u64::from(row.desired_count)),
                "case {case:?}: expected the declared desired count {} to be in force, got \
                 {service}",
                row.desired_count
            );
        }
    }
}

/// The other side of the same rule: `MISSING` is reported for a service the cluster really
/// does not hold — a name no stack created — and that failure does not sweep up the service
/// the stack did create when both are named in one call.
#[tokio::test]
async fn a_name_no_stack_created_is_the_only_missing_failure() {
    /// `Failure$reason` for an identifier that names nothing, as the batch reads of this
    /// service answer it.
    const MISSING: &str = "MISSING";

    let row = Row {
        case: "a name the cluster does not hold, beside the one it does",
        stack: "ecs-handle-missing",
        declared_name: Some("payments"),
        cluster_by_arn: false,
        desired_count: 1,
    };
    let case = row.case;
    let router = router();
    let described = deployed(&router, case, row.stack, &template(&row)).await;
    let published = Published::of(case, &described);

    let absent = "no-such-service";
    let (status, document) = ecs(
        &router,
        "DescribeServices",
        &json!({
            "cluster": &published.cluster_name,
            "services": [&published.service_arn, absent],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeServices, got {status} with {document}"
    );
    let services = document
        .get("services")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        services
            .first()
            .and_then(|service| service.get("serviceArn"))
            .and_then(Value::as_str),
        Some(published.service_arn.as_str()),
        "case {case:?}: expected the service the stack created to still be reported, got \
         {services:?}"
    );
    assert_eq!(
        services.len(),
        1,
        "case {case:?}: expected exactly the one service the cluster holds, got {services:?}"
    );
    let failures = document
        .get("failures")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        failures,
        vec![json!({
            "arn": format!(
                "arn:aws:ecs:{REGION}:{ACCOUNT_ID}:service/{}/{absent}",
                published.cluster_name
            ),
            "reason": MISSING,
        })],
        "case {case:?}: expected one MISSING failure for {absent:?} alone, got {failures:?}"
    );
}
