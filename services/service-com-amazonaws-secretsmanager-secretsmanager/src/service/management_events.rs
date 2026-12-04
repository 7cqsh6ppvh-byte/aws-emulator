// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every call it serves — answered and REFUSED alike — is a
//! management event of `secretsmanager.amazonaws.com`, recorded in the account's event
//! history where CloudTrail's `LookupEvents` reads it.
//!
//! Every control-plane API call of an account is a management event — event history holds
//! the management calls of every service whether or not a trail exists, read-only calls
//! included — which makes the recording a property of SERVING a call and not of any one
//! operation. So it is not written per handler: the shared wrapper
//! ([`service_common::audited_operation`]) is handed the deserialized input before the
//! handler runs, the handler's own `Result` after, and the rendered response last, and this
//! module is only what THIS service contributes to each record:
//!
//! * its `eventSource` ([`EVENT_SOURCE`]), which the model itself states
//!   (`smithy_query(query="service_info")` — `awsService.cloudTrailEventSource`);
//! * the Region the call was served in and the account it was served for;
//! * the members whose values its records do not carry at all ([`OMITTED_MEMBERS`]);
//! * the session a call's temporary credential belongs to, so a call made with a role
//!   session is attributed to that session and to the role that issued it; and
//! * which operations REPORT state and which CHANGE it — the one fact a record cannot read
//!   off a request, so it is stated per operation in [`audited_table`].
//!
//! Every request this service serves reaches that table, because it is the routing table
//! this service's definition answers with
//! ([`service_common::audited_operation::AuditedDefinition`], nested inside this service's
//! authentication-refusal wrapper) and the table `Service::override_operation` resolves
//! from — so no request can be served by a path that records nothing. Each row is the
//! audited operation served behind [`super::StatedPerOperation`], with the audited call
//! INSIDE, so this service still words a refused request the way it words it and a record
//! still reports the operation's own input and outcome.
//!
//! A call this emulator has not implemented answers 501 and is NOT recorded: the wrapper
//! drops it, because event history is the record of the calls an account's APIs actually
//! served. Neither is a request refused before any handler ran — a body that does not
//! deserialize, a member outside a modelled constraint, an authentication refusal — which is
//! answered without the typed call a record is built from ever happening.
//!
//! # What bounds the recording
//!
//! Every served call appends ONE record to the account's log, so the log is a store a caller
//! can grow per request. It is not this module's to bound and it is bounded where it lives:
//! `service_common::management_events` caps it twice over on its WRITE path — by count
//! (`MAX_RECORDED_EVENTS`, oldest dropped first) and by age (`EVENT_RETENTION`, the 90-day
//! window `LookupEvents` serves) — so a caller looping on any call of this service cannot
//! grow it without end. What one record itself holds is capped there too, and the values a
//! record must not carry at all are [`OMITTED_MEMBERS`] below.

use std::sync::Arc;

use ::service_common::audited_operation::{AuditedService, AuditedTable, CallKind};
use ::service_common::management_events::{ManagementEventLog, RecordedSession, ServedApiCall};
use ::smithy_server_runtime::{OperationContext, OperationRoutingTable, PreDispatchProtocol};

use super::StatedPerOperation;

/// This service's model-derived half, routing through the AUDITED operations — the shared
/// wrapper every recording service uses, re-exported under the name this crate holds it by.
pub use ::service_common::audited_operation::AuditedDefinition;

/// The `eventSource` every record of this service carries.
///
/// The model's own answer and not a name assembled here:
/// `smithy_query(query="service_info")` reports
/// `awsService.cloudTrailEventSource: secretsmanager.amazonaws.com` — the same
/// `<endpointPrefix>.amazonaws.com` form CloudTrail stamps on every event.
pub const EVENT_SOURCE: &str = "secretsmanager.amazonaws.com";

/// The members a record of this service leaves OUT entirely — no key for them at all.
///
/// Each is a member whose target this model marks `@sensitive` and whose value IS the secret
/// material the service exists to keep: the two halves of a secret value a caller stores or
/// reads back (`SecretString`, `SecretBinary` — `smithy_query(query="operation",
/// operation="CreateSecret,PutSecretValue,UpdateSecret,GetSecretValue")` reports `sensitive:
/// true` for both on each of them), the rotation token a rotation function presents
/// (`PutSecretValue$RotationToken`) and the password `GetRandomPassword` answers with
/// (`GetRandomPasswordResponse$RandomPassword`).
///
/// OMITTED rather than redacted, which is observably different to a client reading event
/// history back: the record of a call that carried secret material has no key for it at all,
/// so an auditor can see that the material was never recorded rather than that a placeholder
/// was stored for it.
///
/// The set holds MODELLED member names, so it answers for every operation and every nested
/// shape carrying a member of that name — the value on a create, the same value on an update
/// and the entry of a batch read alike.
pub const OMITTED_MEMBERS: &[&str] = &[
    "RandomPassword",
    "RotationToken",
    "SecretBinary",
    "SecretString",
];

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail's `LookupEvents` reads — so it is generic over the engine type exactly as the
/// service is.
pub struct SecretsManagerAudit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> SecretsManagerAudit<Eng> {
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

impl<Eng: Send + Sync + 'static> AuditedService for SecretsManagerAudit<Eng> {
    fn record(
        &self,
        call: ServedApiCall,
        answered_as: &str,
    ) -> Option<::service_common::api_call_events::DeliveredApiCall> {
        let Some(log) = self.log() else {
            // Not silent: an unrecorded call leaves no trace in the log by definition, so
            // it leaves one here instead.
            ::tracing::warn!(
                operation = call.event_name,
                "the engine carries no management-event log: the call was served unrecorded"
            );
            return None;
        };
        // The record, and the event the account's CloudTrail fans out for it while a trail
        // of the Region is logging calls of its kind; publishing it is the wrapper's.
        // The guard is BOUND rather than used as a temporary: a local is released before
        // the handle it borrows, which a temporary at the end of this block would not be.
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
        // this service reads it: a Secrets Manager endpoint serves one Region and a secret
        // lives in the Region it was created in, so a record belongs to the Region its call
        // was signed for.
        crate::state::request_region(ctx.parts())
    }

