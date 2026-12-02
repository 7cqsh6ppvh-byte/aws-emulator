// SPDX-License-Identifier: CC0-1.0

//! WHICH of a reported flow log's destination-shaped members are present, over the whole
//! `LogDestinationType` enum.
//!
//! The rule under test is STRUCTURAL: each destination type is described by its own members,
//! so which of them a `DescribeFlowLogs` flow log carries follows the `LogDestinationType` in
//! force and nothing else. A log group is named only for CloudWatch Logs ("This parameter is
//! valid only if the destination type is `cloud-watch-logs`" —
//! `CreateFlowLogsRequest$LogGroupName`), the destination options describe the OBJECTS an
//! Amazon S3 delivery writes ("Indicates whether to use Hive-compatible prefixes for flow logs
//! stored in Amazon S3" — `DestinationOptionsResponse$HiveCompatiblePartitions`), and the
//! destination ARN is reported only for the flow log whose request named one ("The Amazon
//! Resource Name (ARN) of the destination for the flow log data" — `FlowLog$LogDestination`).
//! So a client that tells one kind of flow log from another by its member set — the documented
//! way to read a `FlowLog`, the destinations being described by disjoint members — is never
//! told a CloudWatch Logs or Firehose flow log has an Amazon S3 file format and partitioning
//! scheme.
//!
//! The rows span every member of `LogDestinationType`
//! (`smithy_query(query="shape",shape="LogDestinationType")`: `cloud-watch-logs` | `s3` |
//! `kinesis-data-firehose`), including the type a request that names none gets ("Default:
//! cloud-watch-logs" — `CreateFlowLogsRequest$LogDestinationType`), both ways of naming a
//! CloudWatch Logs destination (by group name and by group ARN), and an Amazon S3 destination
//! both with and without destination options named.
//!
//! The harness is the one [`super::flow_log_destination_existence`] mounts: EC2 beside the
//! services that own a flow-log destination, over ONE shared engine, so each destination is
//! created through its own service's wire.

use super::flow_log_destination_existence::{Emulator, REGION, STREAM_SINK_BUCKET};
use super::wire::{self, param, Param};

/// The `LogDestinationType` members, spelled as the model spells them
/// (`smithy_query(query="shape",shape="LogDestinationType")`).
const CLOUD_WATCH_LOGS: &str = "cloud-watch-logs";
const S3: &str = "s3";
const KINESIS_DATA_FIREHOSE: &str = "kinesis-data-firehose";

/// The IAM role a CloudWatch Logs flow log publishes under: "This parameter is required if the
/// destination type is cloud-watch-logs" (`CreateFlowLogsRequest$DeliverLogsPermissionArn`).
const DELIVER_LOGS_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/flow-logs-delivery";

/// The Amazon S3 bucket and the Firehose delivery stream these rows deliver to, both really
/// held by the service that owns them: a destination its owner does not hold turns logging on
/// for nothing, which is [`super::flow_log_destination_existence`]'s concern, not this one's.
const HELD_BUCKET: &str = "ec2-flow-log-member-set";
const HELD_STREAM: &str = "ec2_flow_log_member_set_stream";

/// The members of `FlowLog` that describe WHERE the flow log publishes, each spelled as the
/// ec2Query answer spells it (`smithy_query(query="shape",shape="FlowLog")`: the `xmlName` of
/// `$LogDestination`, `$LogGroupName` and `$DestinationOptions`). Every other member of the
/// shape describes the capture or the delivery's state and is reported whatever the destination
/// type is, so the presence rule is about exactly these three.
const DESTINATION_MEMBERS: [&str; 3] = ["destinationOptions", "logDestination", "logGroupName"];

/// The three members an Amazon S3 flow log's destination options are made of
/// (`smithy_query(query="shape",shape="DestinationOptionsResponse")`, by `xmlName`).
const DESTINATION_OPTIONS_MEMBERS: [&str; 3] =
    ["fileFormat", "hiveCompatiblePartitions", "perHourPartition"];

