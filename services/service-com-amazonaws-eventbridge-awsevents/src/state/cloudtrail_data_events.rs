// SPDX-License-Identifier: CC0-1.0

//! This service's DATA events: the publication of an event onto an event bus, which
//! CloudTrail records as an event of the `Data` category over the bus it reached.
//!
//! CloudTrail classes the calls of an account in two, and the two reach different readers.
//! The ADMINISTRATION of this service's resources — creating a bus, a rule, an archive or a
//! connection, reading them, changing them, removing them — is a management event, recorded
//! in the account's event history. PUBLISHING an event is not: the call acts on the CONTENTS
//! of one bus rather than on the account's configuration, so it is a data event, and
//!
//! * it is NOT event history ("data events are not logged by default when you create a
//!   trail", and a lookup serves management and Insights events), so no publication appears
//!   in a lookup at all;
//! * it is NOT published onto the default event bus, which carries management events; and
//! * it is delivered to a trail's BUCKET only while one of that trail's event selectors
//!   admits it — which such a selector states by naming the `Data` category and the TYPE of
//!   the resource the call acted on ([`EVENT_BUS_RESOURCE_TYPE`]), and may narrow further by
//!   that resource's ARN.
//!
//! One call is one data event PER BUS it published onto. A request may carry entries for
//! several buses ("the name or ARN of the event bus to receive the event",
//! `PutEventsRequestEntry$EventBusName`, which is per entry), and a trail's selectors are
//! stated per resource — so a trail that logs the data events of ONE bus is delivered the
//! record of what was published onto that bus and learns nothing of what the same call
//! published elsewhere. A record therefore names the one bus it is about, and reports the
//! entries published onto that bus with their own results.
//!
//! So this module is the two things that are THIS service's: what a publication's records
//! REPORT ([`Publication`]) and the delivery of one of them into the account's trails
//! ([`EventBusDataEvents`]). Everything else about the document is the shared recorder's
//! ([`service_common::management_events`]), so a data event of this service reports its
//! caller, its Region and its outcome exactly as a management event of any other service
//! does.
//!
//! The records are BUILT by the handler that served the publication and HELD until the
//! response that answers it exists ([`service_common::data_events::hold_data_events`]), which
//! is the only moment the id the caller was answered under — their `requestID` — is known;
//! the wrapper the service serves the operation behind then delivers them.
//!
//! The account's trail projection the delivery is decided by lives in the SHARED
//! management-event log CloudTrail recomputes whenever a trail is created, reconfigured,
//! started or stopped, and the sessions a caller's temporary credential may belong to live in
//! the shared session directory the token service writes: both are reached through the shared
//! readers ([`service_common::on_behalf_of_calls`]) every recording service uses, so this
//! service reads the one store rather than a copy of it.

use std::sync::Arc;
use std::time::SystemTime;

use ::service_common::data_events::DataEventDelivery;
use ::service_common::management_events::{
    recorded_caller, recorded_member_name, recorded_members, recorded_request_parameters,
    recorded_user_agent, AuditedResource, RecordedSession, ServedApiCall,
};
// The account's shared audit stores: the log CloudTrail projects its logging trails onto and
// the directory the token service writes a minted session into. Reached through the SHARED
// readers every recording service uses, so this service reaches the one store rather than a
// second opinion about it.
use ::service_common::on_behalf_of_calls::{management_event_log, session_audit_directory};
use ::service_common::trail_log_files::DeliveredLogFile;

use crate::ops::types::{PutEventsOutput, PutEventsRequestEntry, PutEventsResultEntry};

/// This service's `eventSource` on a CloudTrail record.
///
/// The model's own answer and not a name assembled here:
/// `smithy_query(query="service_info",model_path="services/service-com-amazonaws-eventbridge-awsevents/smithy-model/com-amazonaws-eventbridge-awsevents.json")`
/// reports `awsService.cloudTrailEventSource: events.amazonaws.com`.
pub const EVENT_SOURCE: &str = "events.amazonaws.com";

/// The type an event bus is named by in a delivered record's `resources` and in an event
/// selector's `resources.type` field: the resource type CloudTrail logs the data events of
/// this service for, spelled as the CloudFormation type of an event bus — the model's own
/// `awsService.cloudFormationName` (`Events`) over the resource this service's data plane
/// acts on.
pub const EVENT_BUS_RESOURCE_TYPE: &str = "AWS::Events::EventBus";

