// SPDX-License-Identifier: CC0-1.0

//! The service-managed catalogue of vended-log delivery configuration templates —
//! "the valid and default values that are used when creating delivery sources, delivery
//! destinations, and deliveries", which `DescribeConfigurationTemplates` reports.
//!
//! The catalogue is NOT an account's data: no operation creates, updates or deletes a
//! template, so it is published here and rendered on every call, which is what makes two
//! calls report the same templates.
//!
//! ## What one template says
//!
//! A template covers delivering ONE log type of ONE kind of resource to ONE kind of
//! destination, so the catalogue holds one template per (log type, resource type, delivery
//! destination type) triple a sender supports — and only for the destination types the SENDER
//! delivers that log type to, which it publishes per log type
//! ([`ConfigurationTemplateLogType::delivery_destination_types`]). Two different things decide
//! what it carries:
//!
//! * The SENDER decides the record: `allowedFields` is the schema of the records that log
//!   type carries, in the order a caller restates them in `recordFields`, with the fields a
//!   delivery may not drop marked mandatory — including, for the senders that publish them so,
//!   the parts of the vended-log envelope that attribute a record to the resource and the moment
//!   it came from ([`VENDED_LOG_ENVELOPE_FIELDS`]). `recordFields` is "the default
//!   record fields that
//!   will be delivered when a list of record fields is not provided" — a SUBSET of the allowed
//!   fields, because a field a caller MAY name is not always one a delivery carries when it
//!   names none ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]). The fields a particular service puts in
//!   its records are published by that service, so they are catalogue data here — one family
//!   per log type — rather than anything this service can derive. They are never the
//!   CloudWatch-Logs-generated `@`-prefixed Insights fields: those are the fields of an event
//!   INGESTED into a log group, not of a record a vending service sends.
//! * The DESTINATION decides the packaging: the renderings a delivery can be written in,
//!   whether a field delimiter applies at all, and whether an S3 object layout (a suffix path
//!   and its variables) applies. That part is DERIVED from the destination type — except that a
//!   rendering is only on offer where it says something about the RECORD, so a log type whose
//!   record is one document narrows them to the document itself
//!   ([`ConfigurationTemplateLogType::document_record`]), and a log type whose delivered objects
//!   the sender publishes no columnar file layout for narrows them by that layout
//!   ([`ConfigurationTemplateLogType::columnar_objects`]).
//!
//! ## Where the rows come from
//!
//! The service and log-type pairings come from the `logType` member of
//! `PutDeliverySourceRequest`, whose own catalogue names the log types each service sends
//! (`smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`), plus the
//! senders AWS publishes templates for that the member's catalogue does not name. Each
//! service is named by its ARN namespace — the same spelling a stored delivery source reports
//! ([`super::delivery_source_service`]) — so a caller that holds a delivery source can find
//! the templates that apply to it, and each resource type is the resource kind within that
//! service.
//!
//! ## The order they are published in
//!
//! The catalogue is reported in the order it is stated here — row by row, each row's log types
//! in turn — in the order the SENDER publishes them, which is published
//! data like the rows themselves rather than an ordering of these strings. A sender that
//! publishes its log types ACROSS its kinds of resource (one log type of every kind of resource
//! that sends it, then the next) states one row per position it publishes, so the order a row is
//! written in is the order its templates are reported in whichever way a sender groups them. For
//! each log type there is one template per delivery destination
//! type that log type is delivered to, in the order the model's `DeliveryDestinationType` enum
//! DECLARES its values ([`DELIVERY_DESTINATION_TYPE_ORDER`]), the object destination first
//! where the sender writes objects at all. The order is published
//! data rather than anything derived from a template's contents, and it is a total order over
//! a catalogue nothing mutates, which is what makes `DescribeConfigurationTemplates`'s
//! pagination cursor resume at a position that does not move.

use super::{
    COLUMNAR_OUTPUT_FORMAT, CWL_DELIVERY_DESTINATION_TYPE, S3_DELIVERY_DESTINATION_TYPE,
    STREAM_DELIVERY_DESTINATION_TYPE, STRUCTURED_OUTPUT_FORMAT, TRACE_DELIVERY_DESTINATION_TYPE,
    TRACE_LOG_TYPE,
};

/// The IAM action a caller needs on a resource "to be able to successfully create a delivery
/// source on the desired resource type when calling PutDeliverySource", without the service
/// prefix an IAM action carries. The prefix is the resource's own service — the same string a
/// delivery source reports as its `service` ([`super::delivery_source_service`]) — so a
/// template names the action as `<service>:<this>`.
pub const VENDED_LOGS_DELIVERY_ACTION: &str = "AllowVendedLogDeliveryForResource";

/// The field delimiters a delivery to a destination that receives RECORDS may be configured
/// with.
///
/// `FieldDelimiter` is modelled only as a string of up to 5 characters and AWS publishes the
/// permitted set through this operation alone: a tab, a space and a comma.
///
/// The set is published for EVERY template whose destination receives a record — a delimiter is
/// part of the delivery configuration such a destination accepts, not of any one rendering of
/// the record, so a log type on offer in a single rendering publishes the same set as one on
/// offer in all of them. A delivery to the X-Ray trace destination carries the trace itself, so
/// no delimiter applies to it and none is published.
pub const CONFIGURATION_TEMPLATE_FIELD_DELIMITERS: [&str; 3] = ["\t", " ", ","];

/// The field delimiter a delivery to a destination that receives RECORDS is given when the
/// request names none: NO delimiter.
///
/// `FieldDelimiter` is modelled `@length 0..5`, so the empty string is a delimiter value in its
/// own right, and it is the one a template publishes as its default: a caller that names none
/// gets records written with no delimiter between their fields rather than with one this
/// service chose for it.
pub const CONFIGURATION_TEMPLATE_DEFAULT_FIELD_DELIMITER: &str = "";

/// The variable fields an S3 delivery's suffix path may use, as ONE PUBLISHED LIST PER SENDER.
///
/// `S3DeliveryConfiguration$suffixPath` documents that "the valid variables to use in the
/// suffix path vary by log type" and that a caller finds them by calling this operation and
/// reading `allowedSuffixPathFields`, so each list is catalogue data. Every list opens with the
/// account the delivery is made in, names the Region it is made in and the variables naming the
/// sending RESOURCE — which of the two a sender states first is itself part of what it
/// publishes, so the whole list is stated per row — and closes with the time partition of the
/// object written, coarsest first.
///
/// This is the list of a sender that publishes no variable naming the sending resource at all.
const ACCOUNT_SUFFIX_PATH_FIELDS: &[&str] = &["accountid", "region", "yyyy", "MM", "dd", "HH"];

/// The published list of a sender that names the sending resource with the generic resource
/// variable, because it publishes no identifier of its own kind.
const RESOURCE_ID_SUFFIX_PATH_FIELDS: &[&str] =
    &["accountid", "region", "resource_id", "yyyy", "MM", "dd", "HH"];

/// The published list of the EKS sender: the account, then the CLUSTER the records came from,
/// then the Region and the time partition — the one list every kind of resource this sender
/// vends logs from publishes, because the records of a capability are the records of a
/// capability OF A CLUSTER.
const EKS_SUFFIX_PATH_FIELDS: &[&str] = &[
    "accountid",
    "cluster_id",
    "region",
    "yyyy",
    "MM",
    "dd",
    "HH",
];

/// Whether a delivery to an S3 bucket writes Hive-compatible object prefixes by default.
/// `enableHiveCompatiblePath` "causes the S3 objects that contain delivered logs to use a
/// prefix structure that allows for integration with Apache Hive", which no default suffix
/// path below does, so the default is off.
pub const CONFIGURATION_TEMPLATE_DEFAULT_HIVE_COMPATIBLE_PATH: bool = false;

/// The `OutputFormat` that renders a record AS THE DELIVERED LINE — its fields in order,
/// separated by the delivery's field delimiter — and the one that renders a whole FILE of such
/// lines under a field list written once as the file's header.
///
/// Both are delimited renderings ([`super::DELIMITED_OUTPUT_FORMATS`]). The second names its
/// fields in
/// a header that belongs to the FILE it opens, so it is a file layout rather than a per-record
/// one.
const PLAIN_OUTPUT_FORMAT: &str = "plain";
const HEADED_FILE_OUTPUT_FORMAT: &str = "w3c";

/// The `OutputFormat`s a delivery can be written in wherever its destination RECEIVES RECORDS —
/// a log group of this service, a stream — namely the two PER-RECORD renderings: the record as
/// the delivered line, and the record as a structured document.
const RECORD_OUTPUT_FORMATS: [&str; 2] = [PLAIN_OUTPUT_FORMAT, STRUCTURED_OUTPUT_FORMAT];

/// The `OutputFormat` that carries the record EXACTLY AS THE SENDER SENT IT, rather than as
/// fields this service names and orders. Spelled as the model's `OutputFormat` enum spells it
/// ([`crate::ops::types::OUTPUT_FORMAT_VALUES`]); it is one of the renderings a field delimiter
/// applies to (`allowedFieldDelimiters` is "the valid values that a caller can use as field
/// delimiters [...] on a delivery that delivers in Plain, W3C, or Raw format").
const RAW_OUTPUT_FORMAT: &str = "raw";

/// The `OutputFormat`s a delivery to a destination that receives a STREAM of records can be
/// written in: the two per-record renderings, plus the record as the sender sent it. A stream
/// destination forwards what it receives, so a delivery to one can also be written as the raw
/// record, which a destination that STORES each record as its own item cannot say anything in.
const STREAM_OUTPUT_FORMATS: [&str; 3] = [
    PLAIN_OUTPUT_FORMAT,
    STRUCTURED_OUTPUT_FORMAT,
    RAW_OUTPUT_FORMAT,
];

/// The `OutputFormat`s a delivery that WRITES OBJECTS can be written in: the per-record
/// renderings every destination takes, plus the two FILE layouts — the headed text file and the
/// columnar one. Both of those are properties of a FILE rather than of a record, so they apply
/// only where a delivery writes objects.
const OBJECT_OUTPUT_FORMATS: [&str; 4] = [
    PLAIN_OUTPUT_FORMAT,
    STRUCTURED_OUTPUT_FORMAT,
    HEADED_FILE_OUTPUT_FORMAT,
    COLUMNAR_OUTPUT_FORMAT,
];

