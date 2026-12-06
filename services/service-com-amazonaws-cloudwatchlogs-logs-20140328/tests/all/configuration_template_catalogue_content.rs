// SPDX-License-Identifier: CC0-1.0

//! What ONE published configuration template says — the content
//! `DescribeConfigurationTemplates` reports for a given (service, log type, resource type,
//! delivery destination type), as against `configuration_templates.rs`, which is about the
//! enumeration, the filters and the paging around it.
//!
//! The rules under test:
//!
//! * the delimiters a caller may choose between, and the delimiter a delivery that names none is
//!   given, are published for EVERY template whose destination receives a RECORD — a delimiter is
//!   part of the delivery configuration such a destination accepts rather than of any one
//!   rendering of the record, so a log type on offer in a single rendering publishes the same set
//!   as one on offer in all of them;
//! * a log type a sender vends AS TRACES publishes a template for the X-Ray trace destination
//!   too, and what THAT delivery carries is the trace itself — no rendering of a record is on
//!   offer for it, and no delimiter applies;
//! * the record of a log type is the SENDER'S own: the fields it publishes, in the order a
//!   caller restates them in, with the ones a delivery may not drop marked mandatory, and the
//!   ones that are allowed without being delivered when a delivery names none left out of the
//!   default record field list.
//!
//! Every row of the table is one template read off the wire and compared WHOLE, so a member that
//! the catalogue stops publishing, or publishes differently, fails here. The rows span the class
//! the rules generalise over: a record of named fields and a record carrying a nested document, a
//! sender whose every field is optional and one whose every field is mandatory, each kind of
//! destination (the bucket that writes objects, the log group, the stream, the trace
//! destination), a sender that vends traces beside its records and one that vends traces alone,
//! and a log type that publishes an S3 Tables datasource.
//!
//! The content of the catalogue is published by each sending service (recorded AWS behaviour:
//! the model enumerates no template's contents), so each row names the sender it came from.

use serde_json::{json, Value};

use crate::harness::Logs;

/// The operation under test.
const DESCRIBE: &str = "DescribeConfigurationTemplates";

/// The largest page the model allows (`DescribeLimit` is `range 1..50`), so a service's whole
/// slice is read in as few calls as possible.
const MAX_LIMIT: usize = 50;

/// The `OutputFormat`s a delivery can be written in, by what RECEIVES it: a destination that
/// writes objects takes the per-record renderings and the two file layouts, a log group takes
/// the per-record renderings, a stream takes those plus the record as the sender sent it, and
/// the trace destination takes none, because it receives the trace rather than a rendering of a
/// record.
const OBJECT_FORMATS: [&str; 4] = ["plain", "json", "w3c", "parquet"];
const LOG_GROUP_FORMATS: [&str; 2] = ["plain", "json"];
const STREAM_FORMATS: [&str; 3] = ["plain", "json", "raw"];

/// The delimiters a caller may choose between, and the one a delivery that names none is given.
const DELIMITERS: [&str; 3] = ["\t", " ", ","];
const DEFAULT_DELIMITER: &str = "";

/// The S3 object layouts the senders below publish: partitioned by the hour, and by the day.
const HOURLY_SUFFIX_PATH: &str = "{region}/{yyyy}/{MM}/{dd}/{HH}/";
const DAILY_SUFFIX_PATH: &str = "{region}/{yyyy}/{MM}/{dd}/";

/// The suffix path variable lists the senders below publish.
const ACCOUNT_SUFFIX_PATH_FIELDS: [&str; 6] = ["accountid", "region", "yyyy", "MM", "dd", "HH"];
const RESOURCE_ID_SUFFIX_PATH_FIELDS: [&str; 7] =
    ["accountid", "region", "resource_id", "yyyy", "MM", "dd", "HH"];

/// The IAM action a template names, without the service prefix it carries.
const DELIVERY_ACTION: &str = "AllowVendedLogDeliveryForResource";

