// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what the published vended-log catalogue REPORTS for a log source:
//! which (service, log type, resource type, delivery destination type) templates exist at all,
//! and whether each allowed field of a template is one a delivery may drop.
//!
//! The rule under test: a configuration template is the SENDING service's published contract,
//! so the catalogue carries one template for every log type each kind of resource a service
//! vends logs from sends, to every kind of destination that sender writes them to, and each
//! template's `allowedFields` are that sender's record — its field names, their order, and the
//! mandatory flag of each — rather than values derived from an assumption about what a record
//! carries. In particular which parts of the vended-log envelope a delivery may not drop is
//! published PER SENDER: one publishes the identifier of the sending resource and the instant of
//! the event as mandatory, another publishes its whole envelope as optional.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.DescribeConfigurationTemplates` through the router that mounts
//! it — so what is asserted here is what a client reads off the wire.
//!
//! The table spans the rule rather than one request: senders that publish their attribution as
//! mandatory and senders that publish it as optional, a log source whose only published log type
//! comes from the `logType` member's own catalogue, a record of all-mandatory document fields
//! beside an allowed field a delivery may drop, a fixed-shape line whose first field is named by
//! the format its sender writes, and log types the issue this suite was written for did not
//! cite (a WorkMail authentication log, an EKS capability log, a second EventBridge log type).

use serde_json::{json, Value};

use crate::harness::Logs;

/// The operation under test.
const DESCRIBE: &str = "DescribeConfigurationTemplates";

/// The largest page the model admits (`DescribeLimit` is `range 1..50`), so one filtered
/// enumeration is read in a single call.
const MAX_LIMIT: usize = 50;

/// The `DeliveryDestinationType`s a record delivery is published for, in the order the model's
/// enum declares them (`smithy_query(query="shape",shape="DeliveryDestinationType")` answers
/// `[S3, CWL, FH, XRAY]`); the trace destination receives spans rather than a record, so the
/// catalogue publishes no template for it.
const RECORD_DESTINATION_TYPES: [&str; 3] = ["S3", "CWL", "FH"];

/// The destination types a kind of resource whose logs are vended AS TRACES ALONE publishes a
/// template for: the X-Ray trace destination, which receives the traces themselves.
const TRACE_DELIVERY_ONLY: [&str; 1] = ["XRAY"];
const OBJECT_DESTINATION_TYPE: &str = "S3";

/// The renderings a delivery that writes objects can be written in, the ones a destination that
/// stores each record as its own item takes, and the ones a destination that FORWARDS a stream
/// of records takes — those plus the record as the sender sent it.
const OBJECT_FORMATS: [&str; 4] = ["plain", "json", "w3c", "parquet"];
const RECORD_FORMATS: [&str; 2] = ["plain", "json"];
const STREAM_FORMATS: [&str; 3] = ["plain", "json", "raw"];
const STREAM_DESTINATION_TYPE: &str = "FH";

/// Every template a filter selects, in the order the operation publishes them.
async fn published(logs: &Logs, filter: &Value) -> Vec<Value> {
    let mut body = filter.clone();
    body["limit"] = json!(MAX_LIMIT);
    let mut templates: Vec<Value> = Vec::new();
    loop {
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
            Some(token) => body["nextToken"] = json!(token),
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

/// What identifies one reported template.
fn key_of(template: &Value) -> String {
    [
        member(template, "service"),
        member(template, "logType"),
        member(template, "resourceType"),
        member(template, "deliveryDestinationType"),
    ]
    .join("|")
}

/// A list-of-strings member of a reported template, or `None` where it carries none.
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

/// The `defaultDeliveryConfigValues.recordFields` of a reported template.
fn default_record_fields(template: &Value, case: &str) -> Vec<String> {
    template
        .get("defaultDeliveryConfigValues")
        .and_then(|values| values.get("recordFields"))
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: a template defaults the record fields, got {template}"))
        .iter()
        .map(|field| {
            field
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a record field is a name, got {field}"))
                .to_string()
        })
        .collect()
}

/// One log source's published record: the (service, log type, resource type) it is keyed by and
/// the allowed fields with the mandatory flag of each, as the SENDER publishes them.
struct Record {
    label: &'static str,
    service: &'static str,
    log_type: &'static str,
    resource_type: &'static str,
    fields: &'static [(&'static str, bool)],
}

