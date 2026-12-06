// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH ROWS the vended-log delivery catalogue publishes and what each of
//! them carries, as `DescribeConfigurationTemplates` reports them.
//!
//! The rule under test: a row of the catalogue is the SENDING SERVICE'S OWN published data —
//! one row per (kind of resource, log type) that service vends logs from, each carrying that
//! sender's record (`allowedFields` with its mandatory flags, in the order `recordFields`
//! restates them), the suffix-path variables it offers, the default object layout it partitions
//! by and the S3 Tables datasource it binds to. Nothing in a row is derived from another
//! sender's row, from the name of the resource type, or from a default this service chose:
//!
//! * a service that vends the same log type from TWO kinds of resource publishes a row for each,
//!   and where the record names the resource it came from, each row names ITS OWN kind;
//! * a log type sent by a CAPABILITY of a resource is published under that capability's own
//!   resource type, not under the resource's;
//! * `defaultDeliveryConfigValues.s3DeliveryConfiguration.suffixPath` names only the variables
//!   the sender's own default partitions by — a variable merely OFFERED in
//!   `allowedSuffixPathFields` is not one the default writes;
//! * `allowedOutputFormats` is narrowed by the record: a record one of whose fields is a nested
//!   document is on offer as a structured document alone, and the delimiters a caller may choose
//!   between are published for it all the same, because they belong to the delivery
//!   configuration its destination accepts.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so what is
//! asserted here is what a client reads off the wire.
//!
//! The table spans the rule rather than one request: rows of senders that vend one log type from
//! two kinds of resource, a capability of a resource, a record carrying a nested document, a
//! record of an alias rather than of a generic envelope, an OpenTelemetry record, a sender whose
//! default partitions by time alone, a service-specific event family and a fixed-shape line
//! bound to an S3 Tables datasource.
//!
//! The row contents are each sender's published data, which this operation is the only place AWS
//! publishes: the model enumerates no template's contents
//! (`smithy_query(query="shape",shape="ConfigurationTemplate")` names the members, not their
//! values), while the log types are the ones the `logType` member of `PutDeliverySourceRequest`
//! names for each sender
//! (`smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).

use serde_json::{json, Value};

use crate::harness::Logs;

/// The operation under test.
const DESCRIBE: &str = "DescribeConfigurationTemplates";

/// The largest page the model admits (`DescribeLimit` is `range 1..50`).
const MAX_LIMIT: usize = 50;

/// The `DeliveryDestinationType`s a template is published for, in the order the model's enum
/// DECLARES them (`smithy_query(query="shape",shape="DeliveryDestinationType")` answers
/// `[S3, CWL, FH, XRAY]`): the three that receive a record, the object destination first.
const DESTINATION_TYPE_ORDER: [&str; 3] = ["S3", "CWL", "FH"];

/// The `OutputFormat`s a delivery that WRITES OBJECTS can be written in, and the ones a
/// destination that stores or forwards records can, as the model's `OutputFormat` enum spells
/// them.
const OBJECT_FORMATS: [&str; 4] = ["plain", "json", "w3c", "parquet"];
const RECORD_FORMATS: [&str; 2] = ["plain", "json"];
const STREAM_FORMATS: [&str; 3] = ["plain", "json", "raw"];

/// The one rendering a record carrying a NESTED DOCUMENT is on offer in, whatever its
/// destination could otherwise store.
const STRUCTURED_FORMATS: [&str; 1] = ["json"];

/// The field delimiters a template publishes wherever its destination receives a RECORD, and
/// the one it defaults to: `FieldDelimiter` is modelled `@length 0..5`, so NO delimiter is a
/// value in its own right.
const FIELD_DELIMITERS: [&str; 3] = ["\t", " ", ","];
const DEFAULT_FIELD_DELIMITER: &str = "";

/// The suffix-path variable lists the senders below offer: one naming the sending resource by the
/// generic variable, one naming no resource at all, one naming the sender's own kind of resource,
/// and the EKS list, which names the cluster the records came from.
const RESOURCE_ID_SUFFIX_PATH_FIELDS: &[&str] =
    &["accountid", "region", "resource_id", "yyyy", "MM", "dd", "HH"];
