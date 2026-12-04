// SPDX-License-Identifier: CC0-1.0

//! What the VPC flow-log operations SHARE: the id mint, the documented default record format,
//! the status and delivery outcome a stored flow log reports, the capacity ceiling and the
//! error codes a refusal carries.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there.
//!
//! A flow log is the record of ONE monitored resource: "Creates one or more flow logs to
//! capture information about IP traffic for a specific network interface, subnet, or VPC"
//! (`CreateFlowLogs`), so a call naming N resources mints N flow logs. Each is stored as the
//! modelled `FlowLog` shape ([`ComAmazonawsEc2Amazonec2State::flow_logs`]) for the reason a VPC
//! is stored as a `Vpc`: `DescribeFlowLogs` reports exactly what the create stored, so the two
//! cannot disagree about one flow log. What they share lives here so `CreateFlowLogs`,
//! `DescribeFlowLogs` and `DeleteFlowLogs` cannot answer differently about the same flow log;
//! each operation's own validation stays in its `src/ops/<operation>.rs` file.

use super::*;

/// The status a stored flow log reports: "The status of the flow log (`ACTIVE`)"
/// (`FlowLog$FlowLogStatus`) — the one value the member documents, and the status AWS
/// answers a flow log in as soon as `CreateFlowLogs` has made it, so this store owes it no
/// later move.
pub const FLOW_LOG_STATUS_ACTIVE: &str = "ACTIVE";

/// The delivery outcome a stored flow log reports: "The status of the logs delivery
/// (`SUCCESS` | `FAILED`)" (`FlowLog$DeliverLogsStatus`).
///
/// The outcome a flow log this store holds is in, for every destination type: a create is
/// served only once the destination it asks for resolves and carries the delivery role that
/// destination requires, so the flow log it stored is delivering — the same basis on which
/// the record reports [`FLOW_LOG_STATUS_ACTIVE`]. `FAILED` is the
/// other value the member documents, and belongs to a flow log whose delivery this store
/// knows to be unusable; nothing here stores one, so no flow log carries a
/// `DeliverLogsErrorMessage` either ("Information about the error that occurred" —
/// `FlowLog$DeliverLogsErrorMessage`, which exists only for a delivery that failed).
pub const DELIVER_LOGS_STATUS_SUCCESS: &str = "SUCCESS";

/// The destination type a `CreateFlowLogs` that names none gets: "Default:
/// `cloud-watch-logs`" (`CreateFlowLogsRequest$LogDestinationType`). One of the
/// `LogDestinationType` enum's members
/// (`smithy_query(query="shape",shape="LogDestinationType")`).
pub const LOG_DESTINATION_TYPE_CLOUD_WATCH_LOGS: &str = "cloud-watch-logs";

/// The `LogDestinationType` member naming an S3 bucket.
pub const LOG_DESTINATION_TYPE_S3: &str = "s3";

/// The `LogDestinationType` member naming a Firehose delivery stream.
pub const LOG_DESTINATION_TYPE_KINESIS_DATA_FIREHOSE: &str = "kinesis-data-firehose";

/// The aggregation interval a `CreateFlowLogs` that names none gets: "Default: 600"
/// (`CreateFlowLogsRequest$MaxAggregationInterval`).
pub const DEFAULT_MAX_AGGREGATION_INTERVAL: i32 = 600;

/// The aggregation intervals a flow log may be created with: "The possible values are 60
/// seconds (1 minute) or 600 seconds (10 minutes)"
/// (`CreateFlowLogsRequest$MaxAggregationInterval`), which `FlowLog$MaxAggregationInterval`
/// repeats as "Valid Values: 60 | 600".
pub const FLOW_LOG_AGGREGATION_INTERVALS: [i32; 2] = [60, DEFAULT_MAX_AGGREGATION_INTERVAL];

