// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every call it serves is a management event of
//! `ssm.amazonaws.com`, recorded in the account's event history where CloudTrail's
//! `LookupEvents` reads it.
//!
//! Every control-plane API call of an account is a management event — event history holds
//! the management calls of every service whether or not a trail exists, read-only calls
//! included — which makes the recording a property of SERVING a call and not of any one
//! operation. So it is not written per handler: an operation that records its own call
//! records the same facts as its neighbour, and an operation nobody remembered to edit
//! records nothing at all. The shared wrapper ([`service_common::audited_operation`]) is
//! handed the deserialized input before the handler runs, the handler's own `Result` after,
//! and the rendered response last; this module is only what THIS service contributes to
//! each record:
//!
//! * its `eventSource` ([`EVENT_SOURCE`]);
//! * the Region the call was served in and the account it was served for;
//! * the session a call's temporary credential belongs to, so a call made with a role
//!   session is attributed to that session and to the role that issued it;
//! * the request members whose values its records WITHHOLD ([`SENSITIVE_MEMBERS`]); and
//! * which operations REPORT state and which CHANGE it — the one fact a record cannot read
//!   off a request, so it is stated per operation in [`audited_table`].
//!
//! Every request this service claims for a modelled operation reaches that table, because
//! it is the table this service's front door routes from
//! ([`crate::service::EmulatedService::override_operation`]), so no such request can be
//! served by a path that records nothing. The snapshot download plane this service also
//! serves names no modelled operation and is a read of one object's CONTENTS, so nothing is
//! recorded in event history for one.
//!
//! A call this emulator has not implemented answers 501 and is NOT recorded: the shared
//! wrapper drops it, because event history is the record of the calls an account's APIs
//! actually served.
//!
//! ## The calls refused BEFORE a handler runs
//!
//! A request refused for a broken constraint never reaches the typed call the shared
//! wrapper hangs off, and it is still a call this account's API answered — event history
//! holds a call that failed with the fault it failed with, so a client auditing "who called
//! what, and did it fail" finds it. This service words such a refusal itself, with the
//! request and the operation in hand ([`crate::service`]'s per-operation wrapper), which is
//! the seam that can name the operation and its fault: that wrapper holds the record
//! through the shared builder for one
//! ([`service_common::audited_operation::hold_refused_before_dispatch`]), and the layer every
//! audited row is served behind writes it with the id the caller was answered under.
//!
//! Such a record carries no `requestParameters`: the parameters report what a call that was
//! DISPATCHED carried, and a request refused at the boundary was never built into one
//! (`service_common::management_events::recorded_request_parameters`).

use std::sync::Arc;

use service_common::audited_operation::{AuditedService, AuditedTable, CallKind};
use service_common::management_events::{ManagementEventLog, RecordedSession, ServedApiCall};
use smithy_server_runtime::{OperationContext, OperationRoutingTable, PreDispatchProtocol};

/// The `eventSource` every record of this service carries.
///
/// The model's own answer and not a name assembled here:
/// `smithy_query(query="service_info")` reports
/// `awsService.cloudTrailEventSource: ssm.amazonaws.com` (the same
/// `<endpointPrefix>.amazonaws.com` form CloudTrail stamps on every event).
pub const EVENT_SOURCE: &str = "ssm.amazonaws.com";