/// The published records under test.
///
/// The log types are the ones the `logType` member's own catalogue names for each sender
/// (`smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`): "For Amazon
/// VPC Route Server, the valid value is EVENT_LOGS", "For Amazon WorkMail, the valid values are
/// ACCESS_CONTROL_LOGS, AUTHENTICATION_LOGS, [...]", "For Amazon EKS Capability Logs, the valid
/// values are EKS_CAPABILITY_ACK_LOGS, [...] and EKS_CAPABILITY_KRO_LOGS", "For Amazon
/// EventBridge Event Bus (Custom), the valid values are INFO_LOGS and ERROR_LOGS" and "For
/// Amazon Bedrock Agents, the valid values are APPLICATION_LOGS and EVENT_LOGS". The field names
/// and their flags are each sender's own published record, which this operation is the only
/// place AWS publishes.
const RECORDS: &[Record] = &[
    // A route server peer: the peer ARN and the instant of the event are the attribution this
    // sender cannot deliver a record without, and so is the kind of event; the record's own
    // ingestion timestamp, the peering state and the logged line are allowed around them.
    Record {
        label: "a route server peer's event log",
        service: "ec2",
        log_type: "EVENT_LOGS",
        resource_type: "route-server-peer",
        fields: &[
            ("timestamp", false),
            ("resource_arn", true),
            ("resource_id", false),
            ("event_timestamp", true),
            ("type", true),
            ("status", false),
            ("message", false),
        ],
    },
    // An access decision of a WorkMail organization: the organization ARN and the instant of the
    // event are mandatory, and so are the request, the identity, how it connected and the
    // decision; the bare organization id, the record's own timestamp, the identity acting on
    // another's behalf, the client and the rule that decided are allowed around them.
    Record {
        label: "an organization's access-control log",
        service: "workmail",
        log_type: "ACCESS_CONTROL_LOGS",
        resource_type: "organization",
        fields: &[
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
        ],
    },
    // Another log type of that same sender, which the issue behind this suite did not cite: the
    // attribution it publishes as mandatory is the sender's, so every log type it sends carries
    // it.
    Record {
        label: "another log type of the same sender",
        service: "workmail",
        log_type: "AUTHENTICATION_LOGS",
        resource_type: "organization",
        fields: &[
            ("timestamp", false),
            ("organization_arn", true),
            ("event_timestamp", true),
            ("user_id", false),
            ("protocol", false),
            ("source_ip", false),
            ("authentication_result", true),
        ],
    },
    // An EKS cluster carries no record-ingestion timestamp and no bare resource id at all: its
    // records are attributed by the cluster ARN and the event instant, both mandatory. The
    // capability log here is not the Auto Mode log type the issue cited.
    Record {
        label: "an EKS capability log",
        service: "eks",
        log_type: "EKS_CAPABILITY_KRO_LOGS",
        resource_type: "kro",
        fields: &[
            ("resource_arn", true),
            ("event_timestamp", true),
            ("stream", false),
            ("level", false),
            ("message", false),
            ("error", false),
            ("version", false),
            ("component", false),
            ("duration", false),
        ],
    },
    // A sender that publishes its whole envelope as OPTIONAL: an EventBridge event bus can
    // deliver its records without the resource ARN or the instant the message was handled, so
    // nothing of its record is mandatory. The info log is the second of the two types this
    // sender sends.
    Record {
        label: "a sender whose whole envelope a delivery may drop",
        service: "events",
        log_type: "INFO_LOGS",
        resource_type: "event-bus",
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
    },
    // One event document whose every field is mandatory, beside the bare id of the sending
    // resource, which this sender publishes as an allowed field a delivery may drop.
    Record {
        label: "an event document with one droppable field beside it",
        service: "bedrock",
        log_type: "EVENT_LOGS",
        resource_type: "agent-alias",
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
    },
    // A fixed-shape line: the connection-log entry format an Application Load Balancer writes
    // names the instant of the handshake `time`, so that is the field a delivery of those logs
    // restates — never the `timestamp` of a record-ingestion envelope this sender does not write.
    Record {
        label: "a fixed-shape line naming its own instant",
        service: "elasticloadbalancing",
        log_type: "ALB_CONNECTION_LOGS",
        resource_type: "loadbalancer",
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
    },
];