/// The aggregation interval a transit gateway flow log must use: "This parameter must be 60
/// seconds for transit gateway resource types"
/// (`CreateFlowLogsRequest$MaxAggregationInterval`).
pub const TRANSIT_GATEWAY_MAX_AGGREGATION_INTERVAL: i32 = 60;

/// The id prefix every flow log id carries (`fl-…`, the form EC2 reports a flow log under
/// and `VpcFlowLogId` values take).
pub const FLOW_LOG_ID_PREFIX: &str = "fl";

/// How many bytes a `ClientToken` this service mints for a `CreateFlowLogs` carries before
/// it is written as text: an opaque value, so the only thing its width has to do is make
/// every minted token distinct from every other one.
pub(super) const GENERATED_CLIENT_TOKEN_BYTES: usize = 32;

/// The idempotency token a `CreateFlowLogs` that carried none is answered with.
///
/// "Unique, case-sensitive identifier that you provide to ensure the idempotency of the
/// request" (`CreateFlowLogsRequest$ClientToken`) is answered back on the result
/// (`CreateFlowLogsResult$ClientToken`), so a call that provided no token still learns the
/// token its flow logs are recorded under and can replay itself with it. The value is
/// SERVICE-generated, so it is drawn from the operating system's randomness and never from
/// the request, a counter or a clock: two calls asking for different flow logs must not be
/// handed the same token. Written as base64 text, which is what a token has to be to survive
/// a form-encoded body and an XML answer unchanged.
pub fn generated_client_token() -> String {
    use ::base64::Engine as _;
    use ::ssh_key::rand_core::RngCore;
    let mut bytes = [0u8; GENERATED_CLIENT_TOKEN_BYTES];
    ::ssh_key::rand_core::OsRng.fill_bytes(&mut bytes);
    ::base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The `ResourceType` a `CreateFlowLogs` tag specification may name: the flow log it
/// creates (`ResourceType` enum member `vpc-flow-log`).
pub const RESOURCE_TYPE_VPC_FLOW_LOG: &str = "vpc-flow-log";

/// The `FlowLogsResourceType` members that monitor a transit gateway rather than a network
/// resource — the types `TrafficType` "is not supported for" and whose `ResourceIds` list
/// carries its own smaller maximum (`CreateFlowLogsRequest$TrafficType`,
/// `$ResourceIds`, `$MaxAggregationInterval`).
pub const FLOW_LOG_TRANSIT_GATEWAY_RESOURCE_TYPES: [&str; 2] =
    ["TransitGateway", "TransitGatewayAttachment"];

/// The most resources one `CreateFlowLogs` may name for a transit gateway resource type:
/// "Maximum of 25 for transit gateway resource types"
/// (`CreateFlowLogsRequest$ResourceIds`).
pub const MAX_TRANSIT_GATEWAY_FLOW_LOG_RESOURCE_IDS: usize = 25;

/// The most resources one `CreateFlowLogs` may name for every other resource type:
/// "Maximum of 300 for the other resource types" (`CreateFlowLogsRequest$ResourceIds`).
pub const MAX_FLOW_LOG_RESOURCE_IDS: usize = 300;

/// The most characters a `LogFormat` may carry.
///
/// A CHOSEN retention bound, not a published quota: the member is caller-chosen text the
/// store keeps for as long as the flow log lives, and the model declares no `@length` for
/// it, so the handler is the only place its size can be bounded. Well above the documented
/// default format and any record layout a caller would write. Counted in CHARACTERS, the
/// way every other caller-text bound of this crate is ([`MAX_CLIENT_TOKEN_CHARS`]).
pub const MAX_FLOW_LOG_FORMAT_CHARS: usize = 4096;

/// The file format a flow log's destination options get when the request names none: "The
/// format for the flow log. The default is `plain-text`"
/// (`DestinationOptionsRequest$FileFormat`), a `DestinationFileFormat` enum member.
pub const DEFAULT_FLOW_LOG_FILE_FORMAT: &str = "plain-text";

/// EC2's error code for a flow-log call that named a flow log id this account holds no
/// flow log for (`DeleteFlowLogs`, `InvalidFlowLogId.NotFound`).
pub const INVALID_FLOW_LOG_ID_NOT_FOUND: &str = "InvalidFlowLogId.NotFound";

/// The codes `CreateFlowLogs` refuses an unresolvable `ResourceIds` entry with, one per
/// `FlowLogsResourceType` member that is named by a resource id.
///
/// The id segment is spelled `Id` rather than `ID`, which is how the flow-log API spells
/// its OWN code ([`INVALID_FLOW_LOG_ID_NOT_FOUND`]) and the spelling a recorded
/// `CreateFlowLogs` refusal of an unknown VPC carries. That is a DIVERGENCE from the codes
/// the rest of this crate answers for the same resources — [`INVALID_VPC_ID_NOT_FOUND`] is
/// `InvalidVpcID.NotFound`, [`INVALID_SUBNET_ID_NOT_FOUND`] is `InvalidSubnetID.NotFound`,
/// [`INVALID_NETWORK_INTERFACE_ID_NOT_FOUND`] and
/// [`INVALID_TRANSIT_GATEWAY_ID_NOT_FOUND`] likewise — which is EC2's own documented
/// error-code list for the operations of those resources. Both spellings are therefore
/// deliberate: an operation answers the one its own API family answers, and these four
/// belong to the flow-log family alone. A NAT gateway has no `Invalid…Id.NotFound` code at
/// all, so that resource type keeps [`NAT_GATEWAY_NOT_FOUND`].
pub const INVALID_FLOW_LOG_VPC_ID_NOT_FOUND: &str = "InvalidVpcId.NotFound";

/// The flow-log family's code for a subnet it cannot resolve — see
/// [`INVALID_FLOW_LOG_VPC_ID_NOT_FOUND`] for why the spelling differs from
/// [`INVALID_SUBNET_ID_NOT_FOUND`].
pub const INVALID_FLOW_LOG_SUBNET_ID_NOT_FOUND: &str = "InvalidSubnetId.NotFound";

/// The flow-log family's code for a network interface it cannot resolve — see
/// [`INVALID_FLOW_LOG_VPC_ID_NOT_FOUND`].
pub const INVALID_FLOW_LOG_NETWORK_INTERFACE_ID_NOT_FOUND: &str =
    "InvalidNetworkInterfaceId.NotFound";

/// The flow-log family's code for a transit gateway it cannot resolve — see
/// [`INVALID_FLOW_LOG_VPC_ID_NOT_FOUND`].
pub const INVALID_FLOW_LOG_TRANSIT_GATEWAY_ID_NOT_FOUND: &str =
    "InvalidTransitGatewayId.NotFound";

/// The flow-log family's code for a transit gateway attachment it cannot resolve — see
/// [`INVALID_FLOW_LOG_VPC_ID_NOT_FOUND`].
pub const INVALID_FLOW_LOG_TRANSIT_GATEWAY_ATTACHMENT_ID_NOT_FOUND: &str =
    "InvalidTransitGatewayAttachmentId.NotFound";

/// EC2's error code for a `CreateFlowLogs` that asks for a flow log the account already
/// holds — the same monitoring of the same resource, delivered to the same destination
/// (`FlowLogAlreadyExists`).
pub const FLOW_LOG_ALREADY_EXISTS: &str = "FlowLogAlreadyExists";

/// The error code a create refuses with once the flow-log store is full, in the form EC2
/// names every quota refusal with (`VpcLimitExceeded`, `SubnetLimitExceeded`):
/// `<Resource>LimitExceeded`. The ceiling it reports is this store's
/// ([`MAX_STORED_RECORDS_PER_STORE`]), not a published AWS quota.
pub const FLOW_LOGS_LIMIT_EXCEEDED: &str = "FlowLogsLimitExceeded";

/// Refuse a flow-log call that named flow log ids this account holds no flow log for, the
/// way EC2 refuses the WHOLE batch: HTTP 400 [`INVALID_FLOW_LOG_ID_NOT_FOUND`], with a
/// message built from the request — the count of unknown ids, then the ids themselves, one
/// space before each, which is the form a recorded refusal of a single unknown id shows
/// (`… are not found: [TotalCount: 1] fl-…`).
///
/// Only the UNKNOWN ids are named: an id the account does hold is not at fault and the
/// call leaves it untouched.
pub fn invalid_flow_log_id_not_found<E>(unknown: &[String]) -> Scaffolded<E> {
    Scaffolded::service_error(
        INVALID_FLOW_LOG_ID_NOT_FOUND,
        400,
        format!(
            "These flow log ids in the input list are not found: [TotalCount: {count}] {ids}",
            count = unknown.len(),
            ids = unknown.join(" "),
        ),
    )
}

/// Refuse a create that would take the flow-log store past
/// [`MAX_STORED_RECORDS_PER_STORE`]: HTTP 400 [`FLOW_LOGS_LIMIT_EXCEEDED`].
pub fn flow_logs_limit_exceeded<E>(message: impl Into<String>) -> Scaffolded<E> {
    Scaffolded::service_error(FLOW_LOGS_LIMIT_EXCEEDED, 400, message)
}

/// Refuse a `CreateFlowLogs` that asks for a flow log this account already holds: HTTP 400
/// [`FLOW_LOG_ALREADY_EXISTS`].
///
/// The message carries no variable part — the refusal is about the request as a whole
/// rather than about one member of it, so it names neither the monitored resource nor the
/// flow log already covering it.
pub fn flow_log_already_exists<E>() -> Scaffolded<E> {
    Scaffolded::service_error(
        FLOW_LOG_ALREADY_EXISTS,
        400,
        "Error. There is an existing Flow Log with the same configuration and log destination.",
    )
}

/// Refuse a `CreateFlowLogs` whose `ResourceIds` names a resource of `resource_type` this
/// account does not hold — the whole call, because the batch is resolved before anything is
/// stored.
///
/// Each code is the flow-log family's own for that resource (see
/// [`INVALID_FLOW_LOG_VPC_ID_NOT_FOUND`] for the spelling and why it differs from the code
/// the operations of those resources answer). `resource_type` is a `FlowLogsResourceType`
/// member (`smithy_query(query="shape",shape="FlowLogsResourceType")`).
///
/// The MESSAGE is the flow-log family's own too, and does not vary with the resource kind:
/// the monitored resource is named by its id alone (`Unknown resource <id>`, the wording a
/// recorded refusal of an unresolvable `ResourceIds` entry carries), where
/// [`id_not_found`] spells out the kind it was read as. One message for every member of
/// the enum, because the operation resolves all of them through the one lookup
/// ([`ComAmazonawsEc2Amazonec2State::holds_flow_log_resource`]).
pub fn invalid_flow_log_resource_id<E>(resource_type: &str, resource_id: &str) -> Scaffolded<E> {
    let code = match resource_type {
        "VPC" => INVALID_FLOW_LOG_VPC_ID_NOT_FOUND,
        "Subnet" => INVALID_FLOW_LOG_SUBNET_ID_NOT_FOUND,
        "NetworkInterface" => INVALID_FLOW_LOG_NETWORK_INTERFACE_ID_NOT_FOUND,
        "TransitGateway" => INVALID_FLOW_LOG_TRANSIT_GATEWAY_ID_NOT_FOUND,
        "TransitGatewayAttachment" => INVALID_FLOW_LOG_TRANSIT_GATEWAY_ATTACHMENT_ID_NOT_FOUND,
        // The one remaining `FlowLogsResourceType` member, `RegionalNatGateway`, which has
        // no `Invalid…Id.NotFound` code of its own.
        _ => NAT_GATEWAY_NOT_FOUND,
    };
    Scaffolded::service_error(code, 400, format!("Unknown resource {resource_id}"))
}

/// Refuse a `CreateFlowLogs` that asks for a destination whose delivery needs an IAM role
/// the request did not carry: HTTP 400 [`INVALID_PARAMETER`].
///
/// "The ARN of the IAM role that allows Amazon EC2 to publish flow logs to the log
/// destination. This parameter is required if the destination type is cloud-watch-logs"
/// (`CreateFlowLogsRequest$DeliverLogsPermissionArn`) — so the member is not absent from a
/// request that needed nothing of it, it is absent from one whose `LogDestinationType`
/// makes it mandatory. That is [`INVALID_PARAMETER`] rather than [`MISSING_PARAMETER`],
/// and the message is the service's wording for a member another member makes mandatory:
/// it names `LogDestinationType` and the value `log_destination_type` that required the
/// role, whichever member the request named the destination itself with.
pub fn flow_log_delivery_role_required<E>(log_destination_type: &str) -> Scaffolded<E> {
    Scaffolded::service_error(
        INVALID_PARAMETER,
        400,
        format!(
            "DeliverLogsPermissionArn can't be empty if LogDestinationType is \
             {log_destination_type}."
        ),
    )
}

/// Refuse a `CreateFlowLogs` whose `MaxAggregationInterval` is not an interval a flow log
/// may be created with: HTTP 400 [`INVALID_PARAMETER`], with the sentence a recorded refusal
/// of this class pins — [`INVALID_FLOW_LOG_AGGREGATION_INTERVAL_MESSAGE`], which has no
/// variable part.
///
/// "The possible values are 60 seconds (1 minute) or 600 seconds (10 minutes). This
/// parameter must be 60 seconds for transit gateway resource types"
/// (`CreateFlowLogsRequest$MaxAggregationInterval`): BOTH clauses are the one question of
/// whether the interval the request asked for is one this flow log may have, so an interval
/// outside the pair and an interval the resource type does not admit are the same refusal.
pub fn invalid_flow_log_aggregation_interval<E>() -> Scaffolded<E> {
    Scaffolded::service_error(
        INVALID_PARAMETER,
        400,
        INVALID_FLOW_LOG_AGGREGATION_INTERVAL_MESSAGE,
    )
}

/// EC2's sentence for an aggregation interval a flow log may not be created with: fixed
/// text, naming neither the value the request sent nor the values it could have sent.
pub const INVALID_FLOW_LOG_AGGREGATION_INTERVAL_MESSAGE: &str =
    "Invalid Flow Log Max Aggregation Interval.";

/// The name of the log group a `log-group:` CloudWatch Logs ARN names, or `None` when the
/// ARN names something else — for the caller that gave the destination as an ARN rather
/// than by name ("If the destination type is cloud-watch-logs, specify the ARN of a
/// CloudWatch Logs log group. For example: arn:aws:logs:region:account_id:log-group:my_group
/// Alternatively, use the LogGroupName parameter" —
/// `CreateFlowLogsRequest$LogDestination`). The name is READ OUT of the ARN the request
/// carried; there is no inverse, because an ARN cannot be composed from a group name
/// without a Region and an account the request never named.
///
/// A log-group ARN may carry a further segment after the name — the log-stream wildcard
/// `…:log-group:my_group:*` that a CloudWatch Logs resource ARN conventionally ends with —
/// so the name is the segment up to the next `:`, never the rest of the ARN.
pub fn log_group_name_in_arn(log_destination: &str) -> Option<&str> {
    let (_, resource) = log_destination
        .strip_prefix("arn:")?
        .split_once(":log-group:")?;
    let name = resource.split(':').next().unwrap_or_default();
    (!name.is_empty()).then_some(name)
}

/// The caller-chosen bytes one stored flow log will hold: every member whose length the
/// REQUEST chose, plus the `ClientToken` the token map keeps for it, on top of the fixed
/// [`STORED_RECORD_OVERHEAD_BYTES`] every stored record costs. The id, the creation time
/// and the status are derived by this module, so they are fixed-size.
///
/// The ONE definition of that charge, the way [`carrier_gateway_payload_bytes`] is for a
/// carrier gateway: `CreateFlowLogs` asks it before the write,
/// [`ComAmazonawsEc2Amazonec2State::insert_flow_log`] charges exactly it and records the
/// number it charged, and [`ComAmazonawsEc2Amazonec2State::remove_flow_log`] gives back
/// exactly that number.
pub fn flow_log_payload_bytes(spec: &FlowLogSpec) -> usize {
    let text = |value: Option<&str>| value.map_or(0, str::len);
    STORED_RECORD_OVERHEAD_BYTES
        .saturating_add(tag_list_bytes(&spec.tags))
        .saturating_add(spec.resource_id.len())
        .saturating_add(text(spec.log_group_name.as_deref()))
        .saturating_add(text(spec.log_destination.as_deref()))
        // A request that named no format is stored with the default one, which is text the
        // record holds just the same.
        .saturating_add(
            spec.log_format
                .as_deref()
                .map_or(DEFAULT_FLOW_LOG_FORMAT.len(), str::len),
        )
        .saturating_add(text(spec.deliver_logs_permission_arn.as_deref()))
        .saturating_add(text(spec.deliver_cross_account_role.as_deref()))
        .saturating_add(
            spec.tag_field_specifications
                .iter()
                .flatten()
                .map(|specification| {
                    text(specification.resource_type.as_deref()).saturating_add(
                        specification
                            .tag_keys
                            .iter()
                            .flatten()
                            .map(String::len)
                            .sum::<usize>(),
                    )
                })
                .sum::<usize>(),
        )
        .saturating_add(text(spec.client_token.as_deref()))
}

/// One stored flow log: the modelled [`FlowLog`] shape `DescribeFlowLogs` reports, beside
/// the two facts that shape carries no member for — the bytes this record was charged
/// against [`MAX_STORED_BYTES`], and the `ClientToken` that minted it.
///
/// The charge is kept ON the record, the way [`SecurityGroupRuleRecord`] keeps its own, so
/// a removal gives back exactly what the insert took however the accounting changes later.
/// The token is kept here for the same reason: a removal then reaches the one token entry
/// that names this flow log directly, instead of walking every entry of
/// [`ComAmazonawsEc2Amazonec2State::flow_log_client_tokens`].
#[derive(Debug, Clone)]
pub struct FlowLogRecord {
    /// The flow log as every reader of it reports it.
    pub view: FlowLog,
    /// What [`flow_log_payload_bytes`] charged for this record when it was stored.
    pub payload_bytes: usize,
    /// The `ClientToken` of the `CreateFlowLogs` that minted this flow log, if it carried
    /// one — the key of its [`ComAmazonawsEc2Amazonec2State::flow_log_client_tokens`] entry.
    pub client_token: Option<String>,
}

/// What ONE flow log is created with, beyond everything the service itself derives
/// ([`ComAmazonawsEc2Amazonec2State::insert_flow_log`] mints the id, stamps the creation
/// time, sets the status and fills in the documented defaults).
///
/// One spec per MONITORED RESOURCE: a `CreateFlowLogs` naming several resources builds one
/// of these for each of them, so every flow log of that call is stored the same way.
#[derive(Debug, Clone)]
pub struct FlowLogSpec {
    /// "The ID of the resource being monitored" (`FlowLog$ResourceId`) — one entry of the
    /// call's `ResourceIds`.
    pub resource_id: String,
    /// "The type of traffic captured for the flow log" (`FlowLog$TrafficType`), absent for
    /// the transit gateway resource types the member is not supported for.
    pub traffic_type: Option<String>,
    /// "The type of destination for the flow log data" (`FlowLog$LogDestinationType`),
    /// already defaulted to [`LOG_DESTINATION_TYPE_CLOUD_WATCH_LOGS`] by the caller when
    /// the request named none.
    pub log_destination_type: String,
    /// "The Amazon Resource Name (ARN) of the destination for the flow log data"
    /// (`FlowLog$LogDestination`) — the ARN the REQUEST carried, and `None` for a request
    /// that named a CloudWatch Logs group by name instead, which is the one way the
    /// destination can be given without an ARN.
    pub log_destination: Option<String>,
    /// "The name of the flow log group" (`FlowLog$LogGroupName`) — set only for a
    /// CloudWatch Logs destination, which is the one destination type the member is valid
    /// for.
    pub log_group_name: Option<String>,
    /// "The fields to include in the flow log record" (`CreateFlowLogsRequest$LogFormat`),
    /// or `None` for a request that omitted it — which is what makes the flow log carry
    /// [`DEFAULT_FLOW_LOG_FORMAT`].
    pub log_format: Option<String>,
    /// "The ARN of the IAM role allows the service to publish logs to CloudWatch Logs"
    /// (`FlowLog$DeliverLogsPermissionArn`).
    pub deliver_logs_permission_arn: Option<String>,
    /// "The ARN of the IAM role that allows the service to publish flow logs across
    /// accounts" (`FlowLog$DeliverCrossAccountRole`).
    pub deliver_cross_account_role: Option<String>,
    /// "The maximum interval of time, in seconds, during which a flow of packets is
    /// captured and aggregated into a flow log record"
    /// (`FlowLog$MaxAggregationInterval`), already defaulted by the caller.
    pub max_aggregation_interval: i32,
    /// "The destination options" (`FlowLog$DestinationOptions`), as the request gave them.
    pub destination_options: Option<DestinationOptionsResponse>,
    /// "The tag configuration associated with the Flow Logs Amazon EC2 Tags feature fields
    /// in your custom log format" (`FlowLog$TagFieldSpecifications`).
    pub tag_field_specifications: Option<Vec<TagFieldSpecificationResponse>>,
    /// "The tags for the flow log" (`FlowLog$Tags`).
    pub tags: Vec<Tag>,
    /// The `ClientToken` the request carried, if any: the token map keeps it for as long as
    /// the flow log lives, so the bytes it holds are charged with the flow log's.
    pub client_token: Option<String>,
    /// When the flow log was created ("The date and time the flow log was created" —
    /// `FlowLog$CreationTime`). Taken from the request's instant rather than read here, so
    /// every flow log one call mints carries the same creation time.
    pub created_at: SystemTime,
}

/// What makes two flow logs the SAME flow log: the resource monitored, what is captured of
/// it and how it is recorded, and where the records are delivered.
///
/// Every member a request may leave out is read at the value the stored flow log carries
/// for it, so a create that spelled out a documented default asks for the same thing as one
/// that omitted it. Only what a flow log's own records and their delivery depend on is here:
/// the tags and the delivery roles name no different monitoring, so a request differing in
/// those alone asks for a flow log the account already has.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct FlowLogIdentity {
    /// "The ID of the resource being monitored" (`FlowLog$ResourceId`).
    pub(super) resource_id: Option<String>,
    /// "The type of traffic captured for the flow log" (`FlowLog$TrafficType`).
    pub(super) traffic_type: Option<String>,
    /// "The type of destination for the flow log data" (`FlowLog$LogDestinationType`).
    pub(super) log_destination_type: Option<String>,
    /// WHERE the records go ([`flow_log_destination_of`]).
    pub(super) destination: Option<String>,
    /// "The fields to include in the flow log record" (`FlowLog$LogFormat`), defaulted.
    pub(super) log_format: String,
    /// "The maximum interval of time … during which a flow of packets is captured and
    /// aggregated into a flow log record" (`FlowLog$MaxAggregationInterval`).
    pub(super) max_aggregation_interval: Option<i32>,
    /// "The format for the flow log" (`DestinationOptionsResponse$FileFormat`), defaulted.
    pub(super) file_format: String,
    /// Whether Hive-compatible prefixes are used
    /// (`DestinationOptionsResponse$HiveCompatiblePartitions`), defaulted.
    pub(super) hive_compatible_partitions: bool,
    /// Whether the flow log is partitioned per hour
    /// (`DestinationOptionsResponse$PerHourPartition`), defaulted.
    pub(super) per_hour_partition: bool,
}