/// The members this service's records carry CloudTrail's redaction literal for instead of
/// the value the call carried.
///
/// The set holds MODELLED member names, which is the grain the shared recorder withholds at
/// (`service_common::management_events::WithheldFromRecord`): a name answers for every
/// operation and every nested shape that carries a member of that name, in a request and in
/// a response alike.
///
/// Two classes, both secret-bearing, so a record of the call that carried one shows that it
/// did without event history becoming a place to read the secret out of:
///
/// * every member this model declares `@sensitive`: the parameter value, whose shape is
///   sensitive wherever it appears (`smithy_query(query="shape", shape="PSParameterValue")`,
///   reached as `PutParameterRequest$Value`, `Parameter$Value` and
///   `ParameterHistory$Value`), and the two secret halves of the temporary credentials a
///   just-in-time node access request is granted
///   (`smithy_query(query="shape", shape="Credentials")` reports `SecretAccessKey` and
///   `SessionToken` sensitive);
/// * the values the SERVING API hands out as CREDENTIALS, which this model marks with no
///   trait: the `ActivationCode` a hybrid activation registers nodes with
///   (`CreateActivationResult$ActivationCode`, "the code the system generates when it
///   processes the activation", which with the activation id is what registers a machine),
///   and the `TokenValue` a session is resumed and streamed with
///   (`StartSessionResponse$TokenValue`, "an encrypted token value containing session and
///   caller information", passed to the data channel to drive the session).
///
/// A member named here is never read, so the plaintext reaches no record at all.
///
/// The grain is the member NAME, which is what the shared recorder withholds at, and `Value`
/// is the name the parameter value carries in every shape of this model that holds one — so a
/// member of another shape that happens to be named `Value` (a tag's, say) is withheld too.
/// That is deliberate: at this grain the choice is between withholding a value that did not
/// need it and recording one that must never be recorded, and only the second is a defect
/// that cannot be undone. The suite that pins it is
/// `core/router/tests/all/ssm_management_events.rs`.
pub const SENSITIVE_MEMBERS: &[&str] = &[
    "Value",
    "SecretAccessKey",
    "SessionToken",
    "ActivationCode",
    "TokenValue",
];

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail's `LookupEvents` reads — so it is generic over the engine type exactly as the
/// service is.
pub struct SsmAudit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> SsmAudit<Eng> {
    /// Build the recorder from the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The account's log in that engine, or `None` for an engine that carries none.
    ///
    /// Reached through the SHARED accessor
    /// ([`service_common::on_behalf_of_calls::management_event_log`]) rather than through a
    /// field of this service's own state: the service that SERVES a call knows the call
    /// happened while the service that REPORTS it is CloudTrail, and the engine keys state
    /// by TYPE, so a copy of its own here would be invisible to that reader.
    fn log(&self) -> Option<::engine::ServiceState<ManagementEventLog>> {
        ::service_common::on_behalf_of_calls::management_event_log(&*self.engine)
    }
}

impl<Eng: Send + Sync + 'static> AuditedService for SsmAudit<Eng> {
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
        // this service reads it — which is also the Region the resources a call acts on
        // live in.
        crate::state::request_region(ctx.parts())
    }

    fn account_id(&self) -> String {
        ::engine::emulator_account_id().to_string()
    }

    // `resources` is the shared recorder's default: none. The pairs CloudTrail reports in an
    // event's `Resources` name a resource by type and name, and a record naming a resource
    // nothing resolved would be reported to a lookup by `ResourceName` as fact — so a record
    // of a call to this service carries the call, its parameters and its outcome, and no
    // resource list.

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
/// service speaks `awsJson1_1` (`smithy_query(query="service_info")` reports the one
/// protocol `awsJson1_1`), whose errors carry the fault shape in the body's `__type` rather
/// than in a header — the same values the generated per-operation shim passes.
const JSON_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::Json {
    content_type: "application/x-amz-json-1.1",
    // The awsJson families convey the error type in the body's `__type`, not in a header.
    errortype_header: false,
};

/// The kind of call one row of [`audited_table`] states: `reports` for an operation that
/// only REPORTS state, `mutates` for one that CHANGES what the account holds — which is the
/// event's `readOnly`, and what a lookup can filter on.
///
/// The kind per row names the shared table's own value for it ([`CallKind::Reporting`] /
/// [`CallKind::Mutating`]), so nothing about what a kind means is restated here.
macro_rules! call_kind {
    (reports) => {
        CallKind::Reporting
    };
    (mutates) => {
        CallKind::Mutating
    };
}