/// The `OutputFormat`s a delivery to the X-Ray trace destination can be written in: NONE.
///
/// That destination receives the TRACE the sender produced, not a record this service renders
/// into a line, a document or a file, so no rendering is on offer and the published list is
/// empty — an empty list being a statement in its own right, the way the empty default field
/// delimiter is ([`CONFIGURATION_TEMPLATE_DEFAULT_FIELD_DELIMITER`]).
const TRACE_OUTPUT_FORMATS: [&str; 0] = [];

/// The record schema of a delivery to the X-Ray trace destination: the TRACE itself, which such
/// a delivery may not drop, around the two fields a trace record is attributed by — the record's
/// own ingestion timestamp and the ARN of the resource the trace came from.
///
/// A template states "the valid and default values that are used when creating [...] deliveries"
/// of one log type to one kind of destination, and what a delivery to the trace destination
/// carries is decided by THAT destination rather than by the sender's own record: whichever
/// service sends them, the traces are what is delivered. So this one schema is published for
/// every sender's trace templates, instead of the row of named fields the same sender's records
/// are delivered as to a destination that receives records.
const TRACE_RECORD_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("resourceArn", false),
    ("trace", true),
];

/// The allowed fields of a trace delivery that one created WITHOUT a record field list does not
/// carry: the two the trace is attributed by, so a delivery that names none carries the trace
/// alone ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`] is the same statement for a record of named
/// fields).
const TRACE_FIELDS_NOT_DELIVERED_BY_DEFAULT: &[&str] = &["timestamp", "resourceArn"];

/// One record field of a log type's schema: the name a caller names it by in `recordFields`,
/// and whether a delivery MUST carry it (`RecordField$mandatory` — "the record field must be
/// present in the recordFields parameter").
pub type TemplateField = (&'static str, bool);

/// The fields of a record schema that a delivery created WITHOUT a record field list does not
/// carry: the record's own ingestion timestamp, and the bare id of the sending resource that
/// the resource ARN beside it already names.
///
/// `allowedFields` is "the allowed fields that a caller CAN use in the recordFields parameter"
/// while `recordFields` is "the default record fields that WILL BE DELIVERED when a list of
/// record fields is not provided": the default list is a subset of the allowed ones, and these
/// two are allowed without being delivered by default. A field a delivery may not drop is
/// delivered whatever this says, because a mandatory field "must be present in the
/// recordFields parameter".
///
/// It is the list of a sender that publishes no list of its own; which of its fields a sender
/// leaves out of the default is published per log type
/// ([`ConfigurationTemplateLogType::fields_not_delivered_by_default`]), because the sender
/// decides its record and so also which parts of it a delivery carries by default.
const FIELDS_NOT_DELIVERED_BY_DEFAULT: &[&str] = &["timestamp", "resource_id"];

/// The fields of the VENDED-LOG ENVELOPE a sender attributes its records with: the record's own
/// ingestion timestamp, the resource the record came from — its ARN, its bare id, or the
/// identifier that sender names its own kind of resource by — and the instant of the event, in
/// the time unit that sender publishes.
///
/// A template marks a field mandatory where "the record field must be present in the
/// recordFields parameter", which is a statement about the RECORD: a delivery that drops that
/// field is not delivering that log type. WHICH parts of the envelope those are is the SENDER'S
/// to publish, so the flags are catalogue data per log type and are not derived from this list:
/// a sender that cannot attribute its records without them publishes the identifier of the
/// sending resource (its ARN, or the organization ARN a sender names its own resource by) and
/// the instant of the event as MANDATORY, while another publishes every part of its envelope as
/// optional because a delivery naming only the log type's own fields still delivers that log
/// type. The record's own ingestion timestamp and the bare id of the sending resource are
/// published as optional wherever a sender carries them, because the record is attributed by the
/// event's instant and the resource's ARN beside them
/// ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]). A sender whose record is its OWN EVENT DOCUMENT
/// instead (a load-balancer line, an ad-insertion event, a finding) marks mandatory the parts of
/// that document a delivery may not drop.
pub const VENDED_LOG_ENVELOPE_FIELDS: [&str; 7] = [
    "timestamp",
    "resource_arn",
    "resource_id",
    "organization_arn",
    "application_id",
    "event_timestamp",
    "message_timestamp_ms",
];

/// The record schema of a DevOps Agent log source's application logs: the vended-log envelope
/// this sender attributes its records with — the record's own ingestion timestamp, the ARN and
/// the bare id of the sending resource and the instant of the event, with the ARN and the
/// instant MANDATORY ([`VENDED_LOG_ENVELOPE_FIELDS`]) — followed by the sender's OWN family of
/// dimensions, every one of them named for being carried only when the event has it to carry
/// (the account and agent space the record came from, the association, status and webhook of the
/// subscription, the endpoint, type and id of the connected service, the request and operation
/// that ran, the task it ran for, and what it reported or failed with).
///
/// The names are the catalogue's own published data (recorded AWS behaviour: the model
/// enumerates no template's contents), like every other row's field family here.
const AIDEVOPS_FIELDS: &[TemplateField] = &[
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

/// The record schema of a CodeWhisperer customization's event logs: the record's own ingestion
/// timestamp, the instant of the event and the resource it came from, the customization the
/// record belongs to, and the event itself — its severity and its message.
///
/// This sender publishes its OWN record, as every sender in this catalogue does
/// ([`VENDED_LOG_ENVELOPE_FIELDS`]): the instant of the event, the sending resource, the
/// severity and the message are the record, so a delivery may not drop them, while the record's
/// own ingestion timestamp and the identifier of the customization are allowed around it.
const CODEWHISPERER_EVENT_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("event_timestamp", true),
    ("resource_id", true),
    ("customization_id", false),
    ("log_level", true),
    ("event_message", true),
];

/// The allowed fields the CodeWhisperer customization sender does NOT deliver when a delivery
/// names none: the record's own ingestion timestamp, and the identifier of the customization the
/// record came from — the variable this sender also publishes for an S3 suffix path, so like the
/// bare `resource_id` of the senders that publish one it is allowed without being delivered.
const CODEWHISPERER_FIELDS_NOT_DELIVERED_BY_DEFAULT: &[&str] = &["timestamp", "customization_id"];

/// The record schema of an API Gateway stage's execution logs: the vended-log envelope, the
/// stage and request dimensions of the call being logged, and the logged line itself. The
/// envelope is optional here — only the logged line may not be dropped.
const APIGATEWAY_EXECUTION_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("resource_arn", false),
    ("resource_id", false),
    ("event_timestamp", false),
    ("api_id", false),
    ("stage", false),
    ("resource_path", false),
    ("http_method", false),
    ("payload", true),
];

