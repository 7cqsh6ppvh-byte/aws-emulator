// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every call it serves is recorded as a management event of
//! `cost-optimization-hub.amazonaws.com`, where CloudTrail reports it — the account's event
//! history of the administration of its Cost Optimization Hub enrollment, preferences and
//! recommendations.
//!
//! Every control-plane call of an account is a management event, which makes the recording a
//! property of SERVING a call and not of any one operation — so it is not written per handler
//! here. The shared wrapper ([`service_common::audited_operation`]) is handed the
//! deserialized input before the handler runs, the handler's own `Result` after, and the
//! rendered response last, and this module is only what THIS service contributes to each
//! record:
//!
//! * its `eventSource` ([`EVENT_SOURCE`]);
//! * the Region and the account the call was served for;
//! * the session a call's temporary credential belongs to, so a call made with a role session
//!   is attributed to that session and to the role that issued it;
//! * the record of a call this service's PERMISSION CHECK refused ahead of the operation,
//!   which the shared wrapper never sees ([`record_refused_at_authorization`]); and
//! * which operations REPORT state and which CHANGE it — the one fact a record cannot read
//!   off a request, so it is stated per operation in [`audited_table`].
//!
//! Every request this service serves reaches that table, because it is the routing table this
//! service's definition answers with
//! ([`service_common::audited_operation::AuditedDefinition`]), so no request can be served by
//! a path that records nothing.
//!
//! Two kinds of answer are NOT records, both for the shared wrapper's own reason — event
//! history is the record of the calls an account's APIs actually SERVED:
//!
//! * a call the scaffold refused as not implemented (answered 501), which reached no handler;
//! * a request refused before any handler ran — a body that does not deserialize, or a member
//!   outside a modelled constraint, which this service answers in its own structured
//!   `ValidationException` ([`crate::service::InModelledEnvelope`]) without the typed call a
//!   record is built from ever happening.
//!
//! A refusal the AUTHORIZATION gate answers is not one of those: the call was made to this
//! account's API and this API answered it, so it is recorded — with the authorization layer's
//! own code and without the parameters it was never dispatched with
//! ([`record_refused_at_authorization`]). A failure a HANDLER answered is a dispatched call,
//! so its record carries that fault shape's own name and the parameters it carried; the two
//! are told apart by WHICH LAYER answered rather than by the shape or the status, which a
//! handler of this service may answer with too.
//!
//! The request id each record carries as its `requestID` is the id the CALLER was answered
//! under: the shared wrapper names the request on the rendered response and writes that same
//! value, so a client holding a response finds the record of that very call
//! (`crate::service`, "Naming the request a response answers").

use std::sync::Arc;

use service_common::audited_operation::{AuditedService, AuditedTable, CallKind};
use service_common::management_events::{
    recorded_caller, recorded_request_parameters, recorded_user_agent, ManagementEventLog,
    RecordedSession, ServedApiCall,
};
use service_common::on_behalf_of_calls::{management_event_log, session_audit_directory};
use smithy_server_runtime::{OperationContext, OperationRoutingTable, PreDispatchProtocol};

use super::authorization::Authorized;

/// The `eventSource` every record of this service carries: its endpoint prefix in
/// CloudTrail's `<prefix>.amazonaws.com` form, where the prefix is
/// `awsService.endpointPrefix` (`smithy_query(query="service_info")`:
/// `cost-optimization-hub`).
pub const EVENT_SOURCE: &str = "cost-optimization-hub.amazonaws.com";

/// The Region a call is recorded in when the request carries no SigV4 credential scope to
/// read one from: the Region this service's single endpoint is pinned to.
const DEFAULT_REGION: &str = "us-east-1";

/// The `errorCode` a record of a call this service's PERMISSION CHECK refused carries.
///
/// Such a call is reported under the code the denial itself carries — the one AWS answers an
/// unauthorized caller of any service under — rather than under the name of the exception
/// shape the caller was answered with ([`super::authorization::ACCESS_DENIED_CODE`]): what the
/// record states is that a principal asked for an action it may not perform, which is not a
/// fault of this API. A failure a HANDLER of this service answered keeps that shape's own
/// name, whatever its status, because such a call WAS dispatched.
pub(crate) const RECORDED_ACCESS_DENIED_CODE: &str = "AccessDenied";

/// The envelope a pre-dispatch failure of one of this service's operations renders in: this
/// service speaks `awsJson1_0` (`smithy_query(query="service_info")` reports the one protocol
/// `awsJson1_0`), which is the same value the generated per-operation shim passes.
pub(crate) const JSON_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::Json {
    content_type: "application/x-amz-json-1.0",
    // The awsJson families convey the error type in the body's `__type`, not in a header.
    errortype_header: false,
};