/// Whether a publication only READ state, as the record's `readOnly`: publishing an event
/// onto a bus is a WRITE, so a trail whose selector narrows its data events to reads admits
/// no publication at all.
pub const PUBLICATION_IS_READ_ONLY: bool = false;

/// The modelled members of one published entry, each recorded under the name a CloudTrail
/// document gives it ([`recorded_member_name`]).
const TIME_MEMBER: &str = "Time";
const SOURCE_MEMBER: &str = "Source";
const RESOURCES_MEMBER: &str = "Resources";
const DETAIL_TYPE_MEMBER: &str = "DetailType";
const DETAIL_MEMBER: &str = "Detail";
const EVENT_BUS_NAME_MEMBER: &str = "EventBusName";
const TRACE_HEADER_MEMBER: &str = "TraceHeader";

/// The modelled members of the answer, recorded the same way.
const EVENT_ID_MEMBER: &str = "EventId";
const ERROR_CODE_MEMBER: &str = "ErrorCode";
const ERROR_MESSAGE_MEMBER: &str = "ErrorMessage";
const FAILED_ENTRY_COUNT_MEMBER: &str = "FailedEntryCount";
const ENTRIES_MEMBER: &str = "Entries";

/// What a publication's records report about its outcome.
pub enum Outcome<'a> {
    /// The call was SERVED, answering `output` — the per-entry ingestion receipt, which is
    /// what each record carries as its `responseElements` for the entries it is about.
    Served(&'a PutEventsOutput),
    /// The call was REFUSED, with the error code and the sentence its caller was answered
    /// with: CloudTrail records a failed call too, so an audit pipeline can tell a refused
    /// publication from one that never happened.
    Refused {
        /// The wire error code the caller saw, which the record carries as `errorCode`.
        code: &'a str,
        /// The sentence that went with it, as `errorMessage`.
        message: &'a str,
        /// Whether the PERMISSION CHECK stopped the call before the request was acted on.
        /// Such a call records no parameters at all ([`recorded_request_parameters`]): its
        /// record says that a caller asked for something it may not do, not what the refused
        /// request held.
        stopped_at_authorization: bool,
    },
}

/// One publication, as its records report the request: the buses it reached and, per bus, the
/// entries published onto it.
///
/// Built from the request BEFORE it is routed, because the entries are consumed by the
/// routing that follows; held until the handler knows what the call answered, which is when
/// the records can be built ([`Publication::hold`]).
#[derive(Debug, Clone)]
pub struct Publication {
    /// The operation's modelled name, as each record's `eventName`.
    event_name: &'static str,
    /// The Region the call was served in, which is the Region the records belong to and so
    /// the Region a single-Region trail delivers them in.
    aws_region: String,
    /// One per bus the call published onto, in the order the request's entries first named
    /// them.
    buses: Vec<PublishedBus>,
}

/// What one bus of a publication carries: the bus itself and the entries published onto it.
#[derive(Debug, Clone)]
struct PublishedBus {
    /// The bus's ARN, which is the resource its record names and what a selector's
    /// `resources.ARN` field selects the record by.
    arn: String,
    /// The POSITIONS of the request's entries that named this bus, which are the positions of
    /// their results in the answer: "for each record, the index of the response element is
    /// the same as the index in the request array" (`PutEventsResponse$Entries`).
    positions: Vec<usize>,
    /// Those entries, as the record's `requestParameters`.
    entries: Vec<::serde_json::Value>,
}

impl Publication {
    /// Read the `entries` published in `region` as the records of this call will report them,
    /// each with the POSITION it holds in the request.
    ///
    /// The bus of each entry is read the way routing reads it ([`super::effective_bus_name`]),
    /// so an entry naming a bus by ARN, by name, or not at all — which publishes onto the
    /// account's default bus — is grouped onto the one bus the event reached. The position is
    /// taken rather than counted here because the caller decides WHICH entries of the request
    /// are API calls of the account at all, and a record's response is read off the answer by
    /// the position of the entry it is about.
    #[must_use]
    pub fn of<'a>(
        event_name: &'static str,
        region: &str,
        entries: impl IntoIterator<Item = (usize, &'a PutEventsRequestEntry)>,
    ) -> Self {
        let mut buses: Vec<PublishedBus> = Vec::new();
        for (position, entry) in entries {
            let arn = super::event_bus_arn(
                region,
                &super::effective_bus_name(entry.event_bus_name.as_deref()),
            );
            let recorded = recorded_entry(entry);
            match buses.iter_mut().find(|bus| bus.arn == arn) {
                Some(bus) => {
                    bus.positions.push(position);
                    bus.entries.push(recorded);
                }
                None => buses.push(PublishedBus {
                    arn,
                    positions: vec![position],
                    entries: vec![recorded],
                }),
            }
        }
        Self {
            event_name,
            aws_region: region.to_string(),
            buses,
        }
    }