    fn account_id(&self) -> String {
        ::engine::emulator_account_id().to_string()
    }

    fn recorded_session(&self, access_key_id: &str) -> Option<RecordedSession> {
        // The account's own session directory, so a call made with a role session is
        // recorded as that session — and as the role that issued it: the shared store the
        // minting service wrote it to.
        ::service_common::on_behalf_of_calls::session_audit_directory(&*self.engine)
            .and_then(|directory| directory.lock().session(access_key_id).cloned())
    }

    // `resources` is the shared recorder's default: none. The pairs CloudTrail reports in an
    // event's `Resources` are not this service's to invent — a record naming a resource
    // nothing measured would be reported to a lookup by `ResourceName` as fact — so a record
    // of a call to this service carries the call, its parameters and its outcome, and no
    // resource list.

    fn sensitive_members(&self) -> &'static [&'static str] {
        // None is REDACTED: every value this service's records withhold is withheld by being
        // left out altogether (see [`OMITTED_MEMBERS`]).
        &[]
    }

    fn omitted_members(&self) -> &'static [&'static str] {
        OMITTED_MEMBERS
    }
}

/// The envelope a pre-dispatch failure of one of this service's operations renders in: this
/// service speaks `awsJson1_1` (`smithy_query(query="service_info")`), which is the same
/// value the generated per-operation shim passes.
pub const JSON_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::Json {
    content_type: "application/x-amz-json-1.1",
    // The awsJson families convey the error type in the body's `__type`, not in a header.
    errortype_header: false,
};

/// The kind of call one row of [`audited_table`] states: `reports` for an operation that only
/// REPORTS state, `mutates` for one that CHANGES the account's resources — which is the
/// event's `readOnly`, and what a lookup can filter on.
///
/// The row's token names the shared table's own value for it ([`CallKind::Reporting`] /
/// [`CallKind::Mutating`]), so nothing about what a kind means is restated here.
macro_rules! call_kind {
    (reports) => {
        CallKind::Reporting
    };
    (mutates) => {
        CallKind::Mutating
    };
}

/// Serve one operation of this service audited, as a call of the stated kind, behind
/// [`StatedPerOperation`] — so every call of this service both records and words a refused
/// request the way this service words it.
macro_rules! audited {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident => $kind:ident ),* $(,)?
    ) => {{
        $(
            $table.serve_behind(
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                call_kind!($kind),
                |audited, _envelope| StatedPerOperation::new(audited),
            );
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine and
/// served behind the audit recorder.
///
/// EVERY one is here, the ones this emulator has not implemented included: a stub answers
/// 501 and the wrapper records nothing for it, so an operation implemented later is
/// auditable the moment it serves a call rather than when someone remembers to add it. The
/// test in `super` holds this table to the model's own surface.
///
/// The kind per row is the operation's own documented semantics. `reports` for the calls that
/// change nothing the account holds: the `Describe*` / `Get*` / `List*` readers — reading a
/// secret's value included, which is why CloudTrail records a `GetSecretValue` read-only —
/// the batch read, and `ValidateResourcePolicy`, which "validates that a resource policy does
/// not grant a wide range of principals access to your secret" and stores none of it.
/// `mutates` for every operation that creates, deletes, restores, replicates, rotates, tags,
/// stages or otherwise changes a secret, its versions or the policy attached to it.
pub fn audited_table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let recorder = Arc::new(SecretsManagerAudit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(recorder, JSON_ENVELOPE);
    audited!(
        table, engine,
        associate_cross_account_replica::AssociateCrossAccountReplica => mutates,
        batch_get_secret_value::BatchGetSecretValue => reports,
        cancel_rotate_secret::CancelRotateSecret => mutates,
        create_secret::CreateSecret => mutates,
        delete_resource_policy::DeleteResourcePolicy => mutates,
        delete_secret::DeleteSecret => mutates,
        describe_secret::DescribeSecret => reports,
        disassociate_cross_account_replica::DisassociateCrossAccountReplica => mutates,
        get_random_password::GetRandomPassword => reports,
        get_resource_policy::GetResourcePolicy => reports,
        get_secret_value::GetSecretValue => reports,
        list_resource_policies::ListResourcePolicies => reports,
        list_secret_version_ids::ListSecretVersionIds => reports,
        list_secrets::ListSecrets => reports,
        put_resource_policy::PutResourcePolicy => mutates,
        put_secret_value::PutSecretValue => mutates,
        remove_regions_from_replication::RemoveRegionsFromReplication => mutates,
        replicate_secret_to_regions::ReplicateSecretToRegions => mutates,
        restore_secret::RestoreSecret => mutates,
        rotate_secret::RotateSecret => mutates,
        stop_replication_to_replica::StopReplicationToReplica => mutates,
        tag_resource::TagResource => mutates,
        untag_resource::UntagResource => mutates,
        update_secret::UpdateSecret => mutates,
        update_secret_version_stage::UpdateSecretVersionStage => mutates,
        validate_resource_policy::ValidateResourcePolicy => reports,
    );
    table.finish()
}
