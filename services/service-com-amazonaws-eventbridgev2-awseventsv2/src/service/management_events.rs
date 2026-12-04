// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every control-plane call it serves — served and REFUSED
//! alike — is a management event of `eventsv2.amazonaws.com`, recorded in the account's
//! event history where CloudTrail's `LookupEvents` reads it.
//!
//! Every control-plane API call of an account is a management event, read-only calls
//! included, which makes the recording a property of SERVING a call and not of any one
//! operation — so it is not written per handler: an operation that records its own call
//! records the same facts as its neighbour, and an operation nobody remembered to edit
//! records nothing at all. The shared wrapper ([`service_common::audited_operation`]) is
//! handed the deserialized input before the handler runs, the handler's own `Result` after,
//! and the rendered response last; this module is only what THIS service contributes to each
//! record:
//!
//! * its `eventSource` ([`EVENT_SOURCE`]);
//! * the Region the call was signed for and the account it was served for;
//! * the request and response members whose values its records WITHHOLD
//!   ([`SENSITIVE_MEMBERS`]); and
//! * which operations REPORT state and which CHANGE it, which this model states itself
//!   ([`records_read_only`]).
//!
//! The table below is the one this service's definition ROUTES from
//! ([`service_common::audited_operation::AuditedDefinition`]), so every request that reaches
//! a modelled operation of this service — including one handed on by the input-validation
//! front door ([`super::validation`]), which delegates to the definition's own table — is
//! served by a path that records it.
//!
//! Three classes of call are deliberately NOT event history here:
//!
//! * a call this emulator has not implemented, which answers 501 and is dropped by the
//!   wrapper, because event history is the record of the calls an account's APIs actually
//!   served;
//! * a request the front door refuses before any handler runs (a member outside a modelled
//!   constraint), which reached no operation to be dispatched with its parameters; and
//! * `PutEvents` and `PutRawEvents`, which act on the CONTENTS of an event bus rather than
//!   on the account's configuration: CloudTrail classes a publication onto a bus as a DATA
//!   event, which is never event history and reaches a trail's bucket alone. They are served
//!   unaudited for that reason, and their delivery as data events is its own concern.
//!
//! # What bounds the recording
//!
//! Every served call appends ONE record to the account's log, so the log is a store a caller
//! can grow per request. It is not this module's to bound and it is bounded where it lives:
//! `service_common::management_events` caps it twice over on its WRITE path — by count
//! (`MAX_RECORDED_EVENTS`, oldest dropped first) and by age (`EVENT_RETENTION`, the 90-day
//! window `LookupEvents` serves) — so a caller looping on any write of this service cannot
//! grow it without end. What one record itself holds is capped there too, and the values a
//! record must not carry at all are [`SENSITIVE_MEMBERS`] below.

use std::sync::Arc;

use service_common::audited_operation::{AuditedService, AuditedTable, CallKind};
use service_common::management_events::{ManagementEventLog, RecordedSession, ServedApiCall};
use smithy_server_runtime::{
    ErasedOperation, Operation, OperationContext, OperationRoutingTable, PreDispatchProtocol,
};

/// The `eventSource` every record of this service carries.
///
/// Model-derived: this service's shape declares no `cloudTrailEventSource`, and its
/// `awsService.endpointPrefix` is `eventsv2` (`smithy_query(query="service_info")`), which
/// CloudTrail stamps on an event in its `<endpointPrefix>.amazonaws.com` form. It is NOT the
/// EventBridge endpoint's `events.amazonaws.com`: the two APIs share one SigV4 signing name
/// and are separate event sources, so a client auditing this endpoint's calls filters a
/// lookup on this value.
pub const EVENT_SOURCE: &str = "eventsv2.amazonaws.com";