/// Serve one operation of this service audited, as a call of the stated kind.
///
/// Every row stays behind the wrapper that words a request this service refuses before any
/// handler runs ([`crate::service`]'s per-operation wrapper), with the audited call INSIDE
/// it: the record a lookup reports is built from the operation's own input and outcome, and
/// a refusal that wrapper answers itself is recorded by that wrapper from the words it
/// answered with.
macro_rules! audited {
    (
        $table:expr, $engine:expr, $recorder:expr,
        $( $module:ident :: $operation:ident => $kind:ident ),* $(,)?
    ) => {{
        $(
            $table.serve_behind(
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                call_kind!($kind),
                |audited, _pre_dispatch| {
                    super::StatedPerOperation::new(
                        audited,
                        ::std::sync::Arc::clone($recorder),
                        call_kind!($kind),
                    )
                },
            );
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine and
/// served behind the audit recorder.
///
/// EVERY one is here — the operations `smithy_query(query="list_operations")` lists — the
/// ones this emulator has not implemented included: a stub answers 501 and the shared
/// wrapper records nothing for it, so an operation implemented later is auditable the moment
/// it serves a call rather than when someone remembers to add it. It is also the table this
/// service's front door routes every modelled request from, so a missing row would mean a
/// request served in the framework's refusal wording; the test at the bottom of
/// `crate::service` fails when one is missing.
///
/// This model declares no `@readonly` operation, so the kind per row is the operation's own
/// documented semantics: `reports` for the `Describe*` / `Get*` / `List*` readers and for
/// `ValidateCloudConnector`, which answers whether a stored connector's configuration works;
/// `mutates` for every operation that creates, changes, registers, deregisters, labels,
/// tags, starts, stops or removes something the account then holds — the sessions and
/// executions a call STARTS included, since each one submits work the account keeps, and
/// `GetAccessToken`, which hands out the temporary credentials of an approved access request
/// rather than reporting state.
///
/// `GetDeployablePatchSnapshotForInstance` is `reports` for the same reason: it "[r]etrieves
/// the current snapshot for the patch baseline the managed node uses"
/// (`smithy_query(query="doc", shape="GetDeployablePatchSnapshotForInstance")`), and the
/// snapshot it freezes on the first such read is the value that read reports — it is what the
/// call is documented to answer with, not a resource the caller asked the account to hold.
pub fn audited_table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let recorder = Arc::new(SsmAudit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(Arc::clone(&recorder), JSON_ENVELOPE);
    audited!(
        table, engine, &recorder,
        add_tags_to_resource::AddTagsToResource => mutates,
        associate_ops_item_related_item::AssociateOpsItemRelatedItem => mutates,
        cancel_command::CancelCommand => mutates,
        cancel_maintenance_window_execution::CancelMaintenanceWindowExecution => mutates,
        create_activation::CreateActivation => mutates,
        create_association::CreateAssociation => mutates,
        create_association_batch::CreateAssociationBatch => mutates,
        create_cloud_connector::CreateCloudConnector => mutates,
        create_document::CreateDocument => mutates,
        create_maintenance_window::CreateMaintenanceWindow => mutates,
        create_ops_item::CreateOpsItem => mutates,
        create_ops_metadata::CreateOpsMetadata => mutates,
        create_patch_baseline::CreatePatchBaseline => mutates,
        create_resource_data_sync::CreateResourceDataSync => mutates,
        delete_activation::DeleteActivation => mutates,
        delete_association::DeleteAssociation => mutates,
        delete_cloud_connector::DeleteCloudConnector => mutates,
        delete_document::DeleteDocument => mutates,
        delete_inventory::DeleteInventory => mutates,
        delete_maintenance_window::DeleteMaintenanceWindow => mutates,
        delete_ops_item::DeleteOpsItem => mutates,
        delete_ops_metadata::DeleteOpsMetadata => mutates,
        delete_parameter::DeleteParameter => mutates,
        delete_parameters::DeleteParameters => mutates,
        delete_patch_baseline::DeletePatchBaseline => mutates,
        delete_resource_data_sync::DeleteResourceDataSync => mutates,
        delete_resource_policy::DeleteResourcePolicy => mutates,
        deregister_default_host_management_configuration::DeregisterDefaultHostManagementConfiguration
            => mutates,
        deregister_managed_instance::DeregisterManagedInstance => mutates,
        deregister_patch_baseline_for_patch_group::DeregisterPatchBaselineForPatchGroup => mutates,
        deregister_target_from_maintenance_window::DeregisterTargetFromMaintenanceWindow => mutates,
        deregister_task_from_maintenance_window::DeregisterTaskFromMaintenanceWindow => mutates,
        describe_activations::DescribeActivations => reports,
        describe_association::DescribeAssociation => reports,
        describe_association_execution_targets::DescribeAssociationExecutionTargets => reports,
        describe_association_executions::DescribeAssociationExecutions => reports,
        describe_automation_executions::DescribeAutomationExecutions => reports,
        describe_automation_step_executions::DescribeAutomationStepExecutions => reports,
        describe_available_patches::DescribeAvailablePatches => reports,
        describe_document::DescribeDocument => reports,
        describe_document_permission::DescribeDocumentPermission => reports,
        describe_effective_instance_associations::DescribeEffectiveInstanceAssociations => reports,
        describe_effective_patches_for_patch_baseline::DescribeEffectivePatchesForPatchBaseline
            => reports,
        describe_instance_associations_status::DescribeInstanceAssociationsStatus => reports,
        describe_instance_information::DescribeInstanceInformation => reports,
        describe_instance_patch_states::DescribeInstancePatchStates => reports,
        describe_instance_patch_states_for_patch_group::DescribeInstancePatchStatesForPatchGroup
            => reports,
        describe_instance_patches::DescribeInstancePatches => reports,
        describe_instance_properties::DescribeInstanceProperties => reports,
        describe_inventory_deletions::DescribeInventoryDeletions => reports,
        describe_maintenance_window_execution_task_invocations::DescribeMaintenanceWindowExecutionTaskInvocations
            => reports,
        describe_maintenance_window_execution_tasks::DescribeMaintenanceWindowExecutionTasks
            => reports,
        describe_maintenance_window_executions::DescribeMaintenanceWindowExecutions => reports,
        describe_maintenance_window_schedule::DescribeMaintenanceWindowSchedule => reports,
        describe_maintenance_window_targets::DescribeMaintenanceWindowTargets => reports,
        describe_maintenance_window_tasks::DescribeMaintenanceWindowTasks => reports,
        describe_maintenance_windows::DescribeMaintenanceWindows => reports,
        describe_maintenance_windows_for_target::DescribeMaintenanceWindowsForTarget => reports,
        describe_ops_items::DescribeOpsItems => reports,
        describe_parameters::DescribeParameters => reports,
        describe_patch_baselines::DescribePatchBaselines => reports,
        describe_patch_group_state::DescribePatchGroupState => reports,
        describe_patch_groups::DescribePatchGroups => reports,
        describe_patch_properties::DescribePatchProperties => reports,
        describe_sessions::DescribeSessions => reports,
        disassociate_ops_item_related_item::DisassociateOpsItemRelatedItem => mutates,
        get_access_token::GetAccessToken => mutates,
        get_automation_execution::GetAutomationExecution => reports,
        get_calendar_state::GetCalendarState => reports,
        get_cloud_connector::GetCloudConnector => reports,
        get_command_invocation::GetCommandInvocation => reports,
        get_connection_status::GetConnectionStatus => reports,
        get_default_patch_baseline::GetDefaultPatchBaseline => reports,
        get_deployable_patch_snapshot_for_instance::GetDeployablePatchSnapshotForInstance
            => reports,
        get_document::GetDocument => reports,
        get_execution_preview::GetExecutionPreview => reports,
        get_inventory::GetInventory => reports,
        get_inventory_schema::GetInventorySchema => reports,
        get_maintenance_window::GetMaintenanceWindow => reports,
        get_maintenance_window_execution::GetMaintenanceWindowExecution => reports,
        get_maintenance_window_execution_task::GetMaintenanceWindowExecutionTask => reports,
        get_maintenance_window_execution_task_invocation::GetMaintenanceWindowExecutionTaskInvocation
            => reports,
        get_maintenance_window_task::GetMaintenanceWindowTask => reports,
        get_ops_item::GetOpsItem => reports,
        get_ops_metadata::GetOpsMetadata => reports,
        get_ops_summary::GetOpsSummary => reports,
        get_parameter::GetParameter => reports,
        get_parameter_history::GetParameterHistory => reports,
        get_parameters::GetParameters => reports,
        get_parameters_by_path::GetParametersByPath => reports,
        get_patch_baseline::GetPatchBaseline => reports,
        get_patch_baseline_for_patch_group::GetPatchBaselineForPatchGroup => reports,
        get_resource_policies::GetResourcePolicies => reports,
        get_service_setting::GetServiceSetting => reports,
        label_parameter_version::LabelParameterVersion => mutates,
        list_association_versions::ListAssociationVersions => reports,
        list_associations::ListAssociations => reports,
        list_cloud_connectors::ListCloudConnectors => reports,
        list_command_invocations::ListCommandInvocations => reports,
        list_commands::ListCommands => reports,
        list_compliance_items::ListComplianceItems => reports,
        list_compliance_summaries::ListComplianceSummaries => reports,
        list_document_metadata_history::ListDocumentMetadataHistory => reports,
        list_document_versions::ListDocumentVersions => reports,
        list_documents::ListDocuments => reports,
        list_inventory_entries::ListInventoryEntries => reports,
        list_nodes::ListNodes => reports,
        list_nodes_summary::ListNodesSummary => reports,
        list_ops_item_events::ListOpsItemEvents => reports,
        list_ops_item_related_items::ListOpsItemRelatedItems => reports,
        list_ops_metadata::ListOpsMetadata => reports,
        list_resource_compliance_summaries::ListResourceComplianceSummaries => reports,
        list_resource_data_sync::ListResourceDataSync => reports,
        list_tags_for_resource::ListTagsForResource => reports,
        modify_document_permission::ModifyDocumentPermission => mutates,
        put_compliance_items::PutComplianceItems => mutates,
        put_inventory::PutInventory => mutates,
        put_parameter::PutParameter => mutates,
        put_resource_policy::PutResourcePolicy => mutates,
        register_default_host_management_configuration::RegisterDefaultHostManagementConfiguration
            => mutates,
        register_default_patch_baseline::RegisterDefaultPatchBaseline => mutates,
        register_patch_baseline_for_patch_group::RegisterPatchBaselineForPatchGroup => mutates,
        register_target_with_maintenance_window::RegisterTargetWithMaintenanceWindow => mutates,
        register_task_with_maintenance_window::RegisterTaskWithMaintenanceWindow => mutates,
        remove_tags_from_resource::RemoveTagsFromResource => mutates,
        reset_service_setting::ResetServiceSetting => mutates,
        resume_session::ResumeSession => mutates,
        send_automation_signal::SendAutomationSignal => mutates,
        send_command::SendCommand => mutates,
        start_access_request::StartAccessRequest => mutates,
        start_associations_once::StartAssociationsOnce => mutates,
        start_automation_execution::StartAutomationExecution => mutates,
        start_change_request_execution::StartChangeRequestExecution => mutates,
        start_execution_preview::StartExecutionPreview => mutates,
        start_session::StartSession => mutates,
        stop_automation_execution::StopAutomationExecution => mutates,
        terminate_session::TerminateSession => mutates,
        unlabel_parameter_version::UnlabelParameterVersion => mutates,
        update_association::UpdateAssociation => mutates,
        update_association_status::UpdateAssociationStatus => mutates,
        update_cloud_connector::UpdateCloudConnector => mutates,
        update_document::UpdateDocument => mutates,
        update_document_default_version::UpdateDocumentDefaultVersion => mutates,
        update_document_metadata::UpdateDocumentMetadata => mutates,
        update_maintenance_window::UpdateMaintenanceWindow => mutates,
        update_maintenance_window_target::UpdateMaintenanceWindowTarget => mutates,
        update_maintenance_window_task::UpdateMaintenanceWindowTask => mutates,
        update_managed_instance_role::UpdateManagedInstanceRole => mutates,
        update_ops_item::UpdateOpsItem => mutates,
        update_ops_metadata::UpdateOpsMetadata => mutates,
        update_patch_baseline::UpdatePatchBaseline => mutates,
        update_resource_data_sync::UpdateResourceDataSync => mutates,
        update_service_setting::UpdateServiceSetting => mutates,
        validate_cloud_connector::ValidateCloudConnector => reports,
    );
    table.finish()
}
