// SPDX-License-Identifier: CC0-1.0

//! The VPC flow log a stack declares, read back through AMAZON EC2's own wire, beside the
//! CloudWatch Logs group or the Amazon S3 bucket the same stack declares as its destination.
//!
//! RULE: a stack that reports `CREATE_COMPLETE` has created each declared resource in the
//! service that OWNS it, and the physical resource id it publishes for one is the identifier
//! that service assigned — so the `fl-…` id a flow-log resource publishes is one
//! `DescribeFlowLogs` answers for, with the monitored resource, the captured traffic, the
//! destination and the aggregation interval the template declared, a flow log a describe
//! FILTERED by the monitored resource reports (which is how a client finds the flow log of a
//! VPC at all), and one the stack's deletion takes away again. The destination the declaration
//! names is created in ITS owning service too, so a `cloud-watch-logs` flow log's group is one
//! `DescribeLogGroups` lists under the stack's own name prefix and `DescribeLogStreams` then
//! answers for.
//!
//! The rows differ along what the rule generalises over: the destination type
//! (`cloud-watch-logs`, `s3`), the kind of monitored resource (a VPC, a subnet of one) and so
//! which resource the flow log is declared against, the captured traffic (`ALL`, `REJECT`,
//! `ACCEPT`), the aggregation interval (60, 600, none declared at all), whether the
//! declaration states destination options and a log format of its own, and the template
//! spelling (JSON, YAML).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::ec2_tag_value as tag_value;
use crate::logs_group_children_resources::logs;
use crate::stack_lifecycle::{
    call, deploy, ec2, is_service_assigned_id, member, router, wait_for_the_transition, xml_text,
    xml_texts, SERVICE_ID_HEX_DIGITS,
};

/// One deployment of a flow log: the template, and what Amazon EC2 must report about the flow
/// log it declares.
struct FlowLogCase {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    /// The logical id of the `AWS::EC2::FlowLog`, and of the resource it monitors.
    flow_log: &'static str,
    monitored: &'static str,
    /// `FlowLogsResourceType` the declaration states, which is also the kind of id the
    /// monitored resource carries (`vpc`, `subnet`).
    resource_type: &'static str,
    monitored_id_prefix: &'static str,
    /// The members `DescribeFlowLogs` must report for it, as `(element, text)` — the declared
    /// traffic type, destination type, destination and interval, each under the member name
    /// that call reports it as (`smithy_query(query="shape",shape="FlowLog")`).
    reported: &'static [(&'static str, &'static str)],
    /// The elements the answer must NOT carry for this destination, if any.
    absent: &'static [&'static str],
    /// The log group the declaration names as its destination, where it names one: the group
    /// `DescribeLogGroups` must list under the stack's own name prefix.
    destination_group: Option<&'static str>,
}