/// The record schema of an AutoLoop subscription's logs: the vended-log envelope, the instant
/// the line itself was logged, the identifiers of the transformer, object, event and trace the
/// line belongs to, and the line.
///
/// This sender publishes no variable naming the sending resource among its suffix path fields
/// ([`ACCOUNT_SUFFIX_PATH_FIELDS`]), and so publishes no bare `resource_id` field either: the
/// two are the same identifier, and a sender that identifies the sending resource by its ARN
/// alone publishes neither of them.
///
/// EVERY field of this record is published as optional, the logged line included: a delivery
/// that restates any part of it is still delivering these logs, so there is no field it "must
/// [...] be present in the recordFields parameter" for.
const AUTOLOOP_FIELDS: &[TemplateField] = &[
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

/// The record schema of a Bedrock AGENT ALIAS's application logs: the alias the record came
/// from, the instant and version of the event, the operation and the workflow step it belongs
/// to, its severity and the event itself, and the agent behind the alias — every field optional,
/// because this log type's records carry the parts of an agent invocation the step being logged
/// has, and a delivery naming any of them is still delivering them.
///
/// The record is the AGENT ALIAS'S, named by the alias ARN rather than by the generic
/// `resource_arn` of the vended-log envelope, and the identifiers of the agent and the alias
/// within it are allowed without being delivered by default
/// ([`BEDROCK_AGENT_ALIAS_FIELDS_NOT_DELIVERED_BY_DEFAULT`]), as the record's own ingestion
/// timestamp and the bare resource id are for every sender that publishes them
/// ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]).
const BEDROCK_AGENT_ALIAS_APPLICATION_FIELDS: &[TemplateField] = &[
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
];

/// The allowed fields a Bedrock agent alias does NOT deliver when a delivery names none: the
/// fields every sender that publishes them leaves out ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]),
/// plus the bare identifiers of the agent and of the alias, which the two ARNs beside them
/// already name.
const BEDROCK_AGENT_ALIAS_FIELDS_NOT_DELIVERED_BY_DEFAULT: &[&str] =
    &["timestamp", "resource_id", "agent_id", "agent_alias_id"];

/// The record schema of a Bedrock agent's EVENT logs and of a knowledge base's logs: a single
/// event envelope whose every field is mandatory, because the record is one event document and a
/// delivery that drops any part of it is not that document — beside the bare id of the sending
/// resource, which this sender publishes as an allowed field a delivery may drop, the way every
/// sender that carries one does ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]).
const BEDROCK_EVENT_FIELDS: &[TemplateField] = &[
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
];

/// The record schema of an AgentCore resource's logs and traces: the vended-log envelope the
/// resource attributes its records with, then the OpenTelemetry log record itself.
///
/// The envelope is the one every newer sender writes — the record's own timestamp, the ARN and
/// the id of the resource that sent it and the instant of the event, with the ARN and the
/// instant MANDATORY because this sender attributes every record it sends with them
/// ([`VENDED_LOG_ENVELOPE_FIELDS`]) — widened with the
/// dimensions an agent call is identified by:
/// the request it answered — its id, the operation's name and kind, when it started and ended
/// and how long it took — the account it ran in, the payloads it exchanged, the trace and span
/// it belongs to, and the resource and attribute documents the call carried. The record closes
/// with the OpenTelemetry log record the resource emits, because an AgentCore record carries
/// both the envelope and the telemetry item it envelopes.
///
/// Only the ARN of the sending resource and the instant of the event are mandatory: every other
/// field is one a particular call has to report, so a delivery that names a subset of them is
/// still delivering these logs.
const AGENTCORE_FIELDS: &[TemplateField] = &[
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

/// The record schema of an EKS cluster's logs: the resource the record came from and the
/// instant of the event, both MANDATORY because this sender attributes every record it sends
/// with them ([`VENDED_LOG_ENVELOPE_FIELDS`]), then the controller and
/// reconciliation dimensions a cluster controller logs under — the logged line, the error it
/// reports, the controller that reconciled and the work queue it drained.
///
/// This sender carries no record-ingestion timestamp and no bare resource id of its own: a
/// cluster's records are attributed by the cluster ARN and the event instant alone, and the
/// cluster is named in an S3 suffix path by its own variable rather than by the generic one.
const EKS_FIELDS: &[TemplateField] = &[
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

/// The record schema of an EKS CAPABILITY's logs: the resource the records came from and the
/// instant of the event, both MANDATORY because this sender attributes every record it sends
/// with them ([`VENDED_LOG_ENVELOPE_FIELDS`]), then the structured line the capability's own
/// components write — the stream it was written on, its severity, the line and the error it
/// reports, and the version, component and duration it reports them for.
///
/// A capability's records are the CAPABILITY'S, not the cluster controller's
/// ([`EKS_FIELDS`]): the controller and work-queue dimensions a cluster controller logs under
/// say nothing about a capability's components, so a sender publishes this schema for the
/// capability log types and that one for the cluster's own.
const EKS_CAPABILITY_FIELDS: &[TemplateField] = &[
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

/// The record schema of a VPC route server peer's event logs: the resource the record came from
/// and the instant of the event, both MANDATORY because this sender attributes every record it
/// sends with them ([`VENDED_LOG_ENVELOPE_FIELDS`]), the kind of event, which a delivery of
/// these logs may not drop either, and the peering state and the logged line it reports; the
/// record's own ingestion timestamp and the bare id of the peer are allowed around them.
const ROUTE_SERVER_EVENT_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("resource_arn", true),
    ("resource_id", false),
    ("event_timestamp", true),
    ("type", true),
    ("status", false),
    ("message", false),
];

/// The record schema of an EventBridge SUBSCRIBER's logs: the vended-log
/// envelope, whose instant is the millisecond the message was handled, plus the subscriber, the
/// request, the event and the invocation the line belongs to, and the line — its detail and the
/// error it reports.
///
/// This sender attributes its records with the resource ARN alone and publishes no bare
/// `resource_id` beside it: the subscriber or event bus the line came from is named by that ARN
/// and by the sender's own dimension below it — and that dimension NAMES THE KIND OF RESOURCE
/// the record came from, so each kind of resource this sender sends logs from publishes its own
/// ([`EVENTS_EVENT_BUS_FIELDS`]) rather than one kind's standing for the other's. It is the same
/// name that kind of resource is offered as an S3 suffix path variable by, because both are the
/// sender's name for the resource the records belong to.
const EVENTS_FIELDS: &[TemplateField] = &[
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
];

/// The record schema of an EventBridge EVENT BUS's logs: the subscriber's record
/// ([`EVENTS_FIELDS`]) with this kind of resource's own name in place of the subscriber's — the
/// name of the event bus the line came from.
const EVENTS_EVENT_BUS_FIELDS: &[TemplateField] = &[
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
];

/// The record schema of an ECS cluster's action logs: the record's own ingestion timestamp, the
/// cluster the action was taken on, the source that asked for it, the severity and the instant
/// of the event, and the action itself as ONE NESTED DOCUMENT.
///
/// Everything but the record's own ingestion timestamp is mandatory: a record that drops the
/// cluster, the source, the severity, the instant or the action is not an action log. The action
/// is a document rather than a column, so the only rendering a delivery of these logs can be
/// written in is the structured one ([`ConfigurationTemplateLogType::structured_record`]).
const ECS_ACTION_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("resourceArn", true),
    ("actionSourceId", true),
    ("logLevel", true),
    ("eventTimestamp", true),
    ("detail", true),
];

/// The record schema of an Application Load Balancer's access logs: the access-log record of
/// a load balancer, every field mandatory because the record is one fixed-shape request line.
const ALB_ACCESS_FIELDS: &[TemplateField] = &[
    ("type", true),
    ("time", true),
    ("elb", true),
    ("client_ip", true),
    ("client_port", true),
    ("target_ip", true),
    ("target_port", true),
    ("request_processing_time", true),
    ("target_processing_time", true),
    ("response_processing_time", true),
    ("elb_status_code", true),
    ("target_status_code", true),
    ("received_bytes", true),
    ("sent_bytes", true),
    ("request_verb", true),
    ("request_url", true),
    ("request_proto", true),
    ("user_agent", true),
    ("ssl_cipher", true),
    ("ssl_protocol", true),
    ("target_group_arn", true),
    ("trace_id", true),
    ("domain_name", true),
    ("chosen_cert_arn", true),
    ("matched_rule_priority", true),
    ("request_creation_time", true),
    ("actions_executed", true),
    ("redirect_url", true),
    ("error_reason", true),
    ("target_port_list", true),
    ("target_status_code_list", true),
    ("classification", true),
    ("classification_reason", true),
    ("conn_trace_id", true),
];

/// The record schema of an Application Load Balancer's connection logs: the TLS handshake of
/// one client connection, every field mandatory for the same reason as the access log — the
/// instant of the handshake, the client it came from, the listener it reached, the TLS
/// parameters negotiated, the client certificate presented and how it verified, the connection
/// the handshake belongs to, the key exchange it agreed on, and the load balancer and the
/// address it arrived at.
///
/// The fields and their order are the connection-log entry format the load balancer writes
/// (Elastic Load Balancing's published connection-log entry fields), which is what a delivery of
/// these logs restates in `recordFields` — so the instant of the handshake is named `time`, the
/// name that format gives it, rather than the `timestamp` of a record-ingestion envelope this
/// sender does not write.
const ALB_CONNECTION_FIELDS: &[TemplateField] = &[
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

/// The record schema of an Application Load Balancer's health-check logs: one health check of
/// one target, every field mandatory for the same reason as the access log.
const ALB_HEALTH_CHECK_FIELDS: &[TemplateField] = &[
    ("time", true),
    ("elb", true),
    ("target_group_arn", true),
    ("target_ip", true),
    ("target_port", true),
    ("health_check_port", true),
    ("health_check_protocol", true),
    ("health_check_path", true),
    ("health_check_status", true),
    ("health_check_reason", true),
    ("health_check_latency", true),
];

/// The record schema of a Network Load Balancer's access logs: one TLS connection through the
/// load balancer, every field mandatory for the same reason as the access log.
const NLB_ACCESS_FIELDS: &[TemplateField] = &[
    ("type", true),
    ("version", true),
    ("time", true),
    ("elb", true),
    ("listener", true),
    ("client_ip", true),
    ("client_port", true),
    ("destination_ip", true),
    ("destination_port", true),
    ("connection_time", true),
    ("tls_handshake_time", true),
    ("received_bytes", true),
    ("sent_bytes", true),
    ("incoming_tls_alpn", true),
    ("chosen_cert_arn", true),
    ("chosen_cert_serial", true),
    ("tls_cipher", true),
    ("tls_protocol_version", true),
    ("tls_named_group", true),
    ("domain_name", true),
    ("alpn_fe_protocol", true),
    ("alpn_be_protocol", true),
    ("alpn_client_preference_list", true),
    ("tls_connection_creation_time", true),
];

/// The record schema of a CloudFront distribution's access logs: the W3C-named fields of a
/// standard access log, the date and time of the request mandatory.
const CLOUDFRONT_ACCESS_FIELDS: &[TemplateField] = &[
    ("date", true),
    ("time", true),
    ("x-edge-location", false),
    ("sc-bytes", false),
    ("c-ip", false),
    ("cs-method", false),
    ("cs-protocol", false),
    ("cs-host", false),
    ("cs-uri-stem", false),
    ("sc-status", false),
    ("cs-referer", false),
    ("cs-user-agent", false),
    ("cs-uri-query", false),
    ("cs-cookie", false),
    ("x-edge-result-type", false),
    ("x-edge-request-id", false),
    ("x-host-header", false),
    ("cs-bytes", false),
    ("time-taken", false),
    ("x-forwarded-for", false),
    ("ssl-protocol", false),
    ("ssl-cipher", false),
    ("x-edge-response-result-type", false),
    ("cs-protocol-version", false),
    ("fle-status", false),
    ("fle-encrypted-fields", false),
    ("c-port", false),
    ("time-to-first-byte", false),
    ("x-edge-detailed-result-type", false),
    ("sc-content-type", false),
    ("sc-content-len", false),
    ("sc-range-start", false),
    ("sc-range-end", false),
    ("timestamp", false),
    ("origin-fbl", false),
    ("origin-lbl", false),
    ("asn", false),
];

/// The record schema of an Amplify app's access logs: one request served by the app, its
/// instant mandatory.
const AMPLIFY_ACCESS_FIELDS: &[TemplateField] = &[
    ("time", true),
    ("ip", false),
    ("method", false),
    ("protocol", false),
    ("host", false),
    ("path", false),
    ("status", false),
    ("size", false),
    ("referrer", false),
    ("user_agent", false),
    ("duration", false),
];

/// The record schema of a web ACL's logs: one inspected request and the action taken on it —
/// the instant, the action and the request mandatory, the rule detail optional.
const WAF_FIELDS: &[TemplateField] = &[
    ("timestamp", true),
    ("formatVersion", false),
    ("webaclId", false),
    ("terminatingRuleId", false),
    ("terminatingRuleType", false),
    ("action", true),
    ("httpSourceName", false),
    ("httpSourceId", false),
    ("ruleGroupList", false),
    ("rateBasedRuleList", false),
    ("nonTerminatingMatchingRules", false),
    ("requestHeadersInserted", false),
    ("responseCodeSent", false),
    ("httpRequest", true),
    ("labels", false),
];

/// The record schema of a CloudWatch Logs Insights query-execution log: the query that ran,
/// its instant and its identity mandatory, its statistics optional.
const INSIGHTS_QUERY_FIELDS: &[TemplateField] = &[
    ("eventTimestamp", true),
    ("accountId", false),
    ("queryId", true),
    ("queryLanguage", false),
    ("queryString", true),
    ("status", false),
    ("logGroups", false),
    ("startTime", false),
    ("endTime", false),
    ("recordsScanned", false),
    ("recordsMatched", false),
    ("bytesScanned", false),
    ("executionDurationMillis", false),
];

/// The record schema of an S3 bucket's server access logs, as the sender publishes it FOR A
/// VENDED-LOG DELIVERY: one request against the bucket, written in the snake-case vocabulary
/// S3 vends those records in — which is not the column vocabulary of the log FILES the same
/// service writes into a bucket itself, so a consumer that reads a delivered record by name,
/// or restates the delivery's fields in a configuration update, names these.
///
/// The record opens with the schema the line is written to and the bucket it belongs to — its
/// ARN, its name, the instant of the request and the account owning the bucket — then carries
/// the request itself: who made it, what it asked for, how it was answered, how much it moved
/// and how long it took, and the connection it arrived over, and closes with the Region the
/// bucket that was read lives in. The bucket's owner, the bucket and the instant are MANDATORY,
/// because a record that drops any of them does not say which bucket was read when. The
/// record's own ingestion timestamp opens the allowed fields and is allowed without being
/// delivered by default, as it is for every sender that publishes one
/// ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]).
///
/// The names and their order are the catalogue's own published data (recorded AWS behaviour:
/// the model enumerates no template's contents), like every other row's field family here.
const S3_SERVER_ACCESS_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("schema_version_id", false),
    ("bucket_arn", false),
    ("bucket_name", true),
    ("request_time", true),
    ("bucket_owner_id", true),
    ("remote_ip", false),
    ("requester", false),
    ("request_id", false),
    ("operation", false),
    ("key_name", false),
    ("request_uri", false),
    ("http_status", false),
    ("error_code", false),
    ("bytes_sent_size", false),
    ("object_size", false),
    ("total_duration", false),
    ("turn_around_duration", false),
    ("referer", false),
    ("user_agent", false),
    ("version_id", false),
    ("host_id", false),
    ("signature_version", false),
    ("cipher_suite", false),
    ("authentication_type", false),
    ("host_header", false),
    ("tls_version", false),
    ("access_point_arn", false),
    ("acl_required", false),
    ("source_region", false),
];

/// The record schema of a Security Hub finding log: ONE mandatory field carrying the finding
/// event itself.
///
/// A finding is delivered as the whole finding document rather than as a row of columns, so the
/// log type publishes a single field and marks it mandatory: there is no part of the event a
/// delivery may drop and still be delivering findings. That also decides what a delivery of
/// these logs can be written AS — the document itself and nothing else
/// ([`ConfigurationTemplateLogType::document_record`]).
const SECURITY_FINDING_FIELDS: &[TemplateField] = &[("event", true)];

/// The record schema of a SES Mail Manager application log: the vended-log envelope plus the
/// traffic policy and message the line belongs to, and the line.
const SES_APPLICATION_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("resource_arn", false),
    ("resource_id", false),
    ("event_timestamp", false),
    ("traffic_policy_id", false),
    ("rule_set_id", false),
    ("message_id", false),
    ("action", false),
    ("payload", true),
];

/// The record schema of a SES Mail Manager traffic-policy debug log: the vended-log envelope
/// plus the policy statement evaluated and its result, and the logged line.
const SES_TRAFFIC_POLICY_DEBUG_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("resource_arn", false),
    ("resource_id", false),
    ("event_timestamp", false),
    ("traffic_policy_id", false),
    ("policy_statement", false),
    ("evaluation_result", false),
    ("payload", true),
];