/// The record a delivery to the X-Ray trace destination carries: the trace, which it may not
/// drop, around the two fields the trace is attributed by — neither of them delivered when the
/// delivery names no record fields.
const TRACE_FIELDS: [(&str, bool); 3] = [
    ("timestamp", false),
    ("resourceArn", false),
    ("trace", true),
];
const TRACE_RECORD_FIELDS: [&str; 1] = ["trace"];

/// One template the catalogue publishes, as a client reads it: the four values that identify it,
/// and every member it carries.
struct Row {
    /// The sender whose published content this row states, for the failure message.
    sender: &'static str,
    service: &'static str,
    log_type: &'static str,
    resource_type: &'static str,
    destination_type: &'static str,
    /// `allowedFields`: every field a caller may name, in order, each with whether a delivery
    /// MUST carry it.
    fields: &'static [(&'static str, bool)],
    /// The allowed fields a delivery that names none does NOT carry, so
    /// `defaultDeliveryConfigValues.recordFields` is the rest of them in the same order.
    not_delivered_by_default: &'static [&'static str],
    /// `allowedOutputFormats`.
    formats: &'static [&'static str],
    /// `allowedSuffixPathFields` and the default `suffixPath`, for a template whose delivery
    /// writes objects; `None` for one whose destination writes none.
    suffix: Option<(&'static [&'static str], &'static str)>,
    /// `s3TablesIntegration`, for a log type AWS publishes an S3 Tables datasource for.
    s3_tables: Option<(&'static str, &'static str)>,
}

impl Row {
    /// `service|logType|resourceType|deliveryDestinationType`, as the catalogue identifies one
    /// template.
    fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.service, self.log_type, self.resource_type, self.destination_type
        )
    }

    /// The whole template this row says the operation reports.
    fn expected(&self) -> Value {
        let mut template = json!({
            "service": self.service,
            "logType": self.log_type,
            "resourceType": self.resource_type,
            "deliveryDestinationType": self.destination_type,
            "allowedOutputFormats": self.formats,
            "allowedActionForAllowVendedLogsDeliveryForResource":
                format!("{}:{DELIVERY_ACTION}", self.service),
            "allowedFields": self
                .fields
                .iter()
                .map(|(name, mandatory)| json!({"name": name, "mandatory": mandatory}))
                .collect::<Vec<Value>>(),
        });
        let record_fields: Vec<&str> = self
            .fields
            .iter()
            .filter(|(name, mandatory)| {
                *mandatory || !self.not_delivered_by_default.contains(name)
            })
            .map(|(name, _mandatory)| *name)
            .collect();
        let mut defaults = json!({"recordFields": record_fields});
        // A delimiter applies wherever the destination receives a record of fields, and the
        // trace destination is the one that does not.
        if self.destination_type != "XRAY" {
            defaults["fieldDelimiter"] = json!(DEFAULT_DELIMITER);
            template["allowedFieldDelimiters"] = json!(DELIMITERS);
        }
        if let Some((suffix_path_fields, suffix_path)) = self.suffix {
            defaults["s3DeliveryConfiguration"] = json!({
                "suffixPath": suffix_path,
                "enableHiveCompatiblePath": false,
            });
            template["allowedSuffixPathFields"] = json!(suffix_path_fields);
        }
        if let Some((datasource_name, datasource_type)) = self.s3_tables {
            template["s3TablesIntegration"] = json!({
                "datasourceName": datasource_name,
                "datasourceType": datasource_type,
            });
        }
        template["defaultDeliveryConfigValues"] = defaults;
        template
    }
}