    /// Build this publication's records — one per bus it published onto — and hold them until
    /// the response that answers them exists.
    ///
    /// The LAST thing the handler does, on every path out of it: a refused publication is
    /// recorded as much as a served one, carrying the code and the sentence its caller was
    /// answered with. `served_at` is the instant the call was served, which is each record's
    /// `eventTime` and the minute its log file is named for.
    pub fn hold<Eng: Send + Sync + 'static>(
        &self,
        engine: &Eng,
        parts: &::http::request::Parts,
        outcome: &Outcome<'_>,
        served_at: SystemTime,
    ) {
        let caller = recorded_caller(parts);
        let session = recorded_session(engine, caller.access_key_id.as_deref());
        let (error_code, error_message, stopped_at_authorization) = match outcome {
            Outcome::Served(_) => (None, None, false),
            Outcome::Refused {
                code,
                message,
                stopped_at_authorization,
            } => (
                Some((*code).to_string()),
                Some((*message).to_string()),
                *stopped_at_authorization,
            ),
        };
        let records: Vec<ServedApiCall> = self
            .buses
            .iter()
            .map(|bus| ServedApiCall {
                event_name: self.event_name.to_string(),
                event_source: EVENT_SOURCE.to_string(),
                aws_region: self.aws_region.clone(),
                read_only: PUBLICATION_IS_READ_ONLY,
                access_key_id: caller.access_key_id.clone(),
                user_name: session
                    .as_ref()
                    .map_or_else(|| caller.user_name.clone(), |session| session.user_name.clone()),
                principal_type: session.as_ref().map_or_else(
                    || caller.principal_type.to_string(),
                    |session| session.principal_type.clone(),
                ),
                // The unique id of the IAM entity a LONG-TERM credential speaks for is IAM's
                // to mint and this service resolves none, so the record's own rule states it;
                // a session's principal id is the session's, and the account's session
                // directory holds it.
                principal_id: session.as_ref().map(|session| session.principal_id.clone()),
                // A publication is made with an AWS credential or with none: no external
                // provider authenticates the principal of this call.
                identity_provider: None,
                // The caller made this call itself.
                invoked_by: None,
                session: session.clone(),
                account_id: super::account_id().to_string(),
                user_agent: recorded_user_agent(parts),
                // The transport the recorded call arrived over, read off the very request
                // that was served.
                transport: ::service_common::recorded_transport::recorded_transport(parts),
                // The ONE bus this record is about, which is what a selector selects it by.
                resources: vec![AuditedResource::new(EVENT_BUS_RESOURCE_TYPE, bus.arn.clone())],
                request_parameters: recorded_request_parameters(
                    recorded_members([(
                        recorded_member_name(ENTRIES_MEMBER).as_str(),
                        ::serde_json::json!(bus.entries),
                    )]),
                    stopped_at_authorization,
                ),
                response_elements: match outcome {
                    Outcome::Served(output) => Some(recorded_results(output, &bus.positions)),
                    Outcome::Refused { .. } => None,
                },
                // Nothing beside the parameters: a record reports the bus the publication
                // reached through the event's own `Resources`.
                additional_event_data: None,
                error_code: error_code.clone(),
                error_message: error_message.clone(),
            })
            .collect();
        ::service_common::data_events::hold_data_events(records, served_at);
    }
}