/// The record schema of a MediaTailor playback configuration's logs: one ad-insertion event —
/// its instant and the account it happened in mandatory, the origin, customer, session and
/// request it was served for and the VAST, ad, beacon and prefetch detail optional, because
/// which of them a record carries depends on the event, closing with the execution of the
/// function that served it — which one ran, how long it took, how it ended and what it failed
/// with.
///
/// MediaTailor publishes its OWN event document rather than the vended-log envelope, so the
/// fields a delivery may not drop are the ones that document is identified by
/// ([`VENDED_LOG_ENVELOPE_FIELDS`]). The record's own ingestion timestamp opens it and is
/// allowed without being delivered by default, as it is for every sender that publishes one
/// ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]).
const MEDIATAILOR_FIELDS: &[TemplateField] = &[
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
];

/// The record schema of a WorkMail organization's access-control logs: one access decision —
/// the organization it was made in and the instant of the event mandatory, because this sender
/// attributes every record it sends with them ([`VENDED_LOG_ENVELOPE_FIELDS`]), and so are the
/// request it was made for, the identity it was made for, how that identity connected and the
/// decision itself; the record's own ingestion timestamp, the bare id of the organization, the
/// identity acting on another's behalf, the client it came from and the rule that decided are
/// optional.
const WORKMAIL_ACCESS_CONTROL_FIELDS: &[TemplateField] = &[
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

/// The allowed fields a WorkMail organization's access-control log does NOT deliver when a
/// delivery names none: the record's own ingestion timestamp, and the bare id of the
/// organization, which the organization ARN beside it already names — the same statement
/// [`FIELDS_NOT_DELIVERED_BY_DEFAULT`] makes for a sender that names the sending resource by the
/// generic `resource_id`, in this sender's own name for its resource.
const WORKMAIL_ACCESS_CONTROL_FIELDS_NOT_DELIVERED_BY_DEFAULT: &[&str] =
    &["timestamp", "organization_id"];

/// The record schema of a WorkMail organization's authentication logs: one authentication
/// attempt and its result. The organization and the instant of the event are mandatory, as they
/// are for every log type this sender sends.
const WORKMAIL_AUTHENTICATION_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("organization_arn", true),
    ("event_timestamp", true),
    ("user_id", false),
    ("protocol", false),
    ("source_ip", false),
    ("authentication_result", true),
];

/// The record schema of a WorkMail organization's availability-provider logs: one
/// availability lookup against a configured provider and its outcome.
const WORKMAIL_AVAILABILITY_PROVIDER_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("organization_arn", true),
    ("event_timestamp", true),
    ("provider_name", false),
    ("domain", false),
    ("request_type", false),
    ("response_status", true),
];

/// The record schema of a WorkMail organization's mailbox-access logs: one access to one
/// mailbox and the operation performed.
const WORKMAIL_MAILBOX_ACCESS_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("organization_arn", true),
    ("event_timestamp", true),
    ("user_id", false),
    ("mailbox_owner_id", false),
    ("protocol", false),
    ("source_ip", false),
    ("operation", true),
];

/// The record schema of a WorkMail organization's personal-access-token logs: one event in
/// the life of a token.
const WORKMAIL_PERSONAL_ACCESS_TOKEN_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("organization_arn", true),
    ("event_timestamp", true),
    ("user_id", false),
    ("token_id", false),
    ("scope", false),
    ("event_name", true),
];

/// The record schema of an Amazon Q Business application's logs: the application the record
/// belongs to, the instant of the event, the kind of log it was written as and the account it
/// happened in.
///
/// The application and the instant are the envelope this sender attributes its records with, so
/// they are published as optional ([`VENDED_LOG_ENVELOPE_FIELDS`]); the record's own ingestion
/// timestamp is allowed without being delivered by default, as it is for every sender that
/// publishes one ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]). One schema covers both of the log types
/// this sender sends, the way the other senders with several log types of one record publish
/// one schema for them.
const QBUSINESS_FIELDS: &[TemplateField] = &[
    ("timestamp", false),
    ("application_id", false),
    ("event_timestamp", false),
    ("log_type", false),
    ("account_id", false),
];

/// One log type a kind of resource sends, and what a delivery of it may carry.
#[derive(Debug, Clone, Copy)]
pub struct ConfigurationTemplateLogType {
    /// `ConfigurationTemplate$logType` — "which log type this configuration template applies
    /// to", spelled as the `logType` member of `PutDeliverySourceRequest` spells it.
    pub log_type: &'static str,
    /// `ConfigurationTemplate$allowedFields` — "the allowed fields that a caller can use in
    /// the recordFields parameter", in the order `recordFields` restates them
    /// (`CreateDelivery$recordFields` is "the list of record fields to be delivered to the
    /// destination, IN ORDER"), each paired with whether a delivery MUST carry it.
    pub fields: &'static [TemplateField],
    /// `ConfigurationTemplate$s3TablesIntegration` — the datasource name and type of the S3
    /// Tables integration for this log type, for the log types AWS publishes one for, and
    /// `None` for the rest.
    pub s3_tables_integration: Option<(&'static str, &'static str)>,
    /// The allowed fields of this log type a delivery created WITHOUT a record field list does
    /// not carry, as the SENDER publishes them
    /// ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`] where it publishes no list of its own).
    ///
    /// `recordFields` is "the default record fields that will be delivered when a list of record
    /// fields is not provided" — a subset of `allowedFields`, because a field a caller MAY name
    /// is not always one a delivery carries when it names none — and which fields that is, is
    /// decided by the service that sends the record, so it is published per log type rather
    /// than derived here. A mandatory field is delivered whatever this names.
    pub fields_not_delivered_by_default: &'static [&'static str],
    /// Whether a delivery of this log type that WRITES OBJECTS can be written in the columnar
    /// file layout ([`COLUMNAR_OUTPUT_FORMAT`]).
    ///
    /// A file layout is a property of the destination that writes files, but the columnar one
    /// also needs the sender's record to have a column schema to write, so whether it is on
    /// offer is published per log type: a sender that publishes it offers every rendering its
    /// object destination can store, and one that does not offers the rest of them.
    pub columnar_objects: bool,
    /// The delivery destination types the catalogue publishes a template of THIS log type for,
    /// in the order the model's `DeliveryDestinationType` enum declares them
    /// ([`DELIVERY_DESTINATION_TYPE_ORDER`]).
    ///
    /// A template carries "the valid and default values" for delivering one log type to one
    /// kind of destination, so one exists only where the SENDING SERVICE delivers that log type
    /// to that kind of destination at all: a sender that delivers a log type to log groups
    /// alone publishes that one template ([`LOG_GROUP_DELIVERY_ONLY`]), and a caller
    /// enumerating where it may deliver is offered no destination the sender cannot write to.
    /// Which destinations those are is decided by the sending service, so it is published per
    /// log type rather than derived here.
    pub delivery_destination_types: &'static [&'static str],
    /// Whether this log type's record is the SENDING SERVICE'S OWN DOCUMENT, delivered as the
    /// one field that carries it rather than as a row of named fields.
    ///
    /// `allowedOutputFormats` is "the allowed output formats" a delivery of these logs can be
    /// written in, and a rendering is only on offer where it says something about the record: a
    /// record that IS one document has nothing to render it as but the document itself — the
    /// delivered line ([`PLAIN_OUTPUT_FORMAT`]) — so such a log type publishes that rendering
    /// alone, whatever its destination could otherwise store. A record of named fields can be
    /// written in every rendering its destination takes.
    pub document_record: bool,
    /// Whether this log type's record carries a NESTED DOCUMENT among its named fields, so the
    /// only rendering a delivery of it can be written in is the structured one
    /// ([`STRUCTURED_OUTPUT_FORMAT`]).
    ///
    /// A rendering is only on offer where it says something about the record
    /// ([`Self::document_record`]): a record one of whose fields is a document of its own cannot
    /// be written as a line of delimited fields or as a column of a file without losing that
    /// document, so such a log type publishes the structured rendering alone — and with it no
    /// field delimiter, because none of the renderings a delimiter applies to is on offer.
    pub structured_record: bool,
}