/// One row: a flow log to create, and the destination-shaped members its read-back must carry.
struct Row {
    case: &'static str,
    /// The create's members beyond the monitored resource and the traffic type.
    params: Vec<Param>,
    /// The `LogDestinationType` the flow log must report — the row's own, or the default for a
    /// row that names none.
    log_destination_type: &'static str,
    /// The members of [`DESTINATION_MEMBERS`] the read-back must carry, in that order.
    expected: &'static [&'static str],
    /// The `(fileFormat, hiveCompatiblePartitions, perHourPartition)` the destination options
    /// must carry where the row reports them, and `None` where it reports none at all.
    options: Option<[&'static str; 3]>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cloud-watch-logs destination named by log group name",
            params: vec![
                param("LogDestinationType", CLOUD_WATCH_LOGS),
                param("LogGroupName", "/aws/vpc/named-by-name"),
                param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN),
            ],
            log_destination_type: CLOUD_WATCH_LOGS,
            // No destination ARN was given, and the destination options are the Amazon S3
            // shape: the group's name is the whole of what this flow log reports.
            expected: &["logGroupName"],
            options: None,
        },
        Row {
            case: "a cloud-watch-logs destination named by log group ARN",
            params: vec![
                param("LogDestinationType", CLOUD_WATCH_LOGS),
                param(
                    "LogDestination",
                    &format!("arn:aws:logs:{REGION}:000000000000:log-group:/aws/vpc/by-arn"),
                ),
                param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN),
            ],
            log_destination_type: CLOUD_WATCH_LOGS,
            // The ARN the request carried is reported, and so is the group it names — still
            // no destination options.
            expected: &["logDestination", "logGroupName"],
            options: None,
        },
        Row {
            case: "the default destination type, named by log group name",
            params: vec![
                param("LogGroupName", "/aws/vpc/defaulted-type"),
                param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN),
            ],
            // "Default: cloud-watch-logs" (`CreateFlowLogsRequest$LogDestinationType`).
            log_destination_type: CLOUD_WATCH_LOGS,
            expected: &["logGroupName"],
            options: None,
        },
        Row {
            case: "an s3 destination naming no destination options",
            params: vec![
                param("LogDestinationType", S3),
                param("LogDestination", &format!("arn:aws:s3:::{HELD_BUCKET}")),
            ],
            log_destination_type: S3,
            // An Amazon S3 delivery HAS an object layout whether or not the create spelled it
            // out, and no log group is named for this type. "The default is plain-text"
            // (`DestinationOptionsRequest$FileFormat`), "The default is false"
            // (`$HiveCompatiblePartitions`, `$PerHourPartition`).
            expected: &["destinationOptions", "logDestination"],
            options: Some(["plain-text", "false", "false"]),
        },
        Row {
            case: "an s3 destination naming every destination option",
            params: vec![
                param("LogDestinationType", S3),
                param(
                    "LogDestination",
                    &format!("arn:aws:s3:::{HELD_BUCKET}/vpc/"),
                ),
                param("DestinationOptions.FileFormat", "parquet"),
                param("DestinationOptions.HiveCompatiblePartitions", "true"),
                param("DestinationOptions.PerHourPartition", "true"),
            ],
            log_destination_type: S3,
            expected: &["destinationOptions", "logDestination"],
            // Every member at the value the create asked for, which is what makes this row
            // differ from the one above it.
            options: Some(["parquet", "true", "true"]),
        },
        Row {
            case: "a kinesis-data-firehose destination",
            params: vec![
                param("LogDestinationType", KINESIS_DATA_FIREHOSE),
                param(
                    "LogDestination",
                    &format!(
                        "arn:aws:firehose:{REGION}:000000000000:deliverystream:{HELD_STREAM}"
                    ),
                ),
            ],
            log_destination_type: KINESIS_DATA_FIREHOSE,
            // This type takes no log group and no destination options at all: the stream's
            // ARN is the whole of its destination.
            expected: &["logDestination"],
            options: None,
        },
    ]
}

