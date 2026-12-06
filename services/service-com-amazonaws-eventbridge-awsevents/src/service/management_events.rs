// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every control-plane call it serves — served and REFUSED
//! alike — is a management event of `events.amazonaws.com`, recorded in the account's event
//! history where CloudTrail's `LookupEvents` reads it.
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
//!   ([`masked_members`]);
//! * how a record of a REFUSED call classifies that refusal ([`OPAQUE_ERROR_CODE`]) — this
//!   control plane hands CloudTrail one opaque code for every failure instead of the
//!   modelled exception its caller was answered with; and
//! * which operations REPORT state and which CHANGE it — the one fact a record cannot read
//!   off a request, so it is stated per operation in [`audited_table`].
//!
//! Every request this service claims for a modelled operation reaches that table, because it
//! is the table its definition answers `Service::override_operation` from, so no such request
//! can be served by a path that records nothing. The audited call sits INSIDE this service's
//! own refusal wrapper (`super::QuotingSubmittedValues`), so a record reports the operation's
//! own input and output whatever that wrapper does to the rendered response.
//!
//! Two classes of call are deliberately NOT event history here:
//!
//! * a call this emulator has not implemented, which answers 501 and is dropped by the
//!   wrapper, because event history is the record of the calls an account's APIs actually
//!   served; and
//! * `PutEvents`, which acts on the CONTENTS of an event bus rather than on the account's
//!   configuration: CloudTrail classes it as a DATA event, which is never event history and
//!   reaches a trail's bucket alone (`crate::state::cloudtrail_data_events`). It is served
//!   through that channel, unchanged, where the service's table is built.
//!
//! # What bounds the recording
//!
//! Every served call appends ONE record to the account's log, so the log is a store a caller
//! can grow per request. It is not this module's to bound and it is bounded where it lives:
//! `service_common::management_events` caps it twice over on its WRITE path — by count
//! (`MAX_RECORDED_EVENTS`, oldest dropped first) and by age (`EVENT_RETENTION`, the 90-day
//! window `LookupEvents` serves) — so a caller looping on any EventBridge write cannot grow
//! it without end. What one record itself holds is capped there too, and the values a record
//! must not carry at all are [`masked_members`] below.

use std::sync::Arc;

use service_common::audited_operation::{
    AuditedRefusal, AuditedService, AuditedTable, CallKind,
};
use service_common::management_events::{
    ManagementEventLog, RecordedSession, ServedApiCall, WithheldFromRecord,
};
use smithy_server_runtime::{OperationContext, OperationRoutingTable, PreDispatchProtocol};

/// The `eventSource` every record of this service carries.
///
/// The model's own answer and not a name assembled here:
/// `smithy_query(query="service_info")` reports
/// `awsService.cloudTrailEventSource: events.amazonaws.com` — the same
/// `<endpointPrefix>.amazonaws.com` form CloudTrail stamps on every event.
pub const EVENT_SOURCE: &str = "events.amazonaws.com";

/// The members whose values a record of ANY call of this service withholds.
///
/// Each name is one this model marks `@sensitive` at every member it reaches, so a record
/// cannot disclose a value the serving API itself withholds. Read off the model
/// (`smithy_query(query="shape",
/// shape="CreateConnectionApiKeyAuthRequestParameters,CreateConnectionBasicAuthRequestParameters,CreateConnectionOAuthClientRequestParameters")`):
///
/// * `ApiKeyValue` — "The value for the API key to use for authorization"
///   (`AuthHeaderParametersSensitive`);
/// * `Password` — the password of a Basic-authorized connection (same shape);
/// * `ClientSecret` — the client secret of an OAuth-authorized connection (same shape).
///
/// The set is by member NAME, so it holds for every operation carrying a member of that
/// name — the secret on a create and the same secret on an update are both withheld.
pub const SENSITIVE_MEMBERS: &[&str] = &["ApiKeyValue", "ClientSecret", "Password"];

/// The members a record of a CONNECTION write withholds: the three above, plus the `Value`
/// of each additional header, query-string and body parameter a connection carries.
///
/// `Value` is stated per operation rather than for the service, because the same member NAME
/// is a secret on one shape and not on another: it targets the `@sensitive`
/// `HeaderValueSensitive` / `QueryStringValueSensitive` / `SensitiveString` on
/// `ConnectionHeaderParameter`, `ConnectionQueryStringParameter` and
/// `ConnectionBodyParameter`, and the plain `TagValue`-like `Tag$Value` everywhere a tag
/// travels (`smithy_query(query="shape",
/// shape="ConnectionHeaderParameter,ConnectionQueryStringParameter,ConnectionBodyParameter,Tag")`).
/// Withholding it for the whole service would blank the tag values a record of a tag write
/// reports; withholding it nowhere would disclose a connection's secret parameters into
/// event history. The two operations whose input reaches a connection parameter are
/// `CreateConnection` and `UpdateConnection` (through `AuthParameters`), so the wider set is
/// theirs.
const CONNECTION_SECRET_MEMBERS: &[&str] =
    &["ApiKeyValue", "ClientSecret", "Password", "Value"];