const FLOW_LOG_CASES: &[FlowLogCase] = &[
    FlowLogCase {
        case: "a VPC's whole traffic to a declared CloudWatch Logs group, in JSON",
        stack: "flow-log-cwl",
        template: concat!(
            r#"{"Resources":{
            "Vpc":{"Type":"AWS::EC2::VPC","Properties":{"CidrBlock":"10.10.0.0/16"}},
            "Group":{"Type":"AWS::Logs::LogGroup","Properties":{
              "LogGroupName":"flow-log-cwl-destination","RetentionInDays":7}},
            "Role":{"Type":"AWS::IAM::Role","Properties":{
              "AssumeRolePolicyDocument":"#,
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
                "Principal":{"Service":"vpc-flow-logs.amazonaws.com"},
                "Action":"sts:AssumeRole"}]}"#,
            r#"}},
            "FlowLog":{"Type":"AWS::EC2::FlowLog","Properties":{
              "ResourceId":{"Ref":"Vpc"},"ResourceType":"VPC","TrafficType":"ALL",
              "LogDestinationType":"cloud-watch-logs",
              "LogGroupName":{"Ref":"Group"},
              "DeliverLogsPermissionArn":{"Fn::GetAtt":["Role","Arn"]},
              "MaxAggregationInterval":60,
              "Tags":[{"Key":"Tier","Value":"network"}]}}},
          "Outputs":{
            "FlowLogId":{"Value":{"Ref":"FlowLog"}},
            "MonitoredId":{"Value":{"Ref":"Vpc"}}}}"#,
        ),
        flow_log: "FlowLog",
        monitored: "Vpc",
        resource_type: "VPC",
        monitored_id_prefix: "vpc",
        reported: &[
            ("trafficType", "ALL"),
            ("logDestinationType", "cloud-watch-logs"),
            ("logGroupName", "flow-log-cwl-destination"),
            ("maxAggregationInterval", "60"),
            ("flowLogStatus", "ACTIVE"),
        ],
        // A flow log publishing to CloudWatch Logs has no S3 destination of its own.
        absent: &["logDestination"],
        destination_group: Some("flow-log-cwl-destination"),
    },
    FlowLogCase {
        case: "a subnet's rejected traffic to a declared bucket, with destination options, in \
               YAML",
        stack: "flow-log-s3",
        template: concat!(
            "Resources:\n",
            "  Vpc:\n",
            "    Type: AWS::EC2::VPC\n",
            "    Properties:\n",
            "      CidrBlock: 172.20.0.0/16\n",
            "  Tier:\n",
            "    Type: AWS::EC2::Subnet\n",
            "    Properties:\n",
            "      VpcId: !Ref Vpc\n",
            "      CidrBlock: 172.20.1.0/24\n",
            "  Archive:\n",
            "    Type: AWS::S3::Bucket\n",
            "    Properties:\n",
            "      BucketName: flow-log-s3-archive\n",
            "  FlowLog:\n",
            "    Type: AWS::EC2::FlowLog\n",
            "    Properties:\n",
            "      ResourceId: !Ref Tier\n",
            "      ResourceType: Subnet\n",
            "      TrafficType: REJECT\n",
            "      LogDestinationType: s3\n",
            "      LogDestination: !GetAtt Archive.Arn\n",
            "      MaxAggregationInterval: 600\n",
            "      DestinationOptions:\n",
            "        FileFormat: parquet\n",
            "        HiveCompatiblePartitions: false\n",
            "        PerHourPartition: true\n",
            "Outputs:\n",
            "  FlowLogId:\n",
            "    Value: !Ref FlowLog\n",
            "  MonitoredId:\n",
            "    Value: !Ref Tier\n",
        ),
        flow_log: "FlowLog",
        monitored: "Tier",
        resource_type: "Subnet",
        monitored_id_prefix: "subnet",
        reported: &[
            ("trafficType", "REJECT"),
            ("logDestinationType", "s3"),
            ("logDestination", "arn:aws:s3:::flow-log-s3-archive"),
            ("maxAggregationInterval", "600"),
            ("fileFormat", "parquet"),
            ("perHourPartition", "true"),
            ("flowLogStatus", "ACTIVE"),
        ],
        // A flow log publishing to Amazon S3 names no log group.
        absent: &["logGroupName"],
        destination_group: None,
    },
    FlowLogCase {
        case: "a VPC's accepted traffic to a group named by a declared format, with no interval \
               declared, in YAML",
        stack: "flow-log-default-interval",
        template: concat!(
            "Resources:\n",
            "  Vpc:\n",
            "    Type: AWS::EC2::VPC\n",
            "    Properties:\n",
            "      CidrBlock: 192.168.0.0/18\n",
            "  Group:\n",
            "    Type: AWS::Logs::LogGroup\n",
            "    Properties:\n",
            "      LogGroupName: flow-log-default-interval-group\n",
            "  Role:\n",
            "    Type: AWS::IAM::Role\n",
            "    Properties:\n",
            "      AssumeRolePolicyDocument:\n",
            "        Version: \"2012-10-17\"\n",
            "        Statement:\n",
            "          - Effect: Allow\n",
            "            Principal:\n",
            "              Service: vpc-flow-logs.amazonaws.com\n",
            "            Action: sts:AssumeRole\n",
            "  FlowLog:\n",
            "    Type: AWS::EC2::FlowLog\n",
            "    Properties:\n",
            "      ResourceId: !Ref Vpc\n",
            "      ResourceType: VPC\n",
            "      TrafficType: ACCEPT\n",
            "      LogDestinationType: cloud-watch-logs\n",
            "      LogGroupName: !Ref Group\n",
            "      DeliverLogsPermissionArn: !GetAtt Role.Arn\n",
            "      LogFormat: \"${interface-id} ${srcaddr} ${dstaddr} ${action}\"\n",
            "Outputs:\n",
            "  FlowLogId:\n",
            "    Value: !Ref FlowLog\n",
            "  MonitoredId:\n",
            "    Value: !Ref Vpc\n",
        ),
        flow_log: "FlowLog",
        monitored: "Vpc",
        resource_type: "VPC",
        monitored_id_prefix: "vpc",
        reported: &[
            ("trafficType", "ACCEPT"),
            ("logDestinationType", "cloud-watch-logs"),
            ("logGroupName", "flow-log-default-interval-group"),
            ("logFormat", "${interface-id} ${srcaddr} ${dstaddr} ${action}"),
            // "Valid Values: 60 | 600" (`FlowLog$MaxAggregationInterval`), of which 600 is
            // what a flow log that declares none captures over.
            ("maxAggregationInterval", "600"),
            ("flowLogStatus", "ACTIVE"),
        ],
        absent: &["logDestination"],
        destination_group: Some("flow-log-default-interval-group"),
    },
];