/// The Region this request is served in: the SigV4 credential scope's Region, falling back to
/// [`DEFAULT_REGION`] for an unsigned request.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail reads — so it is generic over the engine type exactly as the service is.
#[derive(Debug)]
pub struct CostOptimizationHubAudit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> CostOptimizationHubAudit<Eng> {
    /// Build the recorder from the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The account's log in that engine, or `None` for an engine that carries none.
    fn log(&self) -> Option<::engine::ServiceState<ManagementEventLog>> {
        management_event_log(&*self.engine)
    }
}

impl<Eng: Send + Sync + 'static> AuditedService for CostOptimizationHubAudit<Eng> {
    fn record(
        &self,
        call: ServedApiCall,
        answered_as: &str,
    ) -> Option<::service_common::api_call_events::DeliveredApiCall> {
        let Some(log) = self.log() else {
            // Not silent: an unrecorded call leaves no trace in the log by definition, so it
            // leaves one here instead.
            ::tracing::warn!(
                operation = call.event_name,
                "the engine carries no management-event log: the call was served unrecorded"
            );
            return None;
        };
        // The record, and the event the account's CloudTrail fans out for it while a trail of
        // the Region is logging calls of its kind; publishing it is the wrapper's. The guard
        // is BOUND rather than used as a temporary: a local is released before the handle it
        // borrows, which a temporary at the end of this block would not be.
        let mut recording = log.lock();
        recording.record_delivered(
            call,
            ::std::time::SystemTime::now(),
            answered_as.to_string(),
        )
    }

    fn recorded_session(&self, access_key_id: &str) -> Option<RecordedSession> {
        session_of(&*self.engine, access_key_id)
    }

    fn event_source(&self) -> &'static str {
        EVENT_SOURCE
    }

    fn region(&self, ctx: &OperationContext<'_>) -> String {
        // The Region the call was served in, read off the request the way this service reads
        // it everywhere else.
        request_region(ctx.parts())
    }

    fn account_id(&self) -> String {
        crate::state::caller_account_id().to_string()
    }

    fn sensitive_members(&self) -> &'static [&'static str] {
        // This service's model declares no `@sensitive` member at all, so no value a request
        // or a response carries is one its records withhold.
        &[]
    }

    // The pairs CloudTrail reports in an event's `Resources` are not invented here: a record
    // naming a resource nothing resolved would be reported to a lookup by `ResourceName` as
    // fact. This service's model declares no resource shape and its operations address no
    // resource of its own by ARN — a call names the enrollment, the preferences or the
    // recommendations of the account itself — so a record of one carries the call, its
    // parameters and its outcome, and no resource list.
}

/// The session the credential `access_key_id` belongs to, read off the account's SESSION
/// directory in the shared engine: the sessions the token service minted, each keyed by the
/// access key id it was minted under, which is what lets a record of a call made with one name
/// the session it was made by — the role that issued it included.
///
/// Both that directory and the log above are reached through the SHARED accessors
/// ([`service_common::on_behalf_of_calls`]) rather than through a field of this service's own
/// state: CloudTrail reports the management calls of every service, and the service that MINTS
/// a session is not the service that records the calls made with it, so every recorder reaches
/// one log and one directory rather than a copy of each.
fn session_of<Eng: Send + Sync + 'static>(
    engine: &Eng,
    access_key_id: &str,
) -> Option<RecordedSession> {
    session_audit_directory(engine)
        .and_then(|directory| directory.lock().session(access_key_id).cloned())
}