/// The members whose values the record of a call to `operation` WITHHOLDS.
fn masked_members(operation: &str) -> &'static [&'static str] {
    match operation {
        "CreateConnection" | "UpdateConnection" => CONNECTION_SECRET_MEMBERS,
        _ => SENSITIVE_MEMBERS,
    }
}

/// The `errorCode` event history carries for a call this control plane REFUSED.
///
/// This API hands CloudTrail an opaque classification of its failures rather than the
/// modelled exception its caller was answered with: the caller reads the exception the model
/// declares for the operation, while the record of that very call reports this one code for
/// it. So a client keying a detective control on `errorCode` buckets every refusal of this
/// endpoint together here, and tells a refusal apart from an accepted call — which records no
/// `errorCode` at all — rather than by the exception's name.
///
/// A record's `errorCode` is modelled nowhere (no Smithy trait states it), so this is a fact
/// about the serving API and is stated here, for this event source alone: the v2 bus API is a
/// second event source whose records propagate the modelled exception, which is the shared
/// recorder's own default.
const OPAQUE_ERROR_CODE: &str = "UnknownError";

/// The `errorMessage` that goes with [`OPAQUE_ERROR_CODE`]: the one sentence the
/// classification carries, fixed text in which nothing of the refused request appears — the
/// caller's own sentence, which does name what it asked for, stays on the wire where the
/// caller read it.
const OPAQUE_ERROR_MESSAGE: &str = "An unknown error occurred";

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail's `LookupEvents` reads — so it is generic over the engine type exactly as the
/// service is.
pub struct EventBridgeAudit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> EventBridgeAudit<Eng> {
    /// Build the recorder from the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The account's log in that engine, or `None` for an engine that carries none.
    ///
    /// The SHARED reading ([`service_common::on_behalf_of_calls::management_event_log`]) —
    /// the same one this service's data-event delivery asks for the account's trails — so a
    /// call recorded here lands in the very log CloudTrail's own reader holds.
    fn log(&self) -> Option<::engine::ServiceState<ManagementEventLog>> {
        ::service_common::on_behalf_of_calls::management_event_log(&*self.engine)
    }
}

impl<Eng: Send + Sync + 'static> AuditedService for EventBridgeAudit<Eng> {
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
        // this service reads it: an event bus, a rule and a connection are one account's in
        // one Region, so a record belongs to the Region its call was signed for.
        crate::state::request_region(ctx.parts())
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
        // The names that are a secret wherever they occur; the per-OPERATION set below
        // ([`Self::withheld_from`]) is what the walk over one call's members is given.
        SENSITIVE_MEMBERS
    }

    fn withheld_from(&self, operation: &str) -> WithheldFromRecord<'static> {
        WithheldFromRecord {
            redacted: masked_members(operation),
            omitted: &[],
            redacted_as: None,
        }
    }

    fn recorded_refusal(&self, refusal: AuditedRefusal<'_>) -> (String, String) {
        // Every refusal this endpoint records, whatever operation answered it and whatever
        // exception the caller read: this control plane propagates none of them into event
        // history ([`OPAQUE_ERROR_CODE`]).
        let _ = refusal;
        (
            OPAQUE_ERROR_CODE.to_string(),
            OPAQUE_ERROR_MESSAGE.to_string(),
        )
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
/// service speaks `awsJson1_1` (`smithy_query(query="service_info")`), which is the same
/// value the generated per-operation shim passes.
const JSON_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::Json {
    content_type: "application/x-amz-json-1.1",
    // The awsJson families convey the error type in the body's `__type`, not in a header.
    errortype_header: false,
};

/// A call that only REPORTS state, as the table's rows name that kind.
const fn reports() -> CallKind {
    CallKind::Reporting
}

/// A call that CHANGES the account's resources.
const fn mutates() -> CallKind {
    CallKind::Mutating
}

/// Serve one operation of this service audited, as a call of the stated kind — `reports` for
/// an operation that only REPORTS state, `mutates` for one that CHANGES the account's
/// resources, which is the event's `readOnly` and what a lookup can filter on — with the
/// audited call served INSIDE this service's own refusal wrapper, so a refusal of a
/// collection member still states the collection the request carried and a record still
/// reports the operation's own input and output.
macro_rules! audited {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident => $kind:ident ),* $(,)?
    ) => {{
        $(
            $table.serve_behind(
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                $kind(),
                |audited, _pre_dispatch| super::QuotingSubmittedValues::new(audited),
            );
        )*
    }};
}