/// Each published record is reported as its sender publishes it — the same field names in the
/// same order with the same mandatory flags, at every destination type that sender delivers to —
/// and a delivery that names no record fields carries those fields less the ones allowed without
/// being delivered by default, mandatory ones included.
#[tokio::test]
async fn a_log_sources_record_is_reported_as_its_sender_publishes_it() {
    let logs = Logs::new();

    // The two allowed fields a delivery that names none does not carry: the record's own
    // ingestion timestamp, and the bare id of the sending resource the ARN beside it already
    // names. A mandatory field is carried whatever this says, because it "must be present in the
    // recordFields parameter". A sender that publishes a list of its own is named beside it: the
    // WorkMail access-control sender leaves out the bare id of the organization, which the
    // organization ARN beside it already names.
    const NOT_DELIVERED_BY_DEFAULT: [&str; 2] = ["timestamp", "resource_id"];
    const SENDERS_WITH_THEIR_OWN: [(&str, &str, &[&str]); 1] = [(
        "workmail",
        "ACCESS_CONTROL_LOGS",
        &["timestamp", "organization_id"],
    )];

    for record in RECORDS {
        let filter = json!({
            "service": record.service,
            "logTypes": [record.log_type],
            "resourceTypes": [record.resource_type],
        });
        let templates = published(&logs, &filter).await;
        let expected_keys: Vec<String> = RECORD_DESTINATION_TYPES
            .iter()
            .map(|destination_type| {
                format!(
                    "{}|{}|{}|{destination_type}",
                    record.service, record.log_type, record.resource_type
                )
            })
            .collect();
        let keys: Vec<String> = templates.iter().map(key_of).collect();
        assert_eq!(
            keys, expected_keys,
            "case {}: this log source publishes one template per destination type it delivers to, got {keys:?}",
            record.label
        );

        let expected_fields: Vec<(String, bool)> = record
            .fields
            .iter()
            .map(|(name, mandatory)| ((*name).to_string(), *mandatory))
            .collect();
        let undelivered: &[&str] = SENDERS_WITH_THEIR_OWN
            .iter()
            .find(|(service, log_type, _fields)| {
                *service == record.service && *log_type == record.log_type
            })
            .map_or(&NOT_DELIVERED_BY_DEFAULT, |(_, _, fields)| *fields);
        let expected_defaults: Vec<String> = record
            .fields
            .iter()
            .filter(|(name, mandatory)| *mandatory || !undelivered.contains(name))
            .map(|(name, _)| (*name).to_string())
            .collect();
        for template in &templates {
            let case = format!("{} ({})", record.label, key_of(template));
            assert_eq!(
                allowed_fields(template, &case),
                expected_fields,
                "case {case}: expected the published record {expected_fields:?}, got {template}"
            );
            assert_eq!(
                default_record_fields(template, &case),
                expected_defaults,
                "case {case}: expected the default record fields {expected_defaults:?}, got {template}"
            );
        }
    }
}