/// The members this service's records carry CloudTrail's redaction literal for instead of
/// the value the call carried.
///
/// Each name is one this model marks `@sensitive` at every member it reaches, so a record
/// cannot disclose a value the serving API itself withholds. Read off the model
/// (`smithy_query(query="closure",
/// operation="CreateEventSource,UpdateEventSource,RotateWebhookCredentials")` and
/// `smithy_query(query="shape",
/// shape="Filter,Transformer,InvokeConfiguration,UpdateInvokeConfiguration,PutEventsRequestEntry,PutRawEventsRequestEntry")`):
///
/// * `Pattern` — an event pattern a filter or a source configuration selects with
///   (`EventPattern`, `@sensitive`);
/// * `JsonataConfiguration` — a subscriber's transformer expression;
/// * `LambdaParameters`, `SqsParameters`, `SnsParameters`, `KinesisParameters`,
///   `StepFunctionsParameters`, `HttpParameters`, `UniversalTargetParameters`,
///   `EventBusV2Parameters`, `MskParameters` — the per-target invocation parameters, each
///   `@sensitive` on both the create and the update shape;
/// * `SecretValue`, `Password`, `StaticTokenSecretValue`, `BasicHttpPassword`,
///   `HmacSecretValue` — a webhook's credential material (`WebhookSecretValue`);
/// * `WebhookUrl` — the webhook address a source reports, which carries its own secret path;
/// * `Detail` and `Data` — a published event's payload.
///
/// The set is by member NAME, and every member of these names in this model is `@sensitive`,
/// so it holds for every operation carrying one: the secret on a create and the same secret
/// on an update are both withheld, at whatever depth the record's walk reaches it.
pub const SENSITIVE_MEMBERS: &[&str] = &[
    "BasicHttpPassword",
    "Data",
    "Detail",
    "EventBusV2Parameters",
    "HmacSecretValue",
    "HttpParameters",
    "JsonataConfiguration",
    "KinesisParameters",
    "LambdaParameters",
    "MskParameters",
    "Password",
    "Pattern",
    "SecretValue",
    "SnsParameters",
    "SqsParameters",
    "StaticTokenSecretValue",
    "StepFunctionsParameters",
    "UniversalTargetParameters",
    "WebhookUrl",
];

/// Whether the record of a call to `operation` reports it as having only REPORTED state.
///
/// MODEL-DERIVED: an operation's `@readonly` trait is the one statement of this, and it is
/// not the same as the operation's name reading like a read. Source:
/// `smithy_query(query="operation", operation=…)` reports `readonly: true` for exactly these
/// nine operations of this model and for no other.
pub(crate) fn records_read_only(operation: &str) -> bool {
    matches!(
        operation,
        "DescribeEventBus"
            | "DescribeEventSource"
            | "DescribeSubscriber"
            | "GetResourcePolicy"
            | "ListEventBuses"
            | "ListEventSources"
            | "ListResourcePolicies"
            | "ListSubscribers"
            | "ListTagsForResource"
    )
}

/// The kind of call the shared table serves one operation as, from the model's own trait.
fn call_kind(operation: &str) -> CallKind {
    if records_read_only(operation) {
        CallKind::Reporting
    } else {
        CallKind::Mutating
    }
}

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail's `LookupEvents` reads — so it is generic over the engine type exactly as the
/// service is.
pub struct EventsV2Audit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> EventsV2Audit<Eng> {
    /// Build the recorder from the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The account's log in that engine, or `None` for an engine that carries none.
    ///
    /// The SHARED reading ([`service_common::on_behalf_of_calls::management_event_log`]), so
    /// a call recorded here lands in the very log CloudTrail's own reader holds.
    fn log(&self) -> Option<::engine::ServiceState<ManagementEventLog>> {
        ::service_common::on_behalf_of_calls::management_event_log(&*self.engine)
    }
}