/// One row of the catalogue behind `DescribeConfigurationTemplates`: a kind of resource that
/// can send vended logs, and the log types it sends.
#[derive(Debug, Clone, Copy)]
pub struct ConfigurationTemplateSource {
    /// `ConfigurationTemplate$service` — "A string specifying which service this
    /// configuration template applies to", the sending resource's ARN namespace.
    pub service: &'static str,
    /// `ConfigurationTemplate$resourceType` — the kind of resource of that service which
    /// sends the logs.
    pub resource_type: &'static str,
    /// `ConfigurationTemplate$allowedSuffixPathFields` — "the list of variable fields that can
    /// be used in the suffix path of a delivery that delivers to an S3 bucket" of these logs,
    /// as this sender publishes it ([`ACCOUNT_SUFFIX_PATH_FIELDS`]).
    pub suffix_path_fields: &'static [&'static str],
    /// `defaultDeliveryConfigValues.s3DeliveryConfiguration.suffixPath` — the suffix path an
    /// S3 delivery of these logs is given when the request names none. Every variable in it
    /// is one the same template allows, because a default a caller cannot restate is no
    /// default.
    pub s3_suffix_path: &'static str,
    /// The log types this kind of resource sends, one template each per delivery destination
    /// type they can be sent to.
    pub log_types: &'static [ConfigurationTemplateLogType],
}

impl ConfigurationTemplateSource {
    /// The delivery destination types the catalogue publishes a template of `log_type` for, in
    /// the order the model's `DeliveryDestinationType` enum declares them
    /// ([`DELIVERY_DESTINATION_TYPE_ORDER`]): the kinds of destination that RECEIVE the records
    /// a delivery of THAT log type carries
    /// ([`ConfigurationTemplateLogType::delivery_destination_types`]).
    ///
    /// The X-Ray trace destination ([`TRACE_DELIVERY_DESTINATION_TYPE`], the kind
    /// `PutDeliveryDestination` documents as needing no destination configuration) receives the
    /// TRACES a sender vends rather than a record of fields, so it is among the destination types
    /// a log type vended as traces publishes ([`TRACE_DELIVERY_DESTINATION_TYPES`]) and among no
    /// other log type's: what such a delivery carries is the trace
    /// ([`TRACE_RECORD_FIELDS`]), and no rendering of a record applies to it
    /// ([`TRACE_OUTPUT_FORMATS`]).
    pub fn delivery_destination_types(log_type: &ConfigurationTemplateLogType) -> Vec<String> {
        log_type
            .delivery_destination_types
            .iter()
            .map(|destination_type| (*destination_type).to_string())
            .collect()
    }