/// The stack's `Outputs` as the key-to-value map a client reads them as.
async fn outputs(router: &MultiServiceRouter, stack: &str) -> Vec<(String, String)> {
    let (status, body) = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "DescribeStacks({stack}) must answer 200, got {status} {body}"
    );
    xml_texts(&body, "OutputKey")
        .into_iter()
        .zip(xml_texts(&body, "OutputValue"))
        .collect()
}

/// One output's value, or the empty string where the stack published no such output.
fn output(outputs: &[(String, String)], key: &str) -> String {
    outputs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

/// The `PhysicalResourceId` the stack reports for one of its resources.
async fn physical_id(router: &MultiServiceRouter, stack: &str, logical_id: &str) -> String {
    let (status, body) = call(
        router,
        "DescribeStackResources",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeStackResources({stack}, {logical_id}) must answer 200, got {status} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// The names `DescribeLogGroups` reports for the prefix `prefix` — the read a client that knows
/// only the stack's name makes to find the group the stack declared.
async fn group_names(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let (status, document) = logs(
        router,
        "DescribeLogGroups",
        &json!({"logGroupNamePrefix": prefix}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLogGroups(logGroupNamePrefix={prefix:?}) must answer 200, got \
         {status} with {document}"
    );
    document
        .get("logGroups")
        .and_then(Value::as_array)
        .map(|groups| {
            groups
                .iter()
                .filter_map(|group| {
                    group
                        .get("logGroupName")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn the_flow_log_a_stack_declares_is_created_in_ec2() {
    for row in FLOW_LOG_CASES {
        let case = row.case;
        let router = router();
        deploy(&router, row.stack, row.template).await;

        // The id the stack publishes for the flow log is the one Amazon EC2 minted: `fl-` plus
        // the 17 hexadecimal characters that service's ids carry, and the same value its `Ref`
        // and its physical resource id report.
        let published = outputs(&router, row.stack).await;
        let flow_log_id = output(&published, "FlowLogId");
        assert!(
            is_service_assigned_id(&flow_log_id, "fl"),
            "case {case:?}: expected the FlowLogId output to carry fl- plus \
             {SERVICE_ID_HEX_DIGITS} hexadecimal characters, got {flow_log_id:?}"
        );
        assert_eq!(
            physical_id(&router, row.stack, row.flow_log).await,
            flow_log_id,
            "case {case:?}: expected the flow log's physical id to be the id the output carries"
        );
        let monitored_id = output(&published, "MonitoredId");
        assert!(
            is_service_assigned_id(&monitored_id, row.monitored_id_prefix),
            "case {case:?}: expected the monitored {} to carry a {}- id, got {monitored_id:?}",
            row.monitored,
            row.monitored_id_prefix
        );

        // Amazon EC2 holds that flow log, configured as the template declared it.
        let (status, described) =
            ec2(&router, "DescribeFlowLogs", &[("FlowLogId.1", &flow_log_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the flow log {flow_log_id:?} the stack created, got \
             {status} {described}"
        );
        assert_eq!(
            xml_text(&described, "flowLogId").as_deref(),
            Some(flow_log_id.as_str()),
            "case {case:?}: expected the read to report that flow log, got {described}"
        );
        assert_eq!(
            xml_text(&described, "resourceId").as_deref(),
            Some(monitored_id.as_str()),
            "case {case:?}: expected the flow log to monitor the declared {}, got {described}",
            row.monitored
        );
        for (element, expected) in row.reported {
            assert_eq!(
                xml_text(&described, element).as_deref(),
                Some(*expected),
                "case {case:?}: expected <{element}> to report {expected:?}, got {described}"
            );
        }
        for element in row.absent {
            assert_eq!(
                xml_text(&described, element),
                None,
                "case {case:?}: expected no <{element}> for a {} destination, got {described}",
                row.resource_type
            );
        }
        // The provenance CloudFormation records on every resource it creates reached EC2,
        // which only a real create could carry.
        assert_eq!(
            tag_value(&described, "aws:cloudformation:logical-id"),
            Some(row.flow_log.to_string()),
            "case {case:?}: expected the flow log to carry the stack's logical-id tag, got \
             {described}"
        );
        assert_eq!(
            tag_value(&described, "aws:cloudformation:stack-name"),
            Some(row.stack.to_string()),
            "case {case:?}: expected the flow log to carry the stack-name tag, got {described}"
        );

        // ...and the describe FILTERED by the monitored resource reports it, which is the read
        // a client that knows only its VPC or subnet makes.
        let (status, filtered) = ec2(
            &router,
            "DescribeFlowLogs",
            &[
                ("Filter.1.Name", "resource-id"),
                ("Filter.1.Value.1", &monitored_id),
            ],
        )
        .await;
        assert_eq!(
            (status, xml_text(&filtered, "flowLogId")),
            (200, Some(flow_log_id.clone())),
            "case {case:?}: expected the flow log of {monitored_id:?} to be reported, got \
             {status} {filtered}"
        );

        // The destination the declaration names exists in the service that owns it: a
        // CloudWatch Logs group the stack declared is listed under the stack's own name prefix
        // — the read that finds it — and `DescribeLogStreams` answers for it.
        if let Some(group) = row.destination_group {
            let listed = group_names(&router, case, row.stack).await;
            assert!(
                listed.contains(&group.to_string()),
                "case {case:?}: expected DescribeLogGroups({:?}) to list the declared group \
                 {group:?}, got {listed:?}",
                row.stack
            );
            let (status, streams) = logs(
                &router,
                "DescribeLogStreams",
                &json!({"logGroupName": group}),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: DescribeLogStreams({group:?}) must answer 200, got {status} \
                 with {streams}"
            );
        }

        // ...and deleting the stack takes the flow log away in EC2, which is what the stack
        // having created it means: the describe that reported it reports no flow log at all
        // afterwards, by its id and by the resource it monitored.
        let (status, body) = call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack must answer 200, got {status} {body}"
        );
        wait_for_the_transition().await;
        let (status, gone) =
            ec2(&router, "DescribeFlowLogs", &[("FlowLogId.1", &flow_log_id)]).await;
        assert_eq!(
            (status, xml_text(&gone, "flowLogId")),
            (200, None),
            "case {case:?}: expected EC2 to hold no flow log {flow_log_id:?} after the stack was \
             deleted, got {status} {gone}"
        );
        let (status, unmonitored) = ec2(
            &router,
            "DescribeFlowLogs",
            &[
                ("Filter.1.Name", "resource-id"),
                ("Filter.1.Value.1", &monitored_id),
            ],
        )
        .await;
        assert_eq!(
            (status, xml_text(&unmonitored, "flowLogId")),
            (200, None),
            "case {case:?}: expected no flow log of {monitored_id:?} after the stack was \
             deleted, got {status} {unmonitored}"
        );
    }
}