const ACCOUNT_SUFFIX_PATH_FIELDS: &[&str] = &["accountid", "region", "yyyy", "MM", "dd", "HH"];
const WORKLOAD_IDENTITY_SUFFIX_PATH_FIELDS: &[&str] = &[
    "accountid",
    "region",
    "workload_identity_id",
    "yyyy",
    "MM",
    "dd",
    "HH",
];
const EKS_SUFFIX_PATH_FIELDS: &[&str] = &[
    "accountid",
    "cluster_id",
    "region",
    "yyyy",
    "MM",
    "dd",
    "HH",
];
const EVENT_BUS_SUFFIX_PATH_FIELDS: &[&str] = &[
    "accountid",
    "event_bus_name",
    "region",
    "yyyy",
    "MM",
    "dd",
    "HH",
];
const SUBSCRIBER_SUFFIX_PATH_FIELDS: &[&str] = &[
    "accountid",
    "subscriber_name",
    "region",
    "yyyy",
    "MM",
    "dd",
    "HH",
];

/// The default object layouts the senders below publish: the hour partition of a sender that
/// partitions by time alone, and the day partition of one that partitions by the day.
const HOURLY_SUFFIX_PATH: &str = "{region}/{yyyy}/{MM}/{dd}/{HH}/";
const DAILY_SUFFIX_PATH: &str = "{region}/{yyyy}/{MM}/{dd}/";

/// One published row: the case it stands for, the (service, resource type, log type) it keys,
/// that sender's record with its mandatory flags, the default record field list, the
/// suffix-path variables it offers, the default suffix path, the renderings its OBJECT template
/// publishes and the S3 Tables datasource the log type binds to.
struct Row {
    label: &'static str,
    service: &'static str,
    resource_type: &'static str,
    log_type: &'static str,
    fields: &'static [(&'static str, bool)],
    record_fields: &'static [&'static str],
    suffix_path_fields: &'static [&'static str],
    suffix_path: &'static str,
    object_formats: &'static [&'static str],
    datasource: Option<(&'static str, &'static str)>,
}

/// The record a DevOps Agent log source sends: the ARN of the resource and the instant of the
/// event are the attribution a delivery may not drop, and the dimensions an event only sometimes
/// carries are allowed around them.
const AIDEVOPS_FIELDS: &[(&str, bool)] = &[
    ("timestamp", false),
    ("resource_arn", true),
    ("resource_id", false),
    ("event_timestamp", true),
    ("optional_account_id", false),
    ("optional_agent_space_id", false),
    ("optional_level", false),
    ("optional_association_id", false),
    ("optional_status", false),
    ("optional_webhook_id", false),
    ("optional_mcp_endpoint_url", false),
    ("optional_service_type", false),
    ("optional_service_endpoint_url", false),
    ("optional_service_id", false),
    ("optional_request_id", false),
    ("optional_operation", false),
    ("optional_task_type", false),
    ("optional_task_id", false),
    ("optional_reference", false),
    ("optional_error_type", false),
    ("optional_error_message", false),
    ("optional_details", false),
];

/// That record less the two fields allowed without being delivered when a delivery names none:
/// the record's own ingestion timestamp and the bare id of the resource its ARN already names.
const AIDEVOPS_RECORD_FIELDS: &[&str] = &[
    "resource_arn",
    "event_timestamp",
    "optional_account_id",
    "optional_agent_space_id",
    "optional_level",
    "optional_association_id",
    "optional_status",
    "optional_webhook_id",
    "optional_mcp_endpoint_url",
    "optional_service_type",
    "optional_service_endpoint_url",
    "optional_service_id",
    "optional_request_id",
    "optional_operation",
    "optional_task_type",
    "optional_task_id",
    "optional_reference",
    "optional_error_type",
    "optional_error_message",
    "optional_details",
];

/// The record of an EKS CLUSTER: the controller and reconciliation dimensions a cluster
/// controller logs under.
const EKS_FIELDS: &[(&str, bool)] = &[
    ("resource_arn", true),
    ("event_timestamp", true),
    ("level", false),
    ("stream", false),
    ("message", false),
    ("err", false),
    ("error", false),
    ("controller", false),
    ("controllerGroup", false),
    ("controllerKind", false),
    ("reconcileID", false),
    ("worker-count", false),
    ("attempt", false),
    ("delay", false),
    ("totalItems", false),
];