    /// Every template this row contributes: one per (log type, delivery destination type) pair
    /// it supports, because a template carries "the valid and default values" for delivering
    /// ONE log type to ONE kind of destination.
    pub fn templates(&self) -> Vec<crate::ops::types::ConfigurationTemplate> {
        self.log_types
            .iter()
            .flat_map(|log_type| {
                Self::delivery_destination_types(log_type)
                    .into_iter()
                    .map(|destination_type| self.template(log_type, &destination_type))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// This row's template for one of its log types delivered to one kind of destination.
    ///
    /// The record — `allowedFields`, and the `recordFields` default naming those of them a
    /// delivery carries when it names none — comes from the LOG TYPE, whose sending service
    /// decides what a record carries, except where the destination decides it instead: a
    /// delivery to the X-Ray trace destination carries the trace
    /// ([`TRACE_RECORD_FIELDS`]). The packaging is DERIVED from the two together: what
    /// receives the delivery decides which renderings it can store and whether an S3 object
    /// layout applies, and the log type decides which of those renderings say anything about
    /// its record ([`ConfigurationTemplateLogType::document_record`]).
    fn template(
        &self,
        log_type: &ConfigurationTemplateLogType,
        destination_type: &str,
    ) -> crate::ops::types::ConfigurationTemplate {
        let output_formats: Vec<String> = configuration_template_output_formats(destination_type)
            .into_iter()
            .filter(|format| !log_type.document_record || format == PLAIN_OUTPUT_FORMAT)
            .filter(|format| !log_type.structured_record || format == STRUCTURED_OUTPUT_FORMAT)
            .filter(|format| log_type.columnar_objects || format != COLUMNAR_OUTPUT_FORMAT)
            .collect();
        // Whether this destination receives a RECORD the delivery writes field by field, as
        // against the trace destination, which receives the trace the sender produced.
        let receives_records = destination_type != TRACE_DELIVERY_DESTINATION_TYPE;
        let writes_objects = destination_type == S3_DELIVERY_DESTINATION_TYPE;
        let s3_delivery_configuration =
            writes_objects.then(|| crate::ops::types::S3DeliveryConfiguration {
                suffix_path: Some(self.s3_suffix_path.to_string()),
                enable_hive_compatible_path: Some(CONFIGURATION_TEMPLATE_DEFAULT_HIVE_COMPATIBLE_PATH),
            });
        let field_delimiter =
            receives_records.then(|| CONFIGURATION_TEMPLATE_DEFAULT_FIELD_DELIMITER.to_string());
        // What the delivery carries: the SENDER's record where the destination receives one,
        // and the trace itself where it receives traces.
        let (fields, fields_not_delivered_by_default) = if receives_records {
            (log_type.fields, log_type.fields_not_delivered_by_default)
        } else {
            (TRACE_RECORD_FIELDS, TRACE_FIELDS_NOT_DELIVERED_BY_DEFAULT)
        };
        crate::ops::types::ConfigurationTemplate {
            service: Some(self.service.to_string()),
            log_type: Some(log_type.log_type.to_string()),
            resource_type: Some(self.resource_type.to_string()),
            delivery_destination_type: Some(destination_type.to_string()),
            default_delivery_config_values: Some(
                crate::ops::types::ConfigurationTemplateDeliveryConfigValues {
                    // A delivery created without a field list carries the record the log type
                    // sends, in the order a caller would restate them in, less the fields that
                    // are allowed without being delivered by default
                    // ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]).
                    record_fields: Some(
                        fields
                            .iter()
                            .filter(|(field, mandatory)| {
                                *mandatory || !fields_not_delivered_by_default.contains(field)
                            })
                            .map(|(field, _mandatory)| (*field).to_string())
                            .collect(),
                    ),
                    // The delimiter a delivery is given when the request names none, published
                    // wherever a delimiter applies at all
                    // ([`CONFIGURATION_TEMPLATE_FIELD_DELIMITERS`]).
                    field_delimiter,
                    s3_delivery_configuration,
                },
            ),
            allowed_fields: Some(
                fields
                    .iter()
                    .map(|(field, mandatory)| crate::ops::types::RecordField {
                        name: Some((*field).to_string()),
                        mandatory: Some(*mandatory),
                    })
                    .collect(),
            ),
            allowed_output_formats: Some(output_formats),
            allowed_action_for_allow_vended_logs_delivery_for_resource: Some(format!(
                "{}:{VENDED_LOGS_DELIVERY_ACTION}",
                self.service
            )),
            allowed_field_delimiters: receives_records.then(|| {
                CONFIGURATION_TEMPLATE_FIELD_DELIMITERS
                    .iter()
                    .map(|delimiter| (*delimiter).to_string())
                    .collect()
            }),
            allowed_suffix_path_fields: writes_objects.then(|| {
                self.suffix_path_fields
                    .iter()
                    .map(|field| (*field).to_string())
                    .collect()
            }),
            // The schema of "a configuration that can be set when calling PutDeliverySource":
            // no log type in this catalogue takes one, so none is reported.
            delivery_source_configuration: None,
            s3_tables_integration: log_type.s3_tables_integration.map(|(name, kind)| {
                crate::ops::types::S3TablesIntegration {
                    datasource_name: Some(name.to_string()),
                    datasource_type: Some(kind.to_string()),
                }
            }),
        }
    }
}

/// The `OutputFormat`s a delivery to `destination_type` can be written in, before the log
/// type's own record narrows them ([`ConfigurationTemplateLogType::document_record`],
/// [`ConfigurationTemplateLogType::columnar_objects`]).
///
/// DERIVED from what receives the delivery: a destination that STORES each delivered record as
/// its own item takes the per-record renderings ([`RECORD_OUTPUT_FORMATS`]), one that receives a
/// STREAM of records takes those plus the record as the sender sent it
/// ([`STREAM_OUTPUT_FORMATS`]), a delivery that writes objects takes the per-record renderings
/// plus the file layouts ([`OBJECT_OUTPUT_FORMATS`]), and the trace destination receives the
/// traces themselves, which this service renders in no format at all
/// ([`TRACE_OUTPUT_FORMATS`]).
pub fn configuration_template_output_formats(destination_type: &str) -> Vec<String> {
    let published: &[&str] = if destination_type == TRACE_DELIVERY_DESTINATION_TYPE {
        &TRACE_OUTPUT_FORMATS
    } else if destination_type == S3_DELIVERY_DESTINATION_TYPE {
        &OBJECT_OUTPUT_FORMATS
    } else if destination_type == STREAM_DELIVERY_DESTINATION_TYPE {
        &STREAM_OUTPUT_FORMATS
    } else {
        &RECORD_OUTPUT_FORMATS
    };
    published
        .iter()
        .map(|format| (*format).to_string())
        .collect()
}

/// One log type of a row whose record is a row of NAMED FIELDS, with no S3 Tables integration
/// published for it, whose sender publishes the columnar file layout for its delivered objects
/// and leaves out of a default record field list the fields every such sender does
/// ([`FIELDS_NOT_DELIVERED_BY_DEFAULT`]).
const fn log_type(
    log_type: &'static str,
    fields: &'static [TemplateField],
) -> ConfigurationTemplateLogType {
    ConfigurationTemplateLogType {
        log_type,
        fields,
        s3_tables_integration: None,
        fields_not_delivered_by_default: FIELDS_NOT_DELIVERED_BY_DEFAULT,
        columnar_objects: true,
        document_record: false,
        structured_record: false,
        delivery_destination_types: &DELIVERY_DESTINATION_TYPE_ORDER,
    }
}

/// One log type of a row whose record carries a NESTED DOCUMENT among its named fields, so a
/// delivery of it can be written in the structured rendering alone
/// ([`ConfigurationTemplateLogType::structured_record`]).
const fn log_type_of_structured_records(
    log_type: &'static str,
    fields: &'static [TemplateField],
) -> ConfigurationTemplateLogType {
    ConfigurationTemplateLogType {
        log_type,
        fields,
        s3_tables_integration: None,
        fields_not_delivered_by_default: FIELDS_NOT_DELIVERED_BY_DEFAULT,
        columnar_objects: true,
        document_record: false,
        structured_record: true,
        delivery_destination_types: &DELIVERY_DESTINATION_TYPE_ORDER,
    }
}

/// `base` with the fields its sender does NOT deliver when a delivery names none stated for it,
/// for a sender that leaves out more than the fields every sender does
/// ([`ConfigurationTemplateLogType::fields_not_delivered_by_default`]).
const fn log_type_keeping_back(
    base: ConfigurationTemplateLogType,
    fields_not_delivered_by_default: &'static [&'static str],
) -> ConfigurationTemplateLogType {
    ConfigurationTemplateLogType {
        fields_not_delivered_by_default,
        ..base
    }
}
/// One log type of a row whose record is the SENDING SERVICE'S OWN DOCUMENT, delivered as the
/// one field that carries it ([`ConfigurationTemplateLogType::document_record`]).
const fn log_type_of_document_records(
    log_type: &'static str,
    fields: &'static [TemplateField],
) -> ConfigurationTemplateLogType {
    ConfigurationTemplateLogType {
        log_type,
        fields,
        s3_tables_integration: None,
        fields_not_delivered_by_default: FIELDS_NOT_DELIVERED_BY_DEFAULT,
        columnar_objects: true,
        document_record: true,
        structured_record: false,
        delivery_destination_types: &DELIVERY_DESTINATION_TYPE_ORDER,
    }
}

/// `base` published for the delivery destination types `delivery_destination_types` alone —
/// for a sender that delivers that log type to fewer kinds of destination than the catalogue's
/// default set ([`ConfigurationTemplateLogType::delivery_destination_types`]).
const fn log_type_delivered_to(
    base: ConfigurationTemplateLogType,
    delivery_destination_types: &'static [&'static str],
) -> ConfigurationTemplateLogType {
    ConfigurationTemplateLogType {
        delivery_destination_types,
        ..base
    }
}

/// One log type of a row, with the S3 Tables datasource AWS publishes for it.
const fn log_type_with_s3_tables(
    log_type: &'static str,
    fields: &'static [TemplateField],
    datasource_name: &'static str,
    datasource_type: &'static str,
) -> ConfigurationTemplateLogType {
    ConfigurationTemplateLogType {
        log_type,
        fields,
        s3_tables_integration: Some((datasource_name, datasource_type)),
        fields_not_delivered_by_default: FIELDS_NOT_DELIVERED_BY_DEFAULT,
        columnar_objects: true,
        document_record: false,
        structured_record: false,
        delivery_destination_types: &DELIVERY_DESTINATION_TYPE_ORDER,
    }
}

/// The suffix path an S3 delivery DEFAULTS to for a sender that partitions its delivered
/// objects by TIME ALONE: the Region the delivery is made in, then the hour the object covers.
///
/// A sender publishes the GENERIC variable naming the sending resource among the variables a
/// caller MAY write into a suffix path of its own ([`RESOURCE_ID_SUFFIX_PATH_FIELDS`] and the
/// per-row lists below), which is not the same as the DEFAULT it publishes: a variable offered
/// for a caller to partition by is not one the published default partitions by. A sender whose
/// default names its OWN kind of resource states that default on its row (the distribution, the
/// app, the stage), and so does one that partitions by the day or not at all
/// ([`DAILY_SUFFIX_PATH`], [`NO_SUFFIX_PATH`]).
const DEFAULT_DELIVERY_SUFFIX_PATH: &str = "{region}/{yyyy}/{MM}/{dd}/{HH}/";

/// The suffix path of a sender that publishes NO prefix of its own: delivered objects are
/// written under the prefix the destination itself configures, so the default adds nothing to
/// it.
///
/// `FieldDelimiter` is not the only member whose default is the empty value — a sender that
/// partitions its objects in no way publishes an empty suffix path, and a delivery of its logs
/// reports that rather than a partition this service chose for it.
const NO_SUFFIX_PATH: &str = "";

/// The suffix path an S3 delivery of a sender that partitions its objects by DAY defaults to:
/// the Region the delivery is made in, then the day the object covers.
const DAILY_SUFFIX_PATH: &str = "{region}/{yyyy}/{MM}/{dd}/";

/// The order one log type's templates are published in, one per delivery destination type the
/// catalogue publishes templates for: the order the model's `DeliveryDestinationType` enum
/// DECLARES its values (`smithy_query(query="shape",shape="DeliveryDestinationType")` answers
/// `[S3, CWL, FH, XRAY]`), so a slice of the catalogue opens with the template for the
/// destination that writes objects rather than with whichever spelling sorts first.
///
/// The destination types here are the ones that RECEIVE A RECORD a delivery carries — the
/// bucket that writes objects, the log group that stores each record and the stream that
/// forwards them. The trace destination ([`TRACE_DELIVERY_DESTINATION_TYPE`]) is the fourth
/// value the enum declares and receives the TRACES a sender vends rather than a record, so it is
/// published a template by the log type that is vended as traces and by no other
/// ([`TRACE_DELIVERY_DESTINATION_TYPES`]).
///
/// Every value is one the model names
/// ([`crate::ops::types::DELIVERY_DESTINATION_TYPE_VALUES`]), never a string typed here.
const DELIVERY_DESTINATION_TYPE_ORDER: [&str; 3] = [
    S3_DELIVERY_DESTINATION_TYPE,
    CWL_DELIVERY_DESTINATION_TYPE,
    STREAM_DELIVERY_DESTINATION_TYPE,
];

/// The destination types a log type a sender vends AS TRACES publishes a template for: the three
/// that receive a record of fields, and the X-Ray trace destination that receives the traces
/// themselves, in the order the model's enum declares them.
///
/// A trace delivery is a delivery like any other — `PutDeliveryDestination` names this
/// destination type for "a delivery destination that will receive [...] traces" — so a caller
/// enumerating where it may deliver a sender's traces is offered it, and reads off that template
/// what such a delivery carries ([`TRACE_RECORD_FIELDS`]).
const TRACE_DELIVERY_DESTINATION_TYPES: [&str; 4] = [
    S3_DELIVERY_DESTINATION_TYPE,
    CWL_DELIVERY_DESTINATION_TYPE,
    STREAM_DELIVERY_DESTINATION_TYPE,
    TRACE_DELIVERY_DESTINATION_TYPE,
];

/// The destination types a sender that vends a log type TO THE TRACE DESTINATION ALONE publishes
/// a template for: a resource whose only vended output is its traces is offered no destination
/// that receives records ([`ConfigurationTemplateLogType::delivery_destination_types`]).
const TRACE_DELIVERY_ONLY: [&str; 1] = [TRACE_DELIVERY_DESTINATION_TYPE];

/// The destination types a log type its sender delivers to CloudWatch Logs ALONE publishes a
/// template for: the log group that stores each delivered record, and neither of the two
/// destinations that sender does not write to
/// ([`ConfigurationTemplateLogType::delivery_destination_types`]).
const LOG_GROUP_DELIVERY_ONLY: [&str; 1] = [CWL_DELIVERY_DESTINATION_TYPE];

/// The log type a sender vends AS TRACES, published for every destination its traces can be
/// delivered to ([`TRACE_DELIVERY_DESTINATION_TYPES`]). `fields` is the sender's own record,
/// which is what a destination that receives RECORDS gets; the trace destination gets the trace
/// ([`TRACE_RECORD_FIELDS`]).
const fn trace_log_type(fields: &'static [TemplateField]) -> ConfigurationTemplateLogType {
    log_type_delivered_to(
        log_type(TRACE_LOG_TYPE, fields),
        &TRACE_DELIVERY_DESTINATION_TYPES,
    )
}

/// The log type of a kind of resource whose logs are vended AS TRACES AND NOTHING ELSE, so the
/// one template published for it is the trace destination's ([`TRACE_DELIVERY_ONLY`]).
const fn trace_only_log_type() -> ConfigurationTemplateLogType {
    log_type_delivered_to(
        log_type(TRACE_LOG_TYPE, TRACE_RECORD_FIELDS),
        &TRACE_DELIVERY_ONLY,
    )
}

/// The resources that can send vended logs, the log types each of them sends and the record
/// schema of each — the catalogue `DescribeConfigurationTemplates` reports templates from.
///
/// See this module's own documentation for where the rows come from.
pub const CONFIGURATION_TEMPLATE_SOURCES: &[ConfigurationTemplateSource] = &[
    // DevOps Agent sends the logs of a log-source SUBSCRIPTION and of the AGENT SPACE the
    // subscription belongs to, and the `logType` member's own catalogue names the one type it
    // sends ("For DevOps Agent, the valid value is APPLICATION_LOGS",
    // `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`). The
    // subscription is published FIRST, as this sender publishes it; both kinds of resource send
    // the one record this sender writes ([`AIDEVOPS_FIELDS`]).
    ConfigurationTemplateSource {
        service: "aidevops",
        resource_type: "subscription",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("APPLICATION_LOGS", AIDEVOPS_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "aidevops",
        resource_type: "agent-space",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("APPLICATION_LOGS", AIDEVOPS_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "amplify",
        resource_type: "app",
        suffix_path_fields: &["accountid", "region", "app_id", "yyyy", "MM", "dd", "HH"],
        s3_suffix_path: "{region}/{app_id}/{yyyy}/{MM}/{dd}/{HH}/",
        log_types: &[
            log_type("ACCESS_LOGS", AMPLIFY_ACCESS_FIELDS),
            log_type("WAF_LOGS", WAF_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "apigateway",
        resource_type: "stages",
        suffix_path_fields: &[
            "accountid", "region", "api_id", "stage", "yyyy", "MM", "dd", "HH",
        ],
        s3_suffix_path: "{region}/{api_id}/{stage}/",
        log_types: &[log_type("EXECUTION_LOGS", APIGATEWAY_EXECUTION_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "autoloop",
        resource_type: "subscription",
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("ERROR_LOGS", AUTOLOOP_FIELDS)],
    },
    // Amazon Bedrock Agents sends the logs of an AGENT ALIAS, and the `logType` member's own
    // catalogue names the types it sends ("For Amazon Bedrock Agents, the valid values are
    // APPLICATION_LOGS and EVENT_LOGS",
    // `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`) — so the
    // ALIAS sends no TRACES, and the catalogue publishes no trace template for that kind of
    // resource, to any destination type. The event log is published FIRST, as this sender
    // publishes it.
    ConfigurationTemplateSource {
        service: "bedrock",
        resource_type: "agent-alias",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("EVENT_LOGS", BEDROCK_EVENT_FIELDS),
            // The ALIAS's application logs are the alias's own record
            // ([`BEDROCK_AGENT_ALIAS_APPLICATION_FIELDS`]), not the event document the same
            // sender's event logs carry.
            log_type_keeping_back(
                log_type("APPLICATION_LOGS", BEDROCK_AGENT_ALIAS_APPLICATION_FIELDS),
                BEDROCK_AGENT_ALIAS_FIELDS_NOT_DELIVERED_BY_DEFAULT,
            ),
        ],
    },
    // Amazon Bedrock also vends the TRACES of its agentic streaming resources, and those are
    // delivered to the trace destination ALONE ([`trace_only_log_type`]): such a resource's only
    // vended output is the trace it produces, so a caller enumerating this service finds its
    // trace template between the agent alias's log types and the knowledge base's.
    ConfigurationTemplateSource {
        service: "bedrock",
        resource_type: "agentic-retrieve-stream",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[trace_only_log_type()],
    },
    ConfigurationTemplateSource {
        service: "bedrock",
        resource_type: "knowledge-base",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", BEDROCK_EVENT_FIELDS),
            trace_log_type(BEDROCK_EVENT_FIELDS),
        ],
    },
    // Amazon Bedrock AgentCore sends logs from each kind of resource the `logType` member's own
    // catalogue names (Gateway, Identity, Memory, Payments, Runtime and Tools). The identity
    // resource — the workload identity a call runs under — is published FIRST, as this sender
    // publishes it.
    ConfigurationTemplateSource {
        service: "bedrock-agentcore",
        resource_type: "workload-identity",
        suffix_path_fields: &[
            "accountid",
            "region",
            "workload_identity_id",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", AGENTCORE_FIELDS),
            trace_log_type(AGENTCORE_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "bedrock-agentcore",
        resource_type: "gateway",
        suffix_path_fields: &[
            "accountid",
            "region",
            "gateway_id",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", AGENTCORE_FIELDS),
            trace_log_type(AGENTCORE_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "bedrock-agentcore",
        resource_type: "memory",
        suffix_path_fields: &[
            "accountid",
            "region",
            "memory_id",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", AGENTCORE_FIELDS),
            trace_log_type(AGENTCORE_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "bedrock-agentcore",
        resource_type: "payments",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", AGENTCORE_FIELDS),
            trace_log_type(AGENTCORE_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "bedrock-agentcore",
        resource_type: "runtime",
        suffix_path_fields: &[
            "accountid",
            "region",
            "runtime_id",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", AGENTCORE_FIELDS),
            log_type("USAGE_LOGS", AGENTCORE_FIELDS),
            trace_log_type(AGENTCORE_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "bedrock-agentcore",
        resource_type: "tools",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", AGENTCORE_FIELDS),
            log_type("USAGE_LOGS", AGENTCORE_FIELDS),
            trace_log_type(AGENTCORE_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "cloudfront",
        resource_type: "distribution",
        suffix_path_fields: &[
            "accountid",
            "region",
            "distribution_id",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: "{region}/{distribution_id}/{yyyy}/{MM}/{dd}/{HH}/",
        log_types: &[log_type("ACCESS_LOGS", CLOUDFRONT_ACCESS_FIELDS)],
    },
    // Amazon CodeWhisperer sends the logs of a CUSTOMIZATION, and the `logType` member's own
    // catalogue names the one type it sends ("For Amazon CodeWhisperer, the valid value is
    // EVENT_LOGS", `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
    // It publishes the identifier of that customization both as a suffix path variable and in
    // the default object layout it partitions its delivered objects by. Its record is its own
    // ([`CODEWHISPERER_EVENT_FIELDS`]), it leaves that identifier out of a default record field
    // list, and it publishes no columnar layout for its delivered objects.
    ConfigurationTemplateSource {
        service: "codewhisperer",
        resource_type: "customization",
        suffix_path_fields: &[
            "accountid",
            "region",
            "customization_id",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: "{region}/{customization_id}/{yyyy}/{MM}/{dd}/{HH}/",
        log_types: &[ConfigurationTemplateLogType {
            log_type: "EVENT_LOGS",
            fields: CODEWHISPERER_EVENT_FIELDS,
            s3_tables_integration: None,
            fields_not_delivered_by_default: CODEWHISPERER_FIELDS_NOT_DELIVERED_BY_DEFAULT,
            columnar_objects: false,
            document_record: false,
            structured_record: false,
            delivery_destination_types: &DELIVERY_DESTINATION_TYPE_ORDER,
        }],
    },
    // Amazon VPC Route Server sends the event logs of a route server PEER, and the `logType`
    // member's own catalogue names the one type it sends ("For Amazon VPC Route Server, the
    // valid value is EVENT_LOGS",
    // `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`). The peer is
    // offered the generic resource variable, because this sender publishes no identifier of
    // its own kind ([`RESOURCE_ID_SUFFIX_PATH_FIELDS`]).
    ConfigurationTemplateSource {
        service: "ec2",
        resource_type: "route-server-peer",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("EVENT_LOGS", ROUTE_SERVER_EVENT_FIELDS)],
    },
    // Amazon ECS sends the action logs of a CLUSTER, and the `logType` member's own catalogue
    // names the one type it sends ("For Amazon ECS, the valid value is ACTION_LOGS",
    // `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`). The action
    // itself is a nested document, so a delivery of these logs is written in the structured
    // rendering alone ([`ECS_ACTION_FIELDS`]). Its record names the cluster by its ARN and
    // carries no bare resource id, so this sender publishes no suffix path variable naming the
    // sending resource either ([`ACCOUNT_SUFFIX_PATH_FIELDS`]).
    ConfigurationTemplateSource {
        service: "ecs",
        resource_type: "cluster",
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type_of_structured_records("ACTION_LOGS", ECS_ACTION_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "eks",
        resource_type: "cluster",
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        // An EKS cluster partitions its delivered objects by time alone, under the Region the
        // delivery was made in: the cluster the logs came from is a variable a caller MAY write
        // into a suffix path of its own rather than part of the default this sender publishes.
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        // The CLUSTER's own Auto Mode log types, the load-balancing one first, as this sender
        // publishes them — all of them before the log types its capabilities send.
        log_types: &[
            log_type("AUTO_MODE_LOAD_BALANCING_LOGS", EKS_FIELDS),
            log_type("AUTO_MODE_BLOCK_STORAGE_LOGS", EKS_FIELDS),
            log_type("AUTO_MODE_COMPUTE_LOGS", EKS_FIELDS),
            log_type("AUTO_MODE_IPAM_LOGS", EKS_FIELDS),
        ],
    },
    // The EKS CAPABILITY logs are sent by the capability that writes them rather than by the
    // cluster itself, so each of them is a row of its own kind of resource — the capability —
    // and the catalogue publishes those rows after the cluster's own log types, in the position
    // this sender publishes each (see this module's own documentation on ordering).
    ConfigurationTemplateSource {
        service: "eks",
        resource_type: "argocd",
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type(
                "EKS_CAPABILITY_ARGOCD_COMMITSERVER_LOGS",
                EKS_CAPABILITY_FIELDS,
            ),
            log_type(
                "EKS_CAPABILITY_ARGOCD_APPLICATION_LOGS",
                EKS_CAPABILITY_FIELDS,
            ),
            log_type(
                "EKS_CAPABILITY_ARGOCD_APPLICATIONSET_LOGS",
                EKS_CAPABILITY_FIELDS,
            ),
            log_type(
                "EKS_CAPABILITY_ARGOCD_REPOSERVER_LOGS",
                EKS_CAPABILITY_FIELDS,
            ),
            log_type("EKS_CAPABILITY_ARGOCD_SERVER_LOGS", EKS_CAPABILITY_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "eks",
        resource_type: "ack",
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("EKS_CAPABILITY_ACK_LOGS", EKS_CAPABILITY_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "eks",
        resource_type: "kro",
        suffix_path_fields: EKS_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("EKS_CAPABILITY_KRO_LOGS", EKS_CAPABILITY_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "elasticloadbalancing",
        resource_type: "loadbalancer",
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DAILY_SUFFIX_PATH,
        // The connection log is published FIRST, as this sender publishes it, then the access
        // log and the health-check log of an Application Load Balancer and the access log of a
        // Network Load Balancer.
        log_types: &[
            log_type_with_s3_tables(
                "ALB_CONNECTION_LOGS",
                ALB_CONNECTION_FIELDS,
                "aws_alb",
                "connection",
            ),
            log_type_with_s3_tables("ALB_ACCESS_LOGS", ALB_ACCESS_FIELDS, "aws_alb", "access"),
            log_type("ALB_HEALTH_CHECK_LOGS", ALB_HEALTH_CHECK_FIELDS),
            log_type("NLB_ACCESS_LOGS", NLB_ACCESS_FIELDS),
        ],
    },
    // EventBridge sends these logs from either of two kinds of resource, and partitions its
    // delivered objects by TIME ALONE for both: the subscriber or the event bus the logs came
    // from is a variable a caller MAY write into a suffix path of its own, not part of the
    // default this sender publishes.
    //
    // This sender publishes its templates LOG TYPE first and the kinds of resource that send
    // that log type within it — the error logs of each kind of resource, then the info logs of
    // each — rather than every log type of one resource kind before the next. The order is
    // published data like the rows themselves (see this module's own documentation), so it is
    // stated by the order the rows are written in, one row per (kind of resource, log type) the
    // sender publishes in that position. The newer kind of resource comes first within a log
    // type, for the same reason the newer Security Hub hub resource does: a caller that takes
    // the first template of the service binds its delivery to the kind of resource the service
    // vends from today.
    ConfigurationTemplateSource {
        service: "events",
        resource_type: "subscriber",
        suffix_path_fields: &[
            "accountid",
            "subscriber_name",
            "region",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("ERROR_LOGS", EVENTS_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "events",
        resource_type: "event-bus",
        suffix_path_fields: &[
            "accountid",
            "event_bus_name",
            "region",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("ERROR_LOGS", EVENTS_EVENT_BUS_FIELDS)],
    },
    // EventBridge also vends the TRACES of its newer event-bus resource, delivered to the trace
    // destination ALONE ([`trace_only_log_type`]), so a caller enumerating this service
    // discovers that trace delivery exists for it.
    ConfigurationTemplateSource {
        service: "events",
        resource_type: "event-busv2",
        suffix_path_fields: &[
            "accountid",
            "event_bus_name",
            "region",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[trace_only_log_type()],
    },
    ConfigurationTemplateSource {
        service: "events",
        resource_type: "subscriber",
        suffix_path_fields: &[
            "accountid",
            "subscriber_name",
            "region",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("INFO_LOGS", EVENTS_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "events",
        resource_type: "event-bus",
        suffix_path_fields: &[
            "accountid",
            "event_bus_name",
            "region",
            "yyyy",
            "MM",
            "dd",
            "HH",
        ],
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("INFO_LOGS", EVENTS_EVENT_BUS_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "logs",
        resource_type: "log-group",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("INSIGHTS_QUERY_LOGS", INSIGHTS_QUERY_FIELDS)],
    },
    ConfigurationTemplateSource {
        service: "mediatailor",
        resource_type: "playbackConfiguration",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("AD_DECISION_SERVER_LOGS", MEDIATAILOR_FIELDS),
            log_type("MANIFEST_SERVICE_LOGS", MEDIATAILOR_FIELDS),
            log_type("TRANSCODE_LOGS", MEDIATAILOR_FIELDS),
        ],
    },
    // Amazon Q Business sends the logs of its APPLICATION resource, and the `logType` member's
    // own catalogue names both types it sends ("For Amazon Q, the valid values are EVENT_LOGS
    // and SYNC_JOB_LOGS",
    // `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
    ConfigurationTemplateSource {
        service: "qbusiness",
        resource_type: "application",
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("EVENT_LOGS", QBUSINESS_FIELDS),
            log_type("SYNC_JOB_LOGS", QBUSINESS_FIELDS),
        ],
    },
    ConfigurationTemplateSource {
        service: "s3",
        resource_type: "bucket",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[log_type("S3_SERVER_ACCESS_LOGS", S3_SERVER_ACCESS_FIELDS)],
    },
    // Security Hub sends its findings from EITHER of its two hub resources, which the
    // `logType` member's own catalogue states for this log type: "For the
    // SECURITY_FINDING_LOGS logType, use a wildcard ARN for the hub resource. For AWS Security
    // Hub, use arn:aws:securityhub:us-east-1:111122223333:hub/* and for Amazon Web Services
    // Security Hub, use arn:aws:securityhub:us-east-1:111122223333:hubv2/*"
    // (`smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`). So the
    // catalogue publishes a row per hub resource type, and a caller holding a source over
    // either one finds the templates that apply to it. The newer hub resource is published
    // FIRST, so a caller that takes the first SECURITY_FINDING_LOGS template of the service
    // binds its delivery to the hub resource the service vends findings from today.
    //
    // Security Hub delivers its findings to a LOG GROUP and to neither of the other two kinds
    // of destination ([`LOG_GROUP_DELIVERY_ONLY`]), so each hub resource publishes that one
    // template: there is no object layout and no S3 suffix-path contract to publish for a
    // destination this sender never writes objects to.
    ConfigurationTemplateSource {
        service: "securityhub",
        resource_type: "hubv2",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        // Security Hub publishes no object prefix of its own: a delivery of its findings
        // writes under the prefix its destination configures.
        s3_suffix_path: NO_SUFFIX_PATH,
        log_types: &[log_type_delivered_to(
            log_type_of_document_records("SECURITY_FINDING_LOGS", SECURITY_FINDING_FIELDS),
            &LOG_GROUP_DELIVERY_ONLY,
        )],
    },
    ConfigurationTemplateSource {
        service: "securityhub",
        resource_type: "hub",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: NO_SUFFIX_PATH,
        log_types: &[log_type_delivered_to(
            log_type_of_document_records("SECURITY_FINDING_LOGS", SECURITY_FINDING_FIELDS),
            &LOG_GROUP_DELIVERY_ONLY,
        )],
    },
    ConfigurationTemplateSource {
        service: "ses",
        resource_type: "mailmanager",
        suffix_path_fields: RESOURCE_ID_SUFFIX_PATH_FIELDS,
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type("APPLICATION_LOGS", SES_APPLICATION_FIELDS),
            log_type(
                "TRAFFIC_POLICY_DEBUG_LOGS",
                SES_TRAFFIC_POLICY_DEBUG_FIELDS,
            ),
        ],
    },
    ConfigurationTemplateSource {
        service: "workmail",
        resource_type: "organization",
        suffix_path_fields: ACCOUNT_SUFFIX_PATH_FIELDS,
        // WorkMail partitions its delivered objects by time alone, under the Region the
        // delivery was made in.
        s3_suffix_path: DEFAULT_DELIVERY_SUFFIX_PATH,
        log_types: &[
            log_type_keeping_back(
                log_type("ACCESS_CONTROL_LOGS", WORKMAIL_ACCESS_CONTROL_FIELDS),
                WORKMAIL_ACCESS_CONTROL_FIELDS_NOT_DELIVERED_BY_DEFAULT,
            ),
            log_type("AUTHENTICATION_LOGS", WORKMAIL_AUTHENTICATION_FIELDS),
            log_type(
                "WORKMAIL_AVAILABILITY_PROVIDER_LOGS",
                WORKMAIL_AVAILABILITY_PROVIDER_FIELDS,
            ),
            log_type(
                "WORKMAIL_MAILBOX_ACCESS_LOGS",
                WORKMAIL_MAILBOX_ACCESS_FIELDS,
            ),
            log_type(
                "WORKMAIL_PERSONAL_ACCESS_TOKEN_LOGS",
                WORKMAIL_PERSONAL_ACCESS_TOKEN_FIELDS,
            ),
        ],
    },
];

/// Every configuration template of this service, in the order the catalogue publishes them.
///
/// One enumeration, built from [`CONFIGURATION_TEMPLATE_SOURCES`] on every call, row by row and
/// within a row log type by log type and destination type by destination type (see this
/// module's own documentation): the catalogue is service-managed — no operation creates,
/// updates or deletes a template — so two calls report the same templates in the same order,
/// and that order is what makes `DescribeConfigurationTemplates`'s pagination cursor resume at
/// a position that does not move.
pub fn configuration_templates() -> Vec<crate::ops::types::ConfigurationTemplate> {
    CONFIGURATION_TEMPLATE_SOURCES
        .iter()
        .flat_map(ConfigurationTemplateSource::templates)
        .collect()
}

/// What identifies one configuration template: the four values that distinguish it from every
/// other — its service, log type, resource type and delivery destination type — joined by a
/// character none of them admits (`Service` is `^[\w_-]*$`, `LogType` `^[\w]*$`,
/// `ResourceType` `^[\w-_]*$`, and `DeliveryDestinationType` is an enum of letters).
///
/// It is what a pagination cursor names the position it resumes after, which is a position in
/// the enumeration [`configuration_templates`] publishes rather than an order of its own.
pub fn configuration_template_key(template: &crate::ops::types::ConfigurationTemplate) -> String {
    [
        template.service.as_deref().unwrap_or_default(),
        template.log_type.as_deref().unwrap_or_default(),
        template.resource_type.as_deref().unwrap_or_default(),
        template
            .delivery_destination_type
            .as_deref()
            .unwrap_or_default(),
    ]
    .join("|")
}