impl FlowLogIdentity {
    /// The identity of the flow log one [`FlowLogSpec`] would store.
    pub(super) fn of_spec(spec: &FlowLogSpec) -> Self {
        let (file_format, hive_compatible_partitions, per_hour_partition) =
            flow_log_destination_options_in_force(spec.destination_options.as_ref());
        Self {
            resource_id: Some(spec.resource_id.clone()),
            traffic_type: spec.traffic_type.clone(),
            log_destination_type: Some(spec.log_destination_type.clone()),
            destination: flow_log_destination_of(
                &spec.log_destination_type,
                spec.log_destination.as_deref(),
                spec.log_group_name.as_deref(),
            ),
            log_format: spec
                .log_format
                .clone()
                .unwrap_or_else(|| DEFAULT_FLOW_LOG_FORMAT.to_string()),
            max_aggregation_interval: Some(spec.max_aggregation_interval),
            file_format,
            hive_compatible_partitions,
            per_hour_partition,
        }
    }

    /// The identity of a flow log as this store reports it.
    pub(super) fn of_reported(view: &FlowLog) -> Self {
        let (file_format, hive_compatible_partitions, per_hour_partition) =
            flow_log_destination_options_in_force(view.destination_options.as_ref());
        Self {
            resource_id: view.resource_id.clone(),
            traffic_type: view.traffic_type.clone(),
            log_destination_type: view.log_destination_type.clone(),
            destination: flow_log_destination_of(
                view.log_destination_type.as_deref().unwrap_or_default(),
                view.log_destination.as_deref(),
                view.log_group_name.as_deref(),
            ),
            log_format: view
                .log_format
                .clone()
                .unwrap_or_else(|| DEFAULT_FLOW_LOG_FORMAT.to_string()),
            max_aggregation_interval: view.max_aggregation_interval,
            file_format,
            hive_compatible_partitions,
            per_hour_partition,
        }
    }
}