/// One published `entry` as a record's `requestParameters` reports it: the members it carried,
/// each under the name a CloudTrail document gives it, and nothing for a member it left out.
///
/// Every member is recorded as the request sent it, the published document included: this
/// model declares no member of a published entry `@sensitive`
/// (`smithy_query(query="shape",shape="PutEventsRequestEntry",model_path="services/service-com-amazonaws-eventbridge-awsevents/smithy-model/com-amazonaws-eventbridge-awsevents.json")`),
/// so nothing of it is withheld from the account's own trail.
#[must_use]
pub fn recorded_entry(entry: &PutEventsRequestEntry) -> ::serde_json::Value {
    recorded_members([
        (
            recorded_member_name(TIME_MEMBER).as_str(),
            ::serde_json::json!(entry.time.as_ref().and_then(recorded_timestamp)),
        ),
        (
            recorded_member_name(SOURCE_MEMBER).as_str(),
            ::serde_json::json!(entry.source),
        ),
        (
            recorded_member_name(RESOURCES_MEMBER).as_str(),
            ::serde_json::json!(entry.resources),
        ),
        (
            recorded_member_name(DETAIL_TYPE_MEMBER).as_str(),
            ::serde_json::json!(entry.detail_type),
        ),
        (
            recorded_member_name(DETAIL_MEMBER).as_str(),
            ::serde_json::json!(entry.detail),
        ),
        (
            recorded_member_name(EVENT_BUS_NAME_MEMBER).as_str(),
            ::serde_json::json!(entry.event_bus_name),
        ),
        (
            recorded_member_name(TRACE_HEADER_MEMBER).as_str(),
            ::serde_json::json!(entry.trace_header),
        ),
    ])
}

/// One entry's `Time` as a record spells a timestamp: the RFC 3339 form the member is
/// documented in ("the time stamp of the event, per RFC3339"), or nothing for a value that
/// cannot be rendered in it.
fn recorded_timestamp(at: &::aws_smithy_types::DateTime) -> Option<String> {
    at.fmt(::aws_smithy_types::date_time::Format::DateTime).ok()
}

/// What a served publication answered FOR the entries at `positions`, as a record's
/// `responseElements`: how many of them failed and the receipt of each — the `EventId` of one
/// that was ingested, and the code and sentence of one that was not.
///
/// A record reports the answer to the part of the call it is about, so the count is of the
/// entries it carries: an entry published onto another bus is reported by that bus's own
/// record and by no other.
#[must_use]
pub fn recorded_results(output: &PutEventsOutput, positions: &[usize]) -> ::serde_json::Value {
    let answered: Vec<&PutEventsResultEntry> = positions
        .iter()
        .filter_map(|position| output.entries.as_ref().and_then(|rows| rows.get(*position)))
        .collect();
    let failed = answered
        .iter()
        .filter(|row| row.error_code.is_some())
        .count();
    let entries: Vec<::serde_json::Value> = answered
        .iter()
        .map(|row| {
            recorded_members([
                (
                    recorded_member_name(EVENT_ID_MEMBER).as_str(),
                    ::serde_json::json!(row.event_id),
                ),
                (
                    recorded_member_name(ERROR_CODE_MEMBER).as_str(),
                    ::serde_json::json!(row.error_code),
                ),
                (
                    recorded_member_name(ERROR_MESSAGE_MEMBER).as_str(),
                    ::serde_json::json!(row.error_message),
                ),
            ])
        })
        .collect();
    recorded_members([
        (
            recorded_member_name(FAILED_ENTRY_COUNT_MEMBER).as_str(),
            ::serde_json::json!(failed),
        ),
        (
            recorded_member_name(ENTRIES_MEMBER).as_str(),
            ::serde_json::json!(entries),
        ),
    ])
}

/// The SESSION a call's temporary credential belongs to, for a call made with one.
///
/// Read from the account's own session directory in the shared engine — the store the
/// minting service wrote it to — so a publication made with a role session is recorded as
/// that session. `None` for a long-term credential, for an unsigned call, and for a session
/// this account never minted.
fn recorded_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    access_key_id: Option<&str>,
) -> Option<RecordedSession> {
    let access_key_id = access_key_id?;
    session_audit_directory(engine)
        .and_then(|directory| directory.lock().session(access_key_id).cloned())
}