const EKS_RECORD_FIELDS: &[&str] = &[
    "resource_arn",
    "event_timestamp",
    "level",
    "stream",
    "message",
    "err",
    "error",
    "controller",
    "controllerGroup",
    "controllerKind",
    "reconcileID",
    "worker-count",
    "attempt",
    "delay",
    "totalItems",
];

/// The record of an EKS CAPABILITY: the capability's own structured line, which is not the
/// cluster controller's reconciliation dimensions.
const EKS_CAPABILITY_FIELDS: &[(&str, bool)] = &[
    ("resource_arn", true),
    ("event_timestamp", true),
    ("stream", false),
    ("level", false),
    ("message", false),
    ("error", false),
    ("version", false),
    ("component", false),
    ("duration", false),
];

const EKS_CAPABILITY_RECORD_FIELDS: &[&str] = &[
    "resource_arn",
    "event_timestamp",
    "stream",
    "level",
    "message",
    "error",
    "version",
    "component",
    "duration",
];

const ROWS: &[Row] = &[
    // One log type vended from two kinds of resource: both rows carry the sender's own record.
    Row {
        label: "the kind of resource a sender vends from today",
        service: "aidevops",
        resource_type: "subscription",
        log_type: "APPLICATION_LOGS",
        fields: AIDEVOPS_FIELDS,
        record_fields: AIDEVOPS_RECORD_FIELDS,
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    Row {
        label: "the other kind of resource the same sender vends from",
        service: "aidevops",
        resource_type: "agent-space",
        log_type: "APPLICATION_LOGS",
        fields: AIDEVOPS_FIELDS,
        record_fields: AIDEVOPS_RECORD_FIELDS,
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // A record one of whose fields is a nested document: the structured rendering is the only one
    // that says anything about it.
    Row {
        label: "a record carrying a nested document",
        service: "ecs",
        resource_type: "cluster",
        log_type: "ACTION_LOGS",
        fields: &[
            ("timestamp", false),
            ("resourceArn", true),
            ("actionSourceId", true),
            ("logLevel", true),
            ("eventTimestamp", true),
            ("detail", true),
        ],
        record_fields: &[
            "resourceArn",
            "actionSourceId",
            "logLevel",
            "eventTimestamp",
            "detail",
        ],
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &STRUCTURED_FORMATS,
        datasource: None,
    },
    // The record of an ALIAS: it names the alias and the agent behind it, and the bare
    // identifiers of both are allowed without being delivered, as the ARNs beside them name
    // them already.
    Row {
        label: "the record of an alias rather than a generic envelope",
        service: "bedrock",
        resource_type: "agent-alias",
        log_type: "APPLICATION_LOGS",
        fields: &[
            ("timestamp", false),
            ("agent_alias_arn", false),
            ("resource_id", false),
            ("event_timestamp", false),
            ("event_version", false),
            ("operation", false),
            ("event_type", false),
            ("workflow", false),
            ("level", false),
            ("event", false),
            ("agent_id", false),
            ("agent_alias_id", false),
            ("agent_arn", false),
        ],
        record_fields: &[
            "agent_alias_arn",
            "event_timestamp",
            "event_version",
            "operation",
            "event_type",
            "workflow",
            "level",
            "event",
            "agent_arn",
        ],
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // The OTHER log type of that same kind of resource is a different record: one event
    // document, every field of it mandatory beside the bare resource id.
    Row {
        label: "the other log type of the same kind of resource",
        service: "bedrock",
        resource_type: "agent-alias",
        log_type: "EVENT_LOGS",
        fields: &[
            ("timestamp", true),
            ("resource_id", false),
            ("resourceId", true),
            ("traceId", true),
            ("spanId", true),
            ("sessionId", true),
            ("requestId", true),
            ("operation", true),
            ("attributes", true),
            ("body", true),
            ("eventType", true),
            ("eventVersion", true),
            ("eventName", true),
            ("level", true),
        ],
        record_fields: &[
            "timestamp",
            "resourceId",
            "traceId",
            "spanId",
            "sessionId",
            "requestId",
            "operation",
            "attributes",
            "body",
            "eventType",
            "eventVersion",
            "eventName",
            "level",
        ],
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // An OpenTelemetry record envelope: only the ARN of the sending resource and the instant of
    // the event are mandatory, because every other field is one a particular call has to report.
    Row {
        label: "an OpenTelemetry record with the request it answered",
        service: "bedrock-agentcore",
        resource_type: "workload-identity",
        log_type: "APPLICATION_LOGS",
        fields: &[
            ("timestamp", false),
            ("resource_arn", true),
            ("resource_id", false),
            ("event_timestamp", true),
            ("request_id", false),
            ("operation_name", false),
            ("operation_type", false),
            ("start_time", false),
            ("end_time", false),
            ("duration_ms", false),
            ("account_id", false),
            ("request", false),
            ("response", false),
            ("trace_id", false),
            ("span_id", false),
            ("resource", false),
            ("attributes", false),
            ("timeUnixNano", false),
            ("severityNumber", false),
            ("severityText", false),
            ("body", false),
            ("traceId", false),
            ("spanId", false),
        ],
        record_fields: &[
            "resource_arn",
            "event_timestamp",
            "request_id",
            "operation_name",
            "operation_type",
            "start_time",
            "end_time",
            "duration_ms",
            "account_id",
            "request",
            "response",
            "trace_id",
            "span_id",
            "resource",
            "attributes",
            "timeUnixNano",
            "severityNumber",
            "severityText",
            "body",
            "traceId",
            "spanId",
        ],
        suffix_path_fields: WORKLOAD_IDENTITY_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // A sender that OFFERS the generic resource variable and partitions by time alone: the
    // variable a caller may write into a suffix path of its own is not part of the default.
    Row {
        label: "a sender that offers a resource variable its default does not write",
        service: "ec2",
        resource_type: "route-server-peer",
        log_type: "EVENT_LOGS",
        fields: &[
            ("timestamp", false),
            ("resource_arn", true),
            ("resource_id", false),
            ("event_timestamp", true),
            ("type", true),
            ("status", false),
            ("message", false),
        ],
        record_fields: &["resource_arn", "event_timestamp", "type", "status", "message"],
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // A log type sent by a CAPABILITY of a resource, published under that capability's own
    // resource type.
    Row {
        label: "a capability of a resource, not the resource itself",
        service: "eks",
        resource_type: "argocd",
        log_type: "EKS_CAPABILITY_ARGOCD_COMMITSERVER_LOGS",
        fields: EKS_CAPABILITY_FIELDS,
        record_fields: EKS_CAPABILITY_RECORD_FIELDS,
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    Row {
        label: "another capability of the same resource",
        service: "eks",
        resource_type: "kro",
        log_type: "EKS_CAPABILITY_KRO_LOGS",
        fields: EKS_CAPABILITY_FIELDS,
        record_fields: EKS_CAPABILITY_RECORD_FIELDS,
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // The resource itself still publishes its own log types.
    Row {
        label: "the resource whose capabilities those are",
        service: "eks",
        resource_type: "cluster",
        log_type: "AUTO_MODE_LOAD_BALANCING_LOGS",
        fields: EKS_FIELDS,
        record_fields: EKS_RECORD_FIELDS,
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // A record that NAMES the resource it came from: each kind of resource names its own.
    Row {
        label: "a record naming the kind of resource it came from",
        service: "events",
        resource_type: "event-bus",
        log_type: "ERROR_LOGS",
        fields: &[
            ("timestamp", false),
            ("resource_arn", false),
            ("message_timestamp_ms", false),
            ("event_bus_name", false),
            ("request_id", false),
            ("event_id", false),
            ("invocation_id", false),
            ("message_type", false),
            ("log_level", false),
            ("details", false),
            ("error", false),
        ],
        record_fields: &[
            "resource_arn",
            "message_timestamp_ms",
            "event_bus_name",
            "request_id",
            "event_id",
            "invocation_id",
            "message_type",
            "log_level",
            "details",
            "error",
        ],
        suffix_path_fields: EVENT_BUS_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    Row {
        label: "the other kind of resource naming itself",
        service: "events",
        resource_type: "subscriber",
        log_type: "ERROR_LOGS",
        fields: &[
            ("timestamp", false),
            ("resource_arn", false),
            ("message_timestamp_ms", false),
            ("subscriber_name", false),
            ("request_id", false),
            ("event_id", false),
            ("invocation_id", false),
            ("message_type", false),
            ("log_level", false),
            ("details", false),
            ("error", false),
        ],
        record_fields: &[
            "resource_arn",
            "message_timestamp_ms",
            "subscriber_name",
            "request_id",
            "event_id",
            "invocation_id",
            "message_type",
            "log_level",
            "details",
            "error",
        ],
        suffix_path_fields: SUBSCRIBER_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // A service-specific event family: the instant of the event and the account it happened in
    // are what the document is identified by, and the rest of it is carried when the event has
    // it.
    Row {
        label: "a service-specific event family",
        service: "mediatailor",
        resource_type: "playbackConfiguration",
        log_type: "AD_DECISION_SERVER_LOGS",
        fields: &[
            ("timestamp", false),
            ("originId", false),
            ("eventTimestamp", true),
            ("awsAccountId", true),
            ("customerId", false),
            ("eventType", false),
            ("sessionType", false),
            ("requestId", false),
            ("eventDescription", false),
            ("sessionId", false),
            ("vodVastResponseTimeOffset", false),
            ("adsRequestUrl", false),
            ("adMarkers", false),
            ("segmentationUpid", false),
            ("segmentationTypeId", false),
            ("originalTargetUrl", false),
            ("updatedTargetUrl", false),
            ("rawAdsRequest", false),
            ("rawAdsRequestIndex", false),
            ("rawAdsResponse", false),
            ("rawAdsResponseIndex", false),
            ("avail", false),
            ("vastResponse", false),
            ("vastAd", false),
            ("vodCreativeOffsets", false),
            ("requestHeaders", false),
            ("beaconInfo", false),
            ("adBreakCorrelationId", false),
            ("prefetchScheduleName", false),
            ("eventId", false),
            ("functionId", false),
            ("executionTimeMs", false),
            ("functionType", false),
            ("status", false),
            ("errorType", false),
            ("error", false),
            ("additionalInfo", false),
            ("cause", false),
        ],
        record_fields: &[
            "originId",
            "eventTimestamp",
            "awsAccountId",
            "customerId",
            "eventType",
            "sessionType",
            "requestId",
            "eventDescription",
            "sessionId",
            "vodVastResponseTimeOffset",
            "adsRequestUrl",
            "adMarkers",
            "segmentationUpid",
            "segmentationTypeId",
            "originalTargetUrl",
            "updatedTargetUrl",
            "rawAdsRequest",
            "rawAdsRequestIndex",
            "rawAdsResponse",
            "rawAdsResponseIndex",
            "avail",
            "vastResponse",
            "vastAd",
            "vodCreativeOffsets",
            "requestHeaders",
            "beaconInfo",
            "adBreakCorrelationId",
            "prefetchScheduleName",
            "eventId",
            "functionId",
            "executionTimeMs",
            "functionType",
            "status",
            "errorType",
            "error",
            "additionalInfo",
            "cause",
        ],
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        suffix_path: HOURLY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: None,
    },
    // A fixed-shape line bound to an S3 Tables datasource, whose sender partitions its delivered
    // objects by the DAY.
    Row {
        label: "a fixed-shape line bound to an S3 Tables datasource",
        service: "elasticloadbalancing",
        resource_type: "loadbalancer",
        log_type: "ALB_CONNECTION_LOGS",
        fields: &[
            ("time", true),
            ("client_ip", true),
            ("client_port", true),
            ("listener_port", true),
            ("tls_protocol", true),
            ("tls_cipher", true),
            ("tls_handshake_latency", true),
            ("leaf_client_cert_subject", true),
            ("leaf_client_cert_validity", true),
            ("leaf_client_cert_serial_number", true),
            ("tls_verify_status", true),
            ("conn_trace_id", true),
            ("tls_keyexchange", true),
            ("elb", true),
            ("ip_address", true),
        ],
        record_fields: &[
            "time",
            "client_ip",
            "client_port",
            "listener_port",
            "tls_protocol",
            "tls_cipher",
            "tls_handshake_latency",
            "leaf_client_cert_subject",
            "leaf_client_cert_validity",
            "leaf_client_cert_serial_number",
            "tls_verify_status",
            "conn_trace_id",
            "tls_keyexchange",
            "elb",
            "ip_address",
        ],
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        suffix_path: DAILY_SUFFIX_PATH,
        object_formats: &OBJECT_FORMATS,
        datasource: Some(("aws_alb", "connection")),
    },
];

/// Every template one filter selects, walked page by page.
async fn walk(logs: &Logs, filter: &Value) -> Vec<Value> {
    let mut templates: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut body = filter.clone();
        body["limit"] = json!(MAX_LIMIT);
        if let Some(token) = &token {
            body["nextToken"] = json!(token);
        }
        let response = logs.ok(DESCRIBE, &body).await;
        templates.extend(
            response
                .get("configurationTemplates")
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case {body}: the response carries configurationTemplates, got {response}")
                })
                .clone(),
        );
        match response.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    templates
}

/// A string member of a reported template.
fn member(template: &Value, name: &str) -> String {
    template
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a reported template carries {name}, got {template}"))
        .to_string()
}

/// A list-of-strings member of a reported template, or `None` when it carries none.
fn strings(template: &Value, name: &str) -> Option<Vec<String>> {
    template.get(name).map(|value| {
        value
            .as_array()
            .unwrap_or_else(|| panic!("{name} holds a list, got {value}"))
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .unwrap_or_else(|| panic!("{name} holds strings, got {entry}"))
                    .to_string()
            })
            .collect()
    })
}

/// The `allowedFields` of a reported template, as (name, mandatory) pairs.
fn allowed_fields(template: &Value, case: &str) -> Vec<(String, bool)> {
    template
        .get("allowedFields")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: a template carries allowedFields, got {template}"))
        .iter()
        .map(|field| {
            (
                member(field, "name"),
                field
                    .get("mandatory")
                    .and_then(Value::as_bool)
                    .unwrap_or_else(|| {
                        panic!("case {case}: an allowed field says whether it is mandatory, got {field}")
                    }),
            )
        })
        .collect()
}

/// Each published row carries its SENDER'S record, suffix-path variables, default object layout
/// and S3 Tables datasource — the same record at every destination type that sender delivers to,
/// because the record is a fact about the sender and the packaging about the destination.
#[tokio::test]
async fn each_published_row_carries_its_senders_own_data() {
    let logs = Logs::new();

    for row in ROWS {
        let slice = walk(
            &logs,
            &json!({
                "service": row.service,
                "resourceTypes": [row.resource_type],
                "logTypes": [row.log_type],
            }),
        )
        .await;
        let case = format!(
            "{}: {}|{}|{}",
            row.label, row.service, row.log_type, row.resource_type
        );
        let destinations: Vec<String> = slice
            .iter()
            .map(|template| member(template, "deliveryDestinationType"))
            .collect();
        let expected_destinations: Vec<String> = DESTINATION_TYPE_ORDER
            .iter()
            .map(|destination_type| (*destination_type).to_string())
            .collect();
        assert_eq!(
            destinations, expected_destinations,
            "case {case}: expected one template per destination type {expected_destinations:?}, \
             got {destinations:?}"
        );

        let expected_fields: Vec<(String, bool)> = row
            .fields
            .iter()
            .map(|(name, mandatory)| ((*name).to_string(), *mandatory))
            .collect();
        let expected_record_fields: Vec<String> = row
            .record_fields
            .iter()
            .map(|name| (*name).to_string())
            .collect();

        for template in &slice {
            let destination_type = member(template, "deliveryDestinationType");
            let case = format!("{case}|{destination_type}");
            let reported = allowed_fields(template, &case);
            assert_eq!(
                reported, expected_fields,
                "case {case}: expected the allowed fields {expected_fields:?}, got {reported:?}"
            );
            let defaults = template
                .get("defaultDeliveryConfigValues")
                .unwrap_or_else(|| {
                    panic!("case {case}: a template carries defaultDeliveryConfigValues, got {template}")
                });
            let record_fields = strings(defaults, "recordFields").unwrap_or_else(|| {
                panic!("case {case}: a template carries default recordFields, got {template}")
            });
            assert_eq!(
                record_fields, expected_record_fields,
                "case {case}: expected the default record fields {expected_record_fields:?}, got {record_fields:?}"
            );

            // The renderings: the ones the destination can store, narrowed by what the record
            // has to say in them.
            let narrowed = row.object_formats == STRUCTURED_FORMATS;
            let expected_formats: Vec<String> = if narrowed {
                STRUCTURED_FORMATS.iter().map(|f| (*f).to_string()).collect()
            } else if destination_type == DESTINATION_TYPE_ORDER[0] {
                row.object_formats.iter().map(|f| (*f).to_string()).collect()
            } else if destination_type == DESTINATION_TYPE_ORDER[2] {
                STREAM_FORMATS.iter().map(|f| (*f).to_string()).collect()
            } else {
                RECORD_FORMATS.iter().map(|f| (*f).to_string()).collect()
            };
            let formats = strings(template, "allowedOutputFormats").unwrap_or_else(|| {
                panic!("case {case}: a template carries allowedOutputFormats, got {template}")
            });
            assert_eq!(
                formats, expected_formats,
                "case {case}: expected the renderings {expected_formats:?}, got {formats:?}"
            );

            // The delimiters and the default delimiter: published wherever the destination
            // receives a RECORD — a delimiter belongs to the delivery configuration such a
            // destination accepts rather than to any one rendering of the record.
            let delimiters = strings(template, "allowedFieldDelimiters");
            let expected_delimiters: Option<Vec<String>> = Some(
                FIELD_DELIMITERS
                    .iter()
                    .map(|delimiter| (*delimiter).to_string())
                    .collect(),
            );
            assert_eq!(
                delimiters, expected_delimiters,
                "case {case}: expected the delimiters {expected_delimiters:?}, got {delimiters:?}"
            );
            let default_delimiter = defaults
                .get("fieldDelimiter")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            assert_eq!(
                default_delimiter.as_deref(),
                Some(DEFAULT_FIELD_DELIMITER),
                "case {case}: expected the default delimiter {DEFAULT_FIELD_DELIMITER:?} wherever \
                 the destination receives a record, got {default_delimiter:?}"
            );

            // The object layout: the variables this sender offers and the default it partitions
            // by, published exactly for the destination that writes objects.
            let suffix_fields = strings(template, "allowedSuffixPathFields");
            let s3 = defaults.get("s3DeliveryConfiguration");
            if destination_type == DESTINATION_TYPE_ORDER[0] {
                let expected_suffix_fields: Vec<String> = row
                    .suffix_path_fields
                    .iter()
                    .map(|field| (*field).to_string())
                    .collect();
                assert_eq!(
                    suffix_fields.as_deref(),
                    Some(expected_suffix_fields.as_slice()),
                    "case {case}: expected the suffix path variables {expected_suffix_fields:?}, got {suffix_fields:?}"
                );
                let suffix_path = s3
                    .and_then(|s3| s3.get("suffixPath"))
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case}: an object template carries a default suffixPath, got {template}")
                    });
                assert_eq!(
                    suffix_path, row.suffix_path,
                    "case {case}: expected the default suffix path {:?}, got {suffix_path:?}",
                    row.suffix_path
                );
            } else {
                assert_eq!(
                    suffix_fields, None,
                    "case {case}: suffix path variables are published only where a delivery writes objects, got {suffix_fields:?}"
                );
                assert_eq!(
                    s3, None,
                    "case {case}: an object layout is published only where a delivery writes objects, got {s3:?}"
                );
            }

            // The S3 Tables datasource is a fact about the LOG TYPE, so it is reported at every
            // destination type the log type is delivered to, or at none.
            let reported_datasource = template.get("s3TablesIntegration").map(|integration| {
                (
                    member(integration, "datasourceName"),
                    member(integration, "datasourceType"),
                )
            });
            let expected_datasource = row
                .datasource
                .map(|(name, kind)| (name.to_string(), kind.to_string()));
            assert_eq!(
                reported_datasource, expected_datasource,
                "case {case}: expected the S3 Tables datasource {expected_datasource:?}, got {reported_datasource:?}"
            );
        }
    }
}

/// A default suffix path writes only variables the same template OFFERS, and only the ones that
/// sender's own default partitions by: a variable offered for a caller to partition by is not one
/// the published default writes. Checked over the WHOLE catalogue, and then on the senders whose
/// default does name their own kind of resource.
#[tokio::test]
async fn a_default_suffix_path_writes_only_the_variables_its_sender_partitions_by() {
    let logs = Logs::new();

    // (service, log type, resource type, the default suffix path): senders whose default names
    // their OWN kind of resource — the app, the stage, the distribution and the customization —
    // beside the ones that partition by time alone and by the day.
    let named_resource_defaults: [(&str, &str, &str, &str); 6] = [
        (
            "amplify",
            "ACCESS_LOGS",
            "app",
            "{region}/{app_id}/{yyyy}/{MM}/{dd}/{HH}/",
        ),
        ("apigateway", "EXECUTION_LOGS", "stages", "{region}/{api_id}/{stage}/"),
        (
            "cloudfront",
            "ACCESS_LOGS",
            "distribution",
            "{region}/{distribution_id}/{yyyy}/{MM}/{dd}/{HH}/",
        ),
        (
            "codewhisperer",
            "EVENT_LOGS",
            "customization",
            "{region}/{customization_id}/{yyyy}/{MM}/{dd}/{HH}/",
        ),
        (
            "ec2",
            "EVENT_LOGS",
            "route-server-peer",
            "{region}/{yyyy}/{MM}/{dd}/{HH}/",
        ),
        (
            "elasticloadbalancing",
            "ALB_CONNECTION_LOGS",
            "loadbalancer",
            "{region}/{yyyy}/{MM}/{dd}/",
        ),
    ];

    for (service, log_type, resource_type, expected) in named_resource_defaults {
        let slice = walk(
            &logs,
            &json!({
                "service": service,
                "resourceTypes": [resource_type],
                "logTypes": [log_type],
                "deliveryDestinationTypes": [DESTINATION_TYPE_ORDER[0]],
            }),
        )
        .await;
        let case = format!("{service}|{log_type}|{resource_type}");
        assert_eq!(
            slice.len(),
            1,
            "case {case}: one object template is published for this log source, got {}",
            slice.len()
        );
        let suffix_path = slice[0]
            .get("defaultDeliveryConfigValues")
            .and_then(|defaults| defaults.get("s3DeliveryConfiguration"))
            .and_then(|s3| s3.get("suffixPath"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case}: an object template carries a default suffixPath, got {:?}", slice[0])
            });
        assert_eq!(
            suffix_path, expected,
            "case {case}: expected the default suffix path {expected:?}, got {suffix_path:?}"
        );
    }

    // The invariant over the whole catalogue: every variable a default suffix path writes is one
    // the same template offers.
    let objects = walk(
        &logs,
        &json!({"deliveryDestinationTypes": [DESTINATION_TYPE_ORDER[0]]}),
    )
    .await;
    assert!(
        !objects.is_empty(),
        "the catalogue publishes object templates, got none"
    );
    for template in &objects {
        let case = [
            member(template, "service"),
            member(template, "logType"),
            member(template, "resourceType"),
        ]
        .join("|");
        let offered = strings(template, "allowedSuffixPathFields").unwrap_or_else(|| {
            panic!("case {case}: an object template carries allowedSuffixPathFields, got {template}")
        });
        let suffix_path = template
            .get("defaultDeliveryConfigValues")
            .and_then(|defaults| defaults.get("s3DeliveryConfiguration"))
            .and_then(|s3| s3.get("suffixPath"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case}: an object template carries a default suffixPath, got {template}")
            });
        for written in suffix_path
            .split('{')
            .skip(1)
            .filter_map(|segment| segment.split('}').next())
        {
            assert!(
                offered.iter().any(|field| field == written),
                "case {case}: the default suffix path writes {written:?}, which the template does \
                 not offer among {offered:?}"
            );
        }
    }
}