/// The destination options at the values they are in force with: "The default is plain-text"
/// (`DestinationOptionsRequest$FileFormat`), "The default is false"
/// (`$HiveCompatiblePartitions`, `$PerHourPartition`) — so options left out and options
/// spelled out at their own defaults are one and the same delivery.
pub(super) fn flow_log_destination_options_in_force(
    options: Option<&DestinationOptionsResponse>,
) -> (String, bool, bool) {
    (
        options
            .and_then(|options| options.file_format.clone())
            .unwrap_or_else(|| DEFAULT_FLOW_LOG_FILE_FORMAT.to_string()),
        options
            .and_then(|options| options.hive_compatible_partitions)
            .unwrap_or(false),
        options
            .and_then(|options| options.per_hour_partition)
            .unwrap_or(false),
    )
}

/// Where a flow log's records are delivered, as the ONE value that names that destination.
///
/// A CloudWatch Logs destination is a log GROUP, which a request names either way: "specify
/// the ARN of a CloudWatch Logs log group … Alternatively, use the LogGroupName parameter"
/// (`CreateFlowLogsRequest$LogDestination`) — so the group is the destination however it was
/// named. Every other destination type is named by its ARN alone.
pub(super) fn flow_log_destination_of(
    log_destination_type: &str,
    log_destination: Option<&str>,
    log_group_name: Option<&str>,
) -> Option<String> {
    let named = if log_destination_type == LOG_DESTINATION_TYPE_CLOUD_WATCH_LOGS {
        log_group_name.or_else(|| log_destination.and_then(log_group_name_in_arn))
    } else {
        log_destination
    };
    named.map(str::to_string)
}