/// Every modelled operation of this service except the publication, each constructed from
/// the shared engine and served behind the audit recorder.
///
/// EVERY one is here, the ones this emulator has not implemented included: a stub answers
/// 501 and the wrapper records nothing for it, so an operation implemented later is
/// auditable the moment it serves a call rather than when someone remembers to add it.
///
/// The kind per row is the operation's own semantics, which is the only statement of it this
/// model offers — it marks no operation `@readonly`
/// (`smithy_query(query="operation",operation="DescribeRule,ListRules,ListTagsForResource")`
/// reports no such trait): `reports` for the `Describe*`, `List*` readers and for
/// `TestEventPattern`, which "Tests whether the specified event pattern matches the provided
/// event" and changes nothing the account holds, and `mutates` for every operation that
/// creates, changes, enables, disables, attaches, detaches, starts, cancels or removes
/// something the account then holds.
///
/// `PutEvents` is not a row: a publication onto an event bus is the one call of this service
/// CloudTrail classes as a DATA event of that bus ("AWS::Events::EventBus — PutEvents"),
/// which is never event history, so it is served through its own delivery channel where this
/// table is assembled (see the module docs). `PutPartnerEvents` is not that call — no data
/// event type names it — so it is a management event like every other row.
pub(super) fn audited_table<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let recorder = Arc::new(EventBridgeAudit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(recorder, JSON_ENVELOPE);
    audited!(
        table, engine,
        activate_event_source::ActivateEventSource => mutates,
        cancel_replay::CancelReplay => mutates,
        create_api_destination::CreateApiDestination => mutates,
        create_archive::CreateArchive => mutates,
        create_connection::CreateConnection => mutates,
        create_endpoint::CreateEndpoint => mutates,
        create_event_bus::CreateEventBus => mutates,
        create_partner_event_source::CreatePartnerEventSource => mutates,
        deactivate_event_source::DeactivateEventSource => mutates,
        deauthorize_connection::DeauthorizeConnection => mutates,
        delete_api_destination::DeleteApiDestination => mutates,
        delete_archive::DeleteArchive => mutates,
        delete_connection::DeleteConnection => mutates,
        delete_endpoint::DeleteEndpoint => mutates,
        delete_event_bus::DeleteEventBus => mutates,
        delete_partner_event_source::DeletePartnerEventSource => mutates,
        delete_rule::DeleteRule => mutates,
        describe_api_destination::DescribeApiDestination => reports,
        describe_archive::DescribeArchive => reports,
        describe_connection::DescribeConnection => reports,
        describe_endpoint::DescribeEndpoint => reports,
        describe_event_bus::DescribeEventBus => reports,
        describe_event_source::DescribeEventSource => reports,
        describe_partner_event_source::DescribePartnerEventSource => reports,
        describe_replay::DescribeReplay => reports,
        describe_rule::DescribeRule => reports,
        disable_rule::DisableRule => mutates,
        enable_rule::EnableRule => mutates,
        list_api_destinations::ListApiDestinations => reports,
        list_archives::ListArchives => reports,
        list_connections::ListConnections => reports,
        list_endpoints::ListEndpoints => reports,
        list_event_buses::ListEventBuses => reports,
        list_event_sources::ListEventSources => reports,
        list_partner_event_source_accounts::ListPartnerEventSourceAccounts => reports,
        list_partner_event_sources::ListPartnerEventSources => reports,
        list_replays::ListReplays => reports,
        list_rule_names_by_target::ListRuleNamesByTarget => reports,
        list_rules::ListRules => reports,
        list_tags_for_resource::ListTagsForResource => reports,
        list_targets_by_rule::ListTargetsByRule => reports,
        put_partner_events::PutPartnerEvents => mutates,
        put_permission::PutPermission => mutates,
        put_rule::PutRule => mutates,
        remove_permission::RemovePermission => mutates,
        remove_targets::RemoveTargets => mutates,
        start_replay::StartReplay => mutates,
        tag_resource::TagResource => mutates,
        test_event_pattern::TestEventPattern => reports,
        untag_resource::UntagResource => mutates,
        update_api_destination::UpdateApiDestination => mutates,
        update_archive::UpdateArchive => mutates,
        update_connection::UpdateConnection => mutates,
        update_endpoint::UpdateEndpoint => mutates,
        update_event_bus::UpdateEventBus => mutates,
    );
    // The one row served behind one more wrapper: the refusals this service words ITSELF
    // about a `PutTargets` target's members — the KEYS of its maps, its path parameters and
    // the parameter BLOCK its own resource can have no use for — are answered AHEAD of the
    // framework's constraint walk, in the order this API answers them, because that walk
    // would otherwise refuse the request before any of them is reached (see
    // [`super::target_parameter_block_gate`]). The audited call stays innermost, inside this
    // service's own refusal wrapper, exactly as every row above is served: a record still
    // reports the operation's own input and output, and a refusal of a collection member
    // still states the collection the request carried.
    table.serve_behind(
        crate::ops::put_targets::PutTargets::new(Arc::clone(engine)),
        mutates(),
        |audited, _pre_dispatch| {
            super::target_parameter_block_gate::StatingTheRefusalsThisServiceWordsItself::new(
                super::QuotingSubmittedValues::new(audited),
            )
        },
    );
    table.finish()
}