/// Record the call the authorization gate REFUSED before the operation ran, as a management
/// event of this service.
///
/// Such a call reached no handler, so the shared wrapper never sees it — and it is still a call
/// this account's API answered, which is what event history holds. The record carries the
/// authorization layer's own code ([`RECORDED_ACCESS_DENIED_CODE`]) with the message the caller
/// was answered with, and NO `requestParameters`: those report what a call that was authorized
/// and dispatched carried, and this one was neither
/// ([`service_common::management_events::recorded_request_parameters`]).
///
/// The record is HELD rather than written, exactly as the wrapper holds its own: it names the
/// request by the id the CALLER was answered under, and that id exists only once the response
/// has been rendered. The layer every audited row of this service is served behind takes it
/// from there, writes it with that id and makes the deliveries the account's CloudTrail makes
/// for it. Called as the LAST thing before the refusal is answered, with nothing awaited in
/// between, which is what that hand-off rests on.
pub(crate) fn record_refused_at_authorization<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    operation: &str,
    kind: CallKind,
    message: &str,
) {
    let caller = recorded_caller(ctx.parts());
    let session = caller
        .access_key_id
        .as_deref()
        .and_then(|access_key_id| session_of(engine, access_key_id));
    ::service_common::audited_operation::hold_management_event(ServedApiCall {
        event_name: operation.to_string(),
        event_source: EVENT_SOURCE.to_string(),
        aws_region: request_region(ctx.parts()),
        // A refused write is recorded as a write, exactly as the write itself would have been:
        // `readOnly` is the OPERATION's own property and not the outcome's.
        read_only: matches!(kind, CallKind::Reporting),
        access_key_id: caller.access_key_id,
        user_name: session
            .as_ref()
            .map_or(caller.user_name, |session| session.user_name.clone()),
        principal_type: session.as_ref().map_or_else(
            || caller.principal_type.to_string(),
            |session| session.principal_type.clone(),
        ),
        // The unique id of the IAM entity a LONG-TERM credential speaks for is IAM's to mint,
        // and this service resolves none, so such a record leaves it out rather than naming a
        // principal nothing resolves. A session's own principal id is the session's, and the
        // directory holds it.
        principal_id: session.as_ref().map(|session| session.principal_id.clone()),
        // A call signed with an AWS credential was authenticated by this account, not by an
        // external provider.
        identity_provider: None,
        // The refused caller made the call itself.
        invoked_by: None,
        session,
        account_id: crate::state::caller_account_id().to_string(),
        user_agent: recorded_user_agent(ctx.parts()),
        // The transport the refused call arrived over, read off the very request that was
        // refused: a record of a refusal states it exactly as a served call's record does.
        transport: ::service_common::recorded_transport::recorded_transport(ctx.parts()),
        // A record of a call of this service names no resource (see the note in the
        // `AuditedService` impl above), and a call stopped at the permission check addressed
        // nothing the gate resolved either.
        resources: Vec::new(),
        request_parameters: recorded_request_parameters(::serde_json::Value::Null, true),
        response_elements: None,
        additional_event_data: None,
        error_code: Some(RECORDED_ACCESS_DENIED_CODE.to_string()),
        error_message: Some(message.to_string()),
    });
}

/// A call that only REPORTS state, as the rows of [`audited!`] name that kind.
const fn reports() -> CallKind {
    CallKind::Reporting
}

/// A call that CHANGES the account's resources, as the rows of [`audited!`] name that kind.
const fn mutates() -> CallKind {
    CallKind::Mutating
}

/// Serve one operation of this service audited, as a call of the stated kind: `reports` for an
/// operation that only REPORTS state, `mutates` for one that CHANGES the account's enrollment
/// or preferences — which is the event's `readOnly`, and what a lookup can filter on.
///
/// Each row is served behind TWO wrappers, both OUTSIDE the audited call so the record it
/// writes reports the operation's own input and output. Outermost is this service's
/// authorization gate ([`Authorized`]), because IAM decides a call before the service looks at
/// what the request named; a call it refuses reaches neither the envelope below it nor the
/// handler, and is recorded by [`record_refused_at_authorization`] instead. Inside it sits this
/// service's structured-refusal envelope ([`crate::service::InModelledEnvelope`]), so a request
/// a modelled input constraint refuses is answered in this service's own `ValidationException`.
macro_rules! audited {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident => $kind:ident ),* $(,)?
    ) => {{
        $(
            {
                let for_iam = ::std::sync::Arc::clone($engine);
                $table.serve_behind(
                    crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                    $kind(),
                    move |audited, _pre_dispatch| {
                        Authorized::new(
                            stringify!($operation),
                            for_iam,
                            $kind(),
                            ::std::boxed::Box::new(super::InModelledEnvelope::new(audited))
                                as ::std::boxed::Box<dyn ::smithy_server_runtime::ErasedOperation>,
                        )
                    },
                );
            }
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine and
/// served behind the audit recorder.
///
/// EVERY one is here — the eight operations `smithy_query(query="digest")` lists — so an
/// operation is auditable, and authorized, because this service serves it and not because
/// someone remembered to add it.
///
/// The kind per row is the operation's own documented semantics
/// (`smithy_query(query="digest")`): `reports` for the readers, which "return", "retrieve" or
/// "list" what the account already holds and change none of it, and `mutates` for the two
/// operations that "update" it — the enrollment opt-in and opt-out, and the account's savings
/// preferences.
pub fn audited_table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let recorder = Arc::new(CostOptimizationHubAudit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(recorder, JSON_ENVELOPE);
    audited!(
        table, engine,
        get_preferences::GetPreferences => reports,
        get_recommendation::GetRecommendation => reports,
        list_efficiency_metrics::ListEfficiencyMetrics => reports,
        list_enrollment_statuses::ListEnrollmentStatuses => reports,
        list_recommendation_summaries::ListRecommendationSummaries => reports,
        list_recommendations::ListRecommendations => reports,
        update_enrollment_status::UpdateEnrollmentStatus => mutates,
        update_preferences::UpdatePreferences => mutates,
    );
    table.finish()
}