/// What this service contributes to the delivery of one of its data events: the log files
/// the account's trails deliver it as.
///
/// Holds the shared engine — the trail projection the delivery is decided by lives in the
/// log that engine carries — so it is generic over the engine type exactly as the service
/// is.
pub struct EventBusDataEvents<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> EventBusDataEvents<Eng> {
    /// Build the deliverer from the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> DataEventDelivery for EventBusDataEvents<Eng> {
    fn delivered(
        &self,
        call: ServedApiCall,
        served_at: SystemTime,
        answered_as: &str,
    ) -> Vec<DeliveredLogFile> {
        let Some(log) = management_event_log(&*self.engine) else {
            // Not silent: an undelivered data event leaves no trace in the account's trail
            // by definition, so it leaves one here instead.
            ::tracing::warn!(
                operation = call.event_name,
                "the engine carries no management-event log: the publication was served \
                 with no trail able to deliver it"
            );
            return Vec::new();
        };
        // Nothing is RECORDED: a data event is not event history, so the log is only asked
        // which of the account's trails deliver this record. The guard is BOUND rather than
        // used as a temporary: a local is released before the handle it borrows, which a
        // temporary at the end of this block would not be.
        let delivering = log.lock();
        delivering.data_event_log_files(call, served_at, answered_as)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One entry naming `event_bus_name`, as a request carries one.
    fn entry(event_bus_name: Option<&str>) -> PutEventsRequestEntry {
        PutEventsRequestEntry {
            source: Some("com.example.app".to_string()),
            detail_type: Some("a published event".to_string()),
            detail: Some(r#"{"key":"value"}"#.to_string()),
            event_bus_name: event_bus_name.map(ToString::to_string),
            ..PutEventsRequestEntry::default()
        }
    }

    /// The Region every case below publishes in.
    const REGION: &str = "us-east-1";

    /// RULE: a publication is one data event per BUS it reached, each naming that bus by its
    /// ARN under the event-bus resource type and reporting the entries published onto it.
    #[test]
    fn a_publication_is_one_record_per_bus_it_reached() {
        let default_bus = super::super::event_bus_arn(REGION, "default");
        let named_bus = super::super::event_bus_arn(REGION, "orders");
        let other_bus = super::super::event_bus_arn(REGION, "billing");
        // The cases differ along how many entries the request carried, along how each one
        // addressed its bus (by name, by ARN, or not at all), and along how many distinct
        // buses the request reached.
        //
        /// One case: its name, the entries the request carried, and the records they are
        /// expected to make — each the bus's ARN and the positions of its entries.
        type BusCase = (
            &'static str,
            Vec<PutEventsRequestEntry>,
            Vec<(String, Vec<usize>)>,
        );
        let cases: Vec<BusCase> = vec![
            (
                "one entry naming no bus at all",
                vec![entry(None)],
                vec![(default_bus.clone(), vec![0])],
            ),
            (
                "one entry naming a bus by name",
                vec![entry(Some("orders"))],
                vec![(named_bus.clone(), vec![0])],
            ),
            (
                "one entry naming a bus by ARN",
                vec![entry(Some(&named_bus))],
                vec![(named_bus.clone(), vec![0])],
            ),
            (
                "an entry naming an empty bus member",
                vec![entry(Some(""))],
                vec![(default_bus.clone(), vec![0])],
            ),
            (
                "two entries onto the same bus",
                vec![entry(Some("orders")), entry(Some(&named_bus))],
                vec![(named_bus.clone(), vec![0, 1])],
            ),
            (
                "three entries onto three buses",
                vec![
                    entry(Some("orders")),
                    entry(None),
                    entry(Some("billing")),
                ],
                vec![
                    (named_bus.clone(), vec![0]),
                    (default_bus.clone(), vec![1]),
                    (other_bus.clone(), vec![2]),
                ],
            ),
            (
                "entries interleaved over two buses",
                vec![
                    entry(Some("orders")),
                    entry(Some("billing")),
                    entry(Some("orders")),
                ],
                vec![
                    (named_bus.clone(), vec![0, 2]),
                    (other_bus.clone(), vec![1]),
                ],
            ),
            ("no entry at all", Vec::new(), Vec::new()),
        ];
        for (case, entries, expected) in cases {
            let publication =
                Publication::of("PutEvents", REGION, entries.iter().enumerate());
            let actual: Vec<(String, Vec<usize>)> = publication
                .buses
                .iter()
                .map(|bus| (bus.arn.clone(), bus.positions.clone()))
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected one record per bus {expected:?}, got {actual:?}"
            );
            for bus in &publication.buses {
                assert_eq!(
                    bus.entries.len(),
                    bus.positions.len(),
                    "case {case:?}: a record reports the entries published onto its own bus, \
                     got {:?} for {:?}",
                    bus.entries,
                    bus.positions
                );
            }
        }
    }

    /// RULE: a record's parameters report the members the entry carried, under the names a
    /// CloudTrail document gives them, and nothing for a member it left out.
    #[test]
    fn a_recorded_entry_reports_the_members_it_carried() {
        let at = ::aws_smithy_types::DateTime::from_secs(1_793_000_000);
        let mut timed = entry(Some("orders"));
        timed.time = Some(at);
        timed.resources = Some(vec![
            "arn:aws:ec2:us-east-1:000000000000:instance/i-1".to_string()
        ]);
        timed.trace_header = Some("Root=1-00000000-000000000000000000000000".to_string());
        // The cases differ along which members the entry carried.
        let cases: Vec<(&str, PutEventsRequestEntry, ::serde_json::Value)> = vec![
            (
                "an entry carrying every member",
                timed,
                ::serde_json::json!({
                    "time": "2026-10-26T07:33:20Z",
                    "source": "com.example.app",
                    "resources": ["arn:aws:ec2:us-east-1:000000000000:instance/i-1"],
                    "detailType": "a published event",
                    "detail": r#"{"key":"value"}"#,
                    "eventBusName": "orders",
                    "traceHeader": "Root=1-00000000-000000000000000000000000",
                }),
            ),
            (
                "an entry carrying the required members alone",
                entry(None),
                ::serde_json::json!({
                    "source": "com.example.app",
                    "detailType": "a published event",
                    "detail": r#"{"key":"value"}"#,
                }),
            ),
            (
                "an entry carrying nothing at all",
                PutEventsRequestEntry::default(),
                ::serde_json::json!({}),
            ),
        ];
        for (case, entry, expected) in cases {
            let actual = recorded_entry(&entry);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }

    /// One answered result row.
    fn result(event_id: Option<&str>, error: Option<(&str, &str)>) -> PutEventsResultEntry {
        PutEventsResultEntry {
            event_id: event_id.map(ToString::to_string),
            error_code: error.map(|(code, _)| code.to_string()),
            error_message: error.map(|(_, message)| message.to_string()),
        }
    }

    /// RULE: a record reports the receipt the caller was answered with FOR the entries it is
    /// about — their own results, and how many of them failed.
    #[test]
    fn recorded_results_report_the_receipt_of_the_entries_the_record_is_about() {
        let answered = PutEventsOutput {
            failed_entry_count: 1,
            entries: Some(vec![
                result(Some("00000000-0000-0000-0000-000000000001"), None),
                result(None, Some(("InvalidArgument", "Detail is required"))),
                result(Some("00000000-0000-0000-0000-000000000003"), None),
            ]),
        };
        // The cases differ along which of the answered rows a record carries.
        let cases: Vec<(&str, PutEventsOutput, Vec<usize>, ::serde_json::Value)> = vec![
            (
                "the one ingested entry of this bus",
                answered.clone(),
                vec![0],
                ::serde_json::json!({
                    "failedEntryCount": 0,
                    "entries": [{"eventId": "00000000-0000-0000-0000-000000000001"}],
                }),
            ),
            (
                "the one failed entry of this bus",
                answered.clone(),
                vec![1],
                ::serde_json::json!({
                    "failedEntryCount": 1,
                    "entries": [{
                        "errorCode": "InvalidArgument",
                        "errorMessage": "Detail is required",
                    }],
                }),
            ),
            (
                "two entries of this bus, one of them failed",
                answered.clone(),
                vec![1, 2],
                ::serde_json::json!({
                    "failedEntryCount": 1,
                    "entries": [
                        {
                            "errorCode": "InvalidArgument",
                            "errorMessage": "Detail is required",
                        },
                        {"eventId": "00000000-0000-0000-0000-000000000003"},
                    ],
                }),
            ),
            (
                "an answer carrying no row at all",
                PutEventsOutput::default(),
                vec![0],
                ::serde_json::json!({"failedEntryCount": 0, "entries": []}),
            ),
        ];
        for (case, output, positions, expected) in cases {
            let actual = recorded_results(&output, &positions);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }
}