/// A sender the `logType` member's own catalogue names publishes templates: the VPC route server
/// peer's event logs are published for every kind of destination that receives a record, with the
/// packaging that destination decides — the renderings it can store, and the S3 object layout
/// only where a delivery writes objects.
#[tokio::test]
async fn a_published_sender_is_in_the_catalogue_with_its_destinations_packaging() {
    let logs = Logs::new();

    // The suffix-path variables this sender publishes: the account and the Region the delivery
    // is made in, the generic variable naming the sending resource — this sender publishes no
    // identifier of its own kind — and the time partition of the object written.
    const SUFFIX_PATH_FIELDS: [&str; 7] =
        ["accountid", "region", "resource_id", "yyyy", "MM", "dd", "HH"];
    const SERVICE: &str = "ec2";
    const RESOURCE_TYPE: &str = "route-server-peer";

    let templates = published(
        &logs,
        &json!({"service": SERVICE, "resourceTypes": [RESOURCE_TYPE]}),
    )
    .await;
    assert_eq!(
        templates.len(),
        RECORD_DESTINATION_TYPES.len(),
        "the catalogue publishes this sender's templates, got {templates:?}"
    );

    for template in &templates {
        let case = key_of(template);
        let destination_type = member(template, "deliveryDestinationType");
        assert_eq!(
            member(template, "allowedActionForAllowVendedLogsDeliveryForResource"),
            format!("{SERVICE}:AllowVendedLogDeliveryForResource"),
            "case {case}: the IAM action a caller needs is this sender's, got {template}"
        );
        let writes_objects = destination_type == OBJECT_DESTINATION_TYPE;
        let expected_formats: Vec<String> = if writes_objects {
            OBJECT_FORMATS.iter().map(|f| (*f).to_string()).collect()
        } else if destination_type == STREAM_DESTINATION_TYPE {
            STREAM_FORMATS.iter().map(|f| (*f).to_string()).collect()
        } else {
            RECORD_FORMATS.iter().map(|f| (*f).to_string()).collect()
        };
        let formats = strings(template, "allowedOutputFormats").unwrap_or_default();
        assert!(
            expected_formats
                .iter()
                .all(|format| formats.contains(format))
                && formats.len() == expected_formats.len(),
            "case {case}: expected the renderings {expected_formats:?}, got {formats:?}"
        );
        let suffix_fields = strings(template, "allowedSuffixPathFields");
        if writes_objects {
            assert_eq!(
                suffix_fields.as_deref(),
                Some(
                    SUFFIX_PATH_FIELDS
                        .iter()
                        .map(|field| (*field).to_string())
                        .collect::<Vec<String>>()
                        .as_slice()
                ),
                "case {case}: expected the published suffix-path variables, got {template}"
            );
            let suffix_path = template
                .get("defaultDeliveryConfigValues")
                .and_then(|values| values.get("s3DeliveryConfiguration"))
                .and_then(|configuration| configuration.get("suffixPath"))
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case}: an object delivery defaults its suffix path, got {template}"));
            // A default a caller cannot restate is no default: every variable the published
            // suffix path names is one the same template allows.
            let variables: Vec<&str> = suffix_path
                .split('{')
                .skip(1)
                .filter_map(|part| part.split('}').next())
                .collect();
            assert!(
                !variables.is_empty()
                    && variables
                        .iter()
                        .all(|variable| SUFFIX_PATH_FIELDS.contains(variable)),
                "case {case}: expected a default suffix path of allowed variables, got {suffix_path:?}"
            );
        } else {
            assert!(
                suffix_fields.is_none(),
                "case {case}: an object layout is published only where a delivery writes objects, got {suffix_fields:?}"
            );
        }
    }
}

/// A sender that vends one log type from SEVERAL kinds of resource publishes its templates in
/// the order it publishes them — that log type from each kind of resource, then the next log
/// type — so a caller reading a page by index finds the template AWS publishes at that position.
#[tokio::test]
async fn one_senders_templates_are_published_in_the_order_the_sender_publishes_them() {
    let logs = Logs::new();

    // EventBridge vends the two log types the `logType` member's catalogue names from either of
    // two kinds of resource, and publishes the error logs of each kind before the info logs of
    // either; between them it publishes the TRACES of its newer event-bus resource, which are
    // delivered to the trace destination alone: (log type, resource type, destination types) in
    // published order.
    const PUBLISHED_ORDER: [(&str, &str, &[&str]); 5] = [
        ("ERROR_LOGS", "subscriber", &RECORD_DESTINATION_TYPES),
        ("ERROR_LOGS", "event-bus", &RECORD_DESTINATION_TYPES),
        ("TRACES", "event-busv2", &TRACE_DELIVERY_ONLY),
        ("INFO_LOGS", "subscriber", &RECORD_DESTINATION_TYPES),
        ("INFO_LOGS", "event-bus", &RECORD_DESTINATION_TYPES),
    ];
    const SERVICE: &str = "events";

    let expected: Vec<String> = PUBLISHED_ORDER
        .iter()
        .flat_map(|(log_type, resource_type, destination_types)| {
            destination_types
                .iter()
                .map(move |destination_type| {
                    format!("{SERVICE}|{log_type}|{resource_type}|{destination_type}")
                })
                .collect::<Vec<String>>()
        })
        .collect();

    let keys: Vec<String> = published(&logs, &json!({"service": SERVICE}))
        .await
        .iter()
        .map(key_of)
        .collect();
    assert_eq!(
        keys, expected,
        "the sender's templates are reported in its published order, got {keys:?}"
    );
}