#[tokio::test]
async fn a_flow_logs_destination_members_follow_its_destination_type() {
    let emulator = Emulator::new();
    emulator.given_bucket(HELD_BUCKET).await;
    emulator.given_bucket(STREAM_SINK_BUCKET).await;
    emulator.given_delivery_stream(HELD_STREAM).await;

    for (index, row) in rows().into_iter().enumerate() {
        // Each row monitors a VPC of its own, so no row is refused for a flow log another
        // row already created on the same resource.
        let vpc_id = emulator.given_vpc(&format!("10.{index}.0.0/24")).await;
        let case = row.case;

        let mut params = vec![
            param("ResourceType", "VPC"),
            param("ResourceId.1", &vpc_id),
            param("TrafficType", "ALL"),
        ];
        params.extend(row.params);
        let (status, body) = emulator.ec2_call("CreateFlowLogs", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateFlowLogs must answer 200, got {status} with body {body}"
        );

        let (present, reported_type, options, described) =
            read_back(&emulator, case, &vpc_id).await;
        assert_eq!(
            reported_type.as_deref(),
            Some(row.log_destination_type),
            "case {case:?}: expected logDestinationType {expected:?}, got {reported_type:?} \
             in {described}",
            expected = row.log_destination_type,
        );
        assert_eq!(
            present, row.expected,
            "case {case:?}: expected the destination members {expected:?}, got {present:?} \
             in {described}",
            expected = row.expected,
        );
        // Where the options ARE reported, every member of them carries the value in force —
        // so the member set above is a whole object layout rather than an empty element, and
        // two rows reporting the options differ in what they report.
        assert_eq!(
            options,
            row.options.map(|values| values.map(String::from)),
            "case {case:?}: expected the destination options {expected:?}, got {options:?} \
             in {described}",
            expected = row.options,
        );
    }
}

/// The read-back of the one flow log monitoring `resource_id`: which of
/// [`DESTINATION_MEMBERS`] it carries, the `logDestinationType` it reports, the
/// [`DESTINATION_OPTIONS_MEMBERS`] its destination options carry (`None` when it carries no
/// destination options at all), and the body it was all read from.
///
/// Read off `DescribeFlowLogs` rather than the create's own answer, because the read-back is
/// what a client branches on.
async fn read_back(
    emulator: &Emulator,
    case: &str,
    resource_id: &str,
) -> (Vec<String>, Option<String>, Option<[String; 3]>, String) {
    let (status, body) = emulator
        .ec2_call(
            "DescribeFlowLogs",
            &[
                param("Filter.1.Name", "resource-id"),
                param("Filter.1.Value.1", resource_id),
            ],
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeFlowLogs for {resource_id} must answer 200, got {status} with \
         body {body}"
    );
    let document = wire::document(case, &body);
    let flow_log = document
        .descendants()
        .find(|node| node.is_element() && wire::child(*node, "flowLogId").is_some())
        .unwrap_or_else(|| {
            panic!("case {case:?}: no flow log reported for {resource_id} in {body}")
        });
    let present: Vec<String> = DESTINATION_MEMBERS
        .iter()
        .filter(|member| wire::child(flow_log, member).is_some())
        .map(|member| (*member).to_string())
        .collect();
    let options: Option<[String; 3]> = wire::child(flow_log, "destinationOptions").map(|options| {
        DESTINATION_OPTIONS_MEMBERS.map(|member| {
            wire::child_text(options, member).unwrap_or_else(|| {
                panic!("case {case:?}: no <{member}> in the destination options of {body}")
            })
        })
    });
    let reported_type = wire::child_text(flow_log, "logDestinationType");
    (present, reported_type, options, body)
}