impl<Eng: Send + Sync + 'static> AuditedService for EventsV2Audit<Eng> {
    fn record(
        &self,
        call: ServedApiCall,
        answered_as: &str,
    ) -> Option<::service_common::api_call_events::DeliveredApiCall> {
        let Some(log) = self.log() else {
            // Not silent: an unrecorded call leaves no trace in event history by
            // definition, so it leaves one here instead.
            ::tracing::warn!(
                operation = call.event_name,
                "the engine carries no management-event log: the call was served unrecorded"
            );
            return None;
        };
        // The record, and the event the account's CloudTrail fans out for it while a trail
        // of the Region is logging calls of its kind; publishing it is the wrapper's. The
        // guard is BOUND rather than used as a temporary: a local is released before the
        // handle it borrows, which a temporary at the end of this block would not be.
        let mut recording = log.lock();
        recording.record_delivered(
            call,
            ::std::time::SystemTime::now(),
            answered_as.to_string(),
        )
    }

    fn event_source(&self) -> &'static str {
        EVENT_SOURCE
    }

    fn region(&self, ctx: &OperationContext<'_>) -> String {
        // The Region the call was served in, read off the request the way every handler of
        // this service reads it: a bus, a subscriber and an event source are one account's
        // in one Region, so a record belongs to the Region its call was signed for.
        crate::state::request_region(ctx)
    }

    fn account_id(&self) -> String {
        ::engine::emulator_account_id().to_string()
    }

    // `resources` is the shared recorder's default: none. The pairs CloudTrail reports in an
    // event's `Resources` name a resource by ARN, and a record naming a resource nothing
    // resolved would be reported to a lookup by `ResourceName` as fact — so a record of a
    // call to this service carries the call, its parameters and its outcome, and no resource
    // list.

    fn sensitive_members(&self) -> &'static [&'static str] {
        SENSITIVE_MEMBERS
    }

    fn recorded_session(&self, access_key_id: &str) -> Option<RecordedSession> {
        // The account's own session directory, so a call made with a role session is
        // recorded as that session — and as the role that issued it: the shared store the
        // minting service wrote it to.
        ::service_common::on_behalf_of_calls::session_audit_directory(&*self.engine)
            .and_then(|directory| directory.lock().session(access_key_id).cloned())
    }
}

/// The envelope a pre-dispatch failure of one of this service's operations renders in: this
/// service speaks `rpcv2Cbor` (`smithy_query(query="service_info")`), which is the same value
/// the generated per-operation shim passes.
const CBOR_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::RpcV2Cbor;

/// Serve one operation of this service AUDITED, as a call of the kind the model's own
/// `@readonly` trait makes it.
macro_rules! audited {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident ),* $(,)?
    ) => {{
        $(
            $table.serve(
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                call_kind(<crate::ops::$module::$operation<Eng> as Operation>::NAME),
            );
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine: the
/// control-plane calls served behind the audit recorder, and the two publications served as
/// they always were.
///
/// EVERY one is here, the ones this emulator has not implemented included: a stub answers
/// 501 and the wrapper records nothing for it, so an operation implemented later is
/// auditable the moment it serves a call rather than when someone remembers to add it. The
/// table is what the service's definition routes from, so a key missing from it would be a
/// request this service could no longer serve at all.
pub(super) fn audited_table<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let recorder = Arc::new(EventsV2Audit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(recorder, CBOR_ENVELOPE);
    audited!(
        table, engine,
        create_event_bus::CreateEventBus,
        create_event_source::CreateEventSource,
        create_subscriber::CreateSubscriber,
        delete_event_bus::DeleteEventBus,
        delete_event_source::DeleteEventSource,
        delete_resource_policy::DeleteResourcePolicy,
        delete_subscriber::DeleteSubscriber,
        describe_event_bus::DescribeEventBus,
        describe_event_source::DescribeEventSource,
        describe_subscriber::DescribeSubscriber,
        get_resource_policy::GetResourcePolicy,
        list_event_buses::ListEventBuses,
        list_event_sources::ListEventSources,
        list_resource_policies::ListResourcePolicies,
        list_subscribers::ListSubscribers,
        list_tags_for_resource::ListTagsForResource,
        put_resource_policy::PutResourcePolicy,
        revoke_resource::RevokeResource,
        rotate_webhook_credentials::RotateWebhookCredentials,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_event_bus::UpdateEventBus,
        update_event_source::UpdateEventSource,
        update_subscriber::UpdateSubscriber,
    );
    let mut table = table.finish();
    // The two publications: a call on the CONTENTS of a bus is a CloudTrail data event, so
    // neither is event history and neither is recorded here (see the module docs). They are
    // filed as the generated operations they have always been, from the same shared engine,
    // so this table still holds every key the protocol can resolve.
    table.add_operation(
        <crate::ops::put_events::PutEvents<Eng> as Operation>::NAME,
        Box::new(crate::ops::put_events::PutEvents::new(Arc::clone(engine)))
            as Box<dyn ErasedOperation>,
    );
    table.add_operation(
        <crate::ops::put_raw_events::PutRawEvents<Eng> as Operation>::NAME,
        Box::new(crate::ops::put_raw_events::PutRawEvents::new(Arc::clone(
            engine,
        ))) as Box<dyn ErasedOperation>,
    );
    table
}