/// The record of a DevOps Agent log source: the resource the record came from and the instant of
/// the event, which a delivery of these logs may not drop, and the sender's own family of
/// dimensions, each carried only when the event has it.
const AIDEVOPS_FIELDS: [(&str, bool); 22] = [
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

/// The record of an AutoLoop subscription's logs: every field optional, the logged line
/// included.
const AUTOLOOP_FIELDS: [(&str, bool); 9] = [
    ("timestamp", false),
    ("resource_arn", false),
    ("event_timestamp", false),
    ("log_timestamp", false),
    ("transformer_arn", false),
    ("object_identifier", false),
    ("event_identifier", false),
    ("trace_identifier", false),
    ("log_message", false),
];

/// The record of an AgentCore resource's logs: the vended-log envelope the resource attributes
/// its records with, the dimensions of the call it answered, and the OpenTelemetry log record it
/// emitted.
const AGENTCORE_FIELDS: [(&str, bool); 23] = [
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
];

/// The record of an ECS cluster's action logs: the action itself is a nested document, so the
/// only rendering on offer is the structured one — and the delimiters are published all the
/// same.
const ECS_ACTION_FIELDS: [(&str, bool); 6] = [
    ("timestamp", false),
    ("resourceArn", true),
    ("actionSourceId", true),
    ("logLevel", true),
    ("eventTimestamp", true),
    ("detail", true),
];

/// The record of an EKS capability's logs: the capability's own structured line, not the cluster
/// controller's reconciliation dimensions.
const EKS_CAPABILITY_FIELDS: [(&str, bool); 9] = [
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

/// The suffix path variables the EKS sender publishes: the account, the cluster the records came
/// from, then the Region and the time partition.
const EKS_SUFFIX_PATH_FIELDS: [&str; 7] =
    ["accountid", "cluster_id", "region", "yyyy", "MM", "dd", "HH"];

/// The record of an Application Load Balancer's connection logs: the connection-log entry
/// format, every column of which a delivery of these logs carries.
const ALB_CONNECTION_FIELDS: [(&str, bool); 15] = [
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
];

/// The record of a WorkMail organization's access-control logs: one access decision. The bare id
/// of the organization is allowed without being delivered when a delivery names no record
/// fields, because the organization ARN beside it already names the organization.
const WORKMAIL_ACCESS_CONTROL_FIELDS: [(&str, bool); 13] = [
    ("timestamp", false),
    ("organization_arn", true),
    ("organization_id", false),
    ("event_timestamp", true),
    ("request_id", true),
    ("user_id", true),
    ("impersonator_id", false),
    ("protocol", true),
    ("source_ip", true),
    ("user_agent", false),
    ("scope", true),
    ("rule_id", false),
    ("access_granted", true),
];

/// The fields a sender that publishes no list of its own leaves out of the default record field
/// list: the record's own ingestion timestamp and the bare id of the sending resource, which the
/// resource ARN beside it already names.
const FIELDS_NOT_DELIVERED_BY_DEFAULT: [&str; 2] = ["timestamp", "resource_id"];

/// The table: one row per published template under test.
fn rows() -> Vec<Row> {
    vec![
        // A sender whose record a delivery may not drop the resource or the event instant of,
        // delivered to a bucket.
        Row {
            sender: "DevOps Agent",
            service: "aidevops",
            log_type: "APPLICATION_LOGS",
            resource_type: "subscription",
            destination_type: "S3",
            fields: &AIDEVOPS_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &OBJECT_FORMATS,
            suffix: Some((&RESOURCE_ID_SUFFIX_PATH_FIELDS, HOURLY_SUFFIX_PATH)),
            s3_tables: None,
        },
        // A sender whose every field is optional, and which names the sending resource by its
        // ARN alone — so it publishes no bare resource id and no suffix path variable for one.
        Row {
            sender: "AutoLoop",
            service: "autoloop",
            log_type: "ERROR_LOGS",
            resource_type: "subscription",
            destination_type: "S3",
            fields: &AUTOLOOP_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &OBJECT_FORMATS,
            suffix: Some((&ACCOUNT_SUFFIX_PATH_FIELDS, HOURLY_SUFFIX_PATH)),
            s3_tables: None,
        },
        // A resource whose logs are vended AS TRACES ALONE: the one template published for it is
        // the trace destination's, and what it carries is the trace.
        Row {
            sender: "Amazon Bedrock",
            service: "bedrock",
            log_type: "TRACES",
            resource_type: "agentic-retrieve-stream",
            destination_type: "XRAY",
            fields: &TRACE_FIELDS,
            not_delivered_by_default: &["timestamp", "resourceArn"],
            formats: &[],
            suffix: None,
            s3_tables: None,
        },
        // A sender that vends traces BESIDE its records: the same log type is published for the
        // destinations that receive records, carrying the sender's own record there.
        Row {
            sender: "Amazon Bedrock AgentCore",
            service: "bedrock-agentcore",
            log_type: "TRACES",
            resource_type: "runtime",
            destination_type: "XRAY",
            fields: &TRACE_FIELDS,
            not_delivered_by_default: &["timestamp", "resourceArn"],
            formats: &[],
            suffix: None,
            s3_tables: None,
        },
        Row {
            sender: "Amazon Bedrock AgentCore",
            service: "bedrock-agentcore",
            log_type: "TRACES",
            resource_type: "runtime",
            destination_type: "FH",
            fields: &AGENTCORE_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &STREAM_FORMATS,
            suffix: None,
            s3_tables: None,
        },
        Row {
            sender: "Amazon Bedrock AgentCore",
            service: "bedrock-agentcore",
            log_type: "APPLICATION_LOGS",
            resource_type: "workload-identity",
            destination_type: "S3",
            fields: &AGENTCORE_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &OBJECT_FORMATS,
            suffix: Some((
                &[
                    "accountid",
                    "region",
                    "workload_identity_id",
                    "yyyy",
                    "MM",
                    "dd",
                    "HH",
                ],
                HOURLY_SUFFIX_PATH,
            )),
            s3_tables: None,
        },
        // A record carrying a NESTED DOCUMENT: on offer in the structured rendering alone, and
        // still publishing the delimiters a caller may choose between.
        Row {
            sender: "Amazon ECS",
            service: "ecs",
            log_type: "ACTION_LOGS",
            resource_type: "cluster",
            destination_type: "S3",
            fields: &ECS_ACTION_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &["json"],
            suffix: Some((&ACCOUNT_SUFFIX_PATH_FIELDS, HOURLY_SUFFIX_PATH)),
            s3_tables: None,
        },
        Row {
            sender: "Amazon ECS",
            service: "ecs",
            log_type: "ACTION_LOGS",
            resource_type: "cluster",
            destination_type: "CWL",
            fields: &ECS_ACTION_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &["json"],
            suffix: None,
            s3_tables: None,
        },
        Row {
            sender: "Amazon ECS",
            service: "ecs",
            log_type: "ACTION_LOGS",
            resource_type: "cluster",
            destination_type: "FH",
            fields: &ECS_ACTION_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &["json"],
            suffix: None,
            s3_tables: None,
        },
        // A capability's logs are the CAPABILITY's own records.
        Row {
            sender: "Amazon EKS",
            service: "eks",
            log_type: "EKS_CAPABILITY_ARGOCD_COMMITSERVER_LOGS",
            resource_type: "argocd",
            destination_type: "S3",
            fields: &EKS_CAPABILITY_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &OBJECT_FORMATS,
            suffix: Some((&EKS_SUFFIX_PATH_FIELDS, HOURLY_SUFFIX_PATH)),
            s3_tables: None,
        },
        Row {
            sender: "Amazon EKS",
            service: "eks",
            log_type: "EKS_CAPABILITY_ACK_LOGS",
            resource_type: "ack",
            destination_type: "CWL",
            fields: &EKS_CAPABILITY_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &LOG_GROUP_FORMATS,
            suffix: None,
            s3_tables: None,
        },
        // A record every field of which is mandatory, with the S3 Tables datasource its sender
        // publishes, partitioned by the DAY.
        Row {
            sender: "Elastic Load Balancing",
            service: "elasticloadbalancing",
            log_type: "ALB_CONNECTION_LOGS",
            resource_type: "loadbalancer",
            destination_type: "S3",
            fields: &ALB_CONNECTION_FIELDS,
            not_delivered_by_default: &FIELDS_NOT_DELIVERED_BY_DEFAULT,
            formats: &OBJECT_FORMATS,
            suffix: Some((&ACCOUNT_SUFFIX_PATH_FIELDS, DAILY_SUFFIX_PATH)),
            s3_tables: Some(("aws_alb", "connection")),
        },
        // Another resource whose logs are vended as traces alone.
        Row {
            sender: "Amazon EventBridge",
            service: "events",
            log_type: "TRACES",
            resource_type: "event-busv2",
            destination_type: "XRAY",
            fields: &TRACE_FIELDS,
            not_delivered_by_default: &["timestamp", "resourceArn"],
            formats: &[],
            suffix: None,
            s3_tables: None,
        },
        // A sender that leaves its OWN name for the sending resource out of the default record
        // field list, delivered to a log group.
        Row {
            sender: "Amazon WorkMail",
            service: "workmail",
            log_type: "ACCESS_CONTROL_LOGS",
            resource_type: "organization",
            destination_type: "CWL",
            fields: &WORKMAIL_ACCESS_CONTROL_FIELDS,
            not_delivered_by_default: &["timestamp", "organization_id"],
            formats: &LOG_GROUP_FORMATS,
            suffix: None,
            s3_tables: None,
        },
        Row {
            sender: "Amazon WorkMail",
            service: "workmail",
            log_type: "ACCESS_CONTROL_LOGS",
            resource_type: "organization",
            destination_type: "S3",
            fields: &WORKMAIL_ACCESS_CONTROL_FIELDS,
            not_delivered_by_default: &["timestamp", "organization_id"],
            formats: &OBJECT_FORMATS,
            suffix: Some((&ACCOUNT_SUFFIX_PATH_FIELDS, HOURLY_SUFFIX_PATH)),
            s3_tables: None,
        },
    ]
}

/// Every template the request's filters select, read page by page the way a client reads them.
async fn slice(logs: &Logs, filter: &Value) -> Vec<Value> {
    let mut templates: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut body = filter.clone();
        body["limit"] = json!(MAX_LIMIT);
        if let Some(token) = &token {
            body["nextToken"] = json!(token);
        }
        let response = logs.ok(DESCRIBE, &body).await;
        let page = response
            .get("configurationTemplates")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {filter}: the response carries configurationTemplates, got {response}"))
            .clone();
        templates.extend(page);
        match response.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    templates
}

/// What identifies one reported template.
fn key_of(template: &Value) -> String {
    let member = |name: &str| {
        template
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    [
        member("service"),
        member("logType"),
        member("resourceType"),
        member("deliveryDestinationType"),
    ]
    .join("|")
}

/// Each published template under test is reported WHOLE as its sender publishes it.
#[tokio::test]
async fn each_published_template_carries_what_its_sender_publishes() {
    let logs = Logs::new();
    for row in rows() {
        let key = row.key();
        let case = format!("{} {key}", row.sender);
        let reported = slice(&logs, &json!({"service": row.service})).await;
        let template = reported
            .iter()
            .find(|template| key_of(template) == key)
            .unwrap_or_else(|| {
                let keys: Vec<String> = reported.iter().map(key_of).collect();
                panic!("case {case}: the catalogue publishes this template, got {keys:?}")
            });
        assert_eq!(
            *template,
            row.expected(),
            "case {case}: expected {}, got {template}",
            row.expected()
        );
    }
}

/// The trace destination is published a template by the log type a sender vends AS TRACES and by
/// no other, and every one of those templates carries the trace itself rather than the sender's
/// record of named fields.
#[tokio::test]
async fn the_trace_destination_is_published_for_the_traces_log_type_alone() {
    let logs = Logs::new();
    let traces = slice(&logs, &json!({"deliveryDestinationTypes": ["XRAY"]})).await;
    assert!(
        !traces.is_empty(),
        "the trace destination is published templates, got none"
    );
    let expected_fields: Vec<Value> = TRACE_FIELDS
        .iter()
        .map(|(name, mandatory)| json!({"name": name, "mandatory": mandatory}))
        .collect();
    for template in &traces {
        let case = key_of(template);
        assert_eq!(
            template.get("logType").and_then(Value::as_str),
            Some("TRACES"),
            "case {case}: only a log type vended as traces is published for the trace destination"
        );
        assert_eq!(
            template.get("allowedFields"),
            Some(&Value::Array(expected_fields.clone())),
            "case {case}: expected the trace record {expected_fields:?}, got {template}"
        );
        assert_eq!(
            template.get("allowedOutputFormats"),
            Some(&json!([])),
            "case {case}: no rendering of a record is on offer for a trace delivery, got {template}"
        );
        assert_eq!(
            template.get("allowedFieldDelimiters"),
            None,
            "case {case}: no field delimiter applies to a trace delivery, got {template}"
        );
        let defaults = template
            .get("defaultDeliveryConfigValues")
            .unwrap_or_else(|| panic!("case {case}: a template carries defaults, got {template}"));
        assert_eq!(
            defaults.get("recordFields"),
            Some(&json!(TRACE_RECORD_FIELDS)),
            "case {case}: expected the default record fields {TRACE_RECORD_FIELDS:?}, got {defaults}"
        );
        assert_eq!(
            defaults.get("fieldDelimiter"),
            None,
            "case {case}: no default delimiter is published for a trace delivery, got {defaults}"
        );
    }

    // Every log type vended as traces publishes one, and it is the only one that does.
    let all = slice(&logs, &json!({})).await;
    let trace_log_types: Vec<String> = all
        .iter()
        .filter(|template| template.get("logType").and_then(Value::as_str) == Some("TRACES"))
        .map(|template| {
            format!(
                "{}|{}",
                template
                    .get("service")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                template
                    .get("resourceType")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            )
        })
        .collect();
    let with_trace_destination: Vec<String> = traces
        .iter()
        .map(|template| {
            format!(
                "{}|{}",
                template
                    .get("service")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                template
                    .get("resourceType")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            )
        })
        .collect();
    for sender in &with_trace_destination {
        assert!(
            trace_log_types.contains(sender),
            "case {sender}: a trace template belongs to a log type vended as traces, got {trace_log_types:?}"
        );
    }
    for sender in &trace_log_types {
        assert!(
            with_trace_destination.contains(sender),
            "case {sender}: a log type vended as traces publishes a trace template, got {with_trace_destination:?}"
        );
    }
}

/// The delimiters a caller may choose between, and the delimiter a delivery that names none is
/// given, are published for every template whose destination receives a RECORD — whatever
/// renderings that record is on offer in.
#[tokio::test]
async fn every_record_delivery_publishes_the_delimiters_whatever_its_renderings() {
    let logs = Logs::new();
    let templates = slice(&logs, &json!({})).await;
    assert!(
        templates.len() > MAX_LIMIT,
        "the whole catalogue is under test, got {} templates",
        templates.len()
    );
    let mut single_rendering = 0_usize;
    for template in &templates {
        let case = key_of(template);
        let receives_records =
            template.get("deliveryDestinationType").and_then(Value::as_str) != Some("XRAY");
        let formats = template
            .get("allowedOutputFormats")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: a template carries allowedOutputFormats, got {template}"));
        if receives_records && formats.len() == 1 {
            single_rendering = single_rendering.saturating_add(1);
        }
        let delimiters = template.get("allowedFieldDelimiters");
        let default_delimiter = template
            .get("defaultDeliveryConfigValues")
            .and_then(|defaults| defaults.get("fieldDelimiter"));
        assert_eq!(
            delimiters,
            receives_records.then(|| json!(DELIMITERS)).as_ref(),
            "case {case}: expected the delimiters {DELIMITERS:?} exactly where the destination \
             receives a record, got {delimiters:?}"
        );
        assert_eq!(
            default_delimiter,
            receives_records
                .then(|| json!(DEFAULT_DELIMITER))
                .as_ref(),
            "case {case}: expected the default delimiter {DEFAULT_DELIMITER:?} exactly where the \
             destination receives a record, got {default_delimiter:?}"
        );
    }
    assert!(
        single_rendering > 0,
        "a log type on offer in ONE rendering is under test, got none of {} templates",
        templates.len()
    );
}
