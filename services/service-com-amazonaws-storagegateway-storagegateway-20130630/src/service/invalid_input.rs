// SPDX-License-Identifier: CC0-1.0

//! How this service states a request whose input broke the rules its model declares.
//!
//! The framework finds those breaks itself — a required member absent from the body, a
//! value outside a `@length` or `@range` bound, a value a `@pattern` or an enumerated
//! type does not admit — and hands them over STRUCTURALLY, as one [`Violation`] per
//! break, because no model records the words a service puts them in. Storage Gateway's
//! words are the same for every operation of the service, so they are chosen once, here,
//! rather than per operation.
//!
//! What this service changes is the MESSAGE alone. A refusal keeps the status and the wire
//! error code the boundary already answers with ([`BOUNDARY_REFUSAL_CODE`]), both restated
//! by [`refused`] so the pair is chosen in one place: a client branches on the code, so a
//! message reworded without its code is worse than leaving the pair alone, and this
//! service's code is the one a caller already sees.
//!
//! The message NAMES THE FIELDS AND NOTHING ELSE: the fixed sentence
//! "The following request fields contain invalid input: " followed by the comma-separated
//! request fields that were wrong and a terminating ".". Three consequences are the point
//! of the wording, and what [`invalid_input_message`] is built to keep:
//!
//! * every wrong field is named in ONE message, not one message per field, so a caller
//!   fixing a request learns about all of them from a single call;
//! * the message carries no part of what was SUBMITTED — not the value, not the bound or
//!   the expression it broke — so the text varies only with which fields were wrong and a
//!   caller can match it as a constant;
//! * a field is named the way the API spells it (`tapeARN`, `gatewayARN`, `poolName`),
//!   which is the lowerCamel spelling the framework already puts on a violation's path,
//!   and the fields are listed in NAME order, which is the order this service lists them
//!   in whatever order the input shape happens to declare them in.
//!
//! The field list is the one variable part, and it is taken from the request: a violation's
//! path begins with the input member it was found under, so that first segment is the
//! request field to name — a break found inside a list element or a map entry
//! (`tags.1.member.key`) is still a break in the field the request carried (`tags`).
//!
//! # Why a front door and not the refusal seam alone
//!
//! [`refused`] is the wording, and [`InvalidInput`] is what makes the SET of fields it
//! words complete. One break is found while the request is READ rather than while the
//! value it was read into is walked: the generated deserializer assembles its fields in
//! declaration order and stops at the first `@required` member nothing filled, so a
//! request that omits two of them reaches the refusal seam as a single absence and every
//! later member is never looked at. A request's second and later omissions belong in the
//! same sentence as its first, so they have to be found before the sentence is built, and
//! the seam is handed the violations alone — never the request they came from.
//!
//! So every modelled operation is served behind [`InvalidInput`], wired through
//! `Service::override_operation` ahead of the generated routing table. It asks the
//! workspace's one collecting walk what the request breaks
//! (`service_common::validation::refusing_violations`, which drives the protocol's own
//! deserializer and the framework's own constraint walk, so it can find no set the walk
//! that follows it would not), asks the workspace's one re-reading walk for the omissions
//! that read could not reach (`service_common::unstated_members`, which drives the
//! operation's own generated deserializer and decides nothing for itself about which
//! members are required), and words the result through [`refused`] in the protocol's own
//! refusal envelope. A request that breaks nothing is served by the generated operation,
//! over the same bytes, so every handler, its state and its 501 are exactly as before.

use std::marker::PhantomData;
use std::time::Instant;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::ProtocolError;
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, Refusal, Refused, ServerHttpProtocol,
    Service, Violation,
};

/// The wire error code (`__type`) a request refused at the boundary carries.
///
/// It is NOT one of the two errors the model declares for every operation of this service
/// (`smithy_query(query="service_info")`: `common_errors` lists `InternalServerError` and
/// `InvalidGatewayRequestException`): a refusal taken before any handler runs is answered
/// ahead of the service by the shared request validator, under that validator's own code,
/// which is the code a caller sees for a malformed request. It is restated here, rather
/// than left to the boundary's default, so the code and the message a refusal carries are
/// chosen together.
pub const BOUNDARY_REFUSAL_CODE: &str = "ValidationException";

/// The fixed half of the message — everything except the field list and its terminating
/// ".". A caller matches on it, so it is spelled out once and interpolated nowhere else.
const FIELD_LIST_PREFIX: &str = "The following request fields contain invalid input: ";

/// How this service states `refusal`, or `None` to keep the framework's own wording.
///
/// Only an invalid input is reworded: an authentication refusal is the framework's 403 to
/// word, not this service's.
pub fn refused(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    Some(Refused {
        code: BOUNDARY_REFUSAL_CODE.to_string(),
        message: invalid_input_message(violations)?,
    })
}

/// The one sentence that states every field in `violations`, or `None` when there is no
/// field to name (which leaves the framework's wording in place rather than answering a
/// sentence with an empty list).
pub fn invalid_input_message(violations: &[Violation]) -> Option<String> {
    let fields = offending_fields(violations);
    (!fields.is_empty()).then(|| format!("{FIELD_LIST_PREFIX}{}.", fields.join(", ")))
}

/// The request fields `violations` were found under, each named once and in name order.
///
/// A field is named once however many of its constraints it broke — a value can be both
/// too short and outside its pattern, and that is still one wrong field — and the list is
/// ordered by the field name, so the sentence does not depend on the order the input shape
/// declares its members in nor on the order the walks reached them.
pub fn offending_fields(violations: &[Violation]) -> Vec<&str> {
    let mut fields: Vec<&str> = Vec::new();
    for violation in violations {
        let field = request_field(&violation.path);
        if !field.is_empty() && !fields.contains(&field) {
            fields.push(field);
        }
    }
    fields.sort_unstable();
    fields
}

/// The input member a violation path names: its first segment, so a break found deeper in
/// a structured member is still reported against the field the request carried.
fn request_field(path: &str) -> &str {
    path.split('.').next().unwrap_or(path)
}

/// The front door every modelled operation of this service is served behind, so a request
/// that omits more than one required member is refused with ALL of them named (see the
/// module docs).
///
/// Holds no operation and no store: the operation a request names is resolved from the
/// service's own generated routing table when the request arrives, so nothing about the
/// service's surface is duplicated on this value. `fn() -> Eng` rather than `Eng`, so the
/// front door is `Send + Sync` whatever the engine holds.
pub struct InvalidInput<Eng> {
    engine: PhantomData<fn() -> Eng>,
}

impl<Eng> InvalidInput<Eng> {
    /// The one front door this service holds.
    pub const fn new() -> Self {
        Self {
            engine: PhantomData,
        }
    }
}

impl<Eng> Default for InvalidInput<Eng> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for InvalidInput<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let started = Instant::now();
            let protocol = svc.definition().wire_protocol(req).protocol();
            let Ok(key) = protocol.routing_key(req) else {
                // No routing key: the request names no operation, which is the router's
                // own routing failure rather than anything about an input's fields.
                return svc.definition().routing_error_response(req);
            };
            if let Some(violations) = violations_under::<Eng>(key, protocol, req).await {
                if !violations.is_empty() {
                    // Worded by this service ([`refused`]) and rendered in the protocol's
                    // own refusal envelope — the same status, body member and headers the
                    // framework's boundary answers a refusal with.
                    let chosen = svc.override_refusal(&Refusal::Invalid(violations.clone()));
                    let response = svc.definition().refusal_response(
                        ProtocolError::Invalid(violations),
                        chosen,
                        req,
                    );
                    record_refusal(ctx, key, &response, started.elapsed());
                    return response;
                }
            }
            // Nothing to refuse: the generated operation serves the request, running the
            // whole framework sequence (deserialize, validate, handle, serialize) over the
            // same bytes.
            match svc.definition().routing_table().get(key) {
                Some(operation) => operation.run(svc, req, ctx).await,
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The front door is not an operation of its own, and it must not widen or narrow
        // what the model requires: `None` is the value the framework reads as "defer to
        // the modelled operation the request's routing key names", which the router
        // resolves from the generated table whatever `override_operation` returned. So a
        // request reaching a fronted operation is authenticated against the schemes the
        // model declares for it, before anything here reads its body.
        None
    }
}

/// Record a refusal answered here as the operation row the framework's own walk would have
/// recorded for it, so a refusal this front door answers is not a hole in the telemetry
/// series: the same classification (from the response's status and the wire error code it
/// carries), the same folded handle (this service's signing name and the operation the
/// request named), and the same already sanitized request metadata. Everything is gated on
/// a client collecting, exactly as the framework gates it.
fn record_refusal(
    ctx: &OperationContext<'_>,
    operation: &str,
    response: &RtResponse,
    latency: ::std::time::Duration,
) {
    if !::emulator_telemetry::recording_active() {
        return;
    }
    let status = response.status().as_u16();
    let code = response
        .headers()
        .get("x-amzn-errortype")
        .unwrap_or(BOUNDARY_REFUSAL_CODE);
    let handle = ::emulator_telemetry::OperationHandle::folded(
        ctx.identity().signing_name_static(),
        operation,
    );
    ::emulator_telemetry::record_generated_operation_with_handle(
        &handle,
        latency,
        Some(::emulator_telemetry::OperationFailure::classify(status, code)),
        ::smithy_server_runtime::RequestTelemetry::from_headers(&ctx.parts().headers)
            .into_metadata(),
    );
}

/// Every violation that refuses `req` before the handler of `O` runs, with every
/// `@required` member the request omitted stated rather than only the first.
///
/// Both halves are the workspace's own shared walks over the framework's own machinery, so
/// this can find no violation the walk that follows it would not, and nothing here decides
/// for itself which members are required or what a constraint admits. The re-reading walk
/// is asked only where it could add anything (`worth_walking`: the single absence a read
/// that stopped at the first omission produces), so a request that satisfies the model, and
/// one already refused in full, pay for no second read.
async fn violations_of<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Vec<Violation> {
    let violations = ::service_common::validation::refusing_violations::<O>(protocol, req);
    if violations.is_empty() || !::service_common::unstated_members::worth_walking(&violations) {
        return violations;
    }
    let unstated = ::service_common::unstated_members::unstated_members::<O>(protocol, req).await;
    ::service_common::unstated_members::stating_every_absence(violations, &unstated.omitted)
}

/// [`violations_of`] for the operation `key` names, or `None` when it names none of this
/// service's operations.
///
/// Each arm is matched on the operation type's OWN routing key
/// ([`Operation::NAME`], the key the generated routing table registers it under), so this
/// file spells no part of the service's surface itself.
async fn violations_under<Eng: Send + Sync + 'static>(
    key: &str,
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<Vec<Violation>> {
    macro_rules! violations_by_key {
        ($($module:ident :: $operation:ident),+ $(,)?) => {
            match key {
                $(
                    _ if key
                        == <crate::ops::$module::$operation<Eng> as Operation>::NAME =>
                    {
                        Some(violations_of::<crate::ops::$module::$operation<Eng>>(
                            protocol, req,
                        ).await)
                    }
                )+
                _ => None,
            }
        };
    }
    // Every operation the model declares: a constraint is a property of the INPUT SHAPE,
    // so the rule holds in front of all of them — implemented or still scaffolded. A stub
    // answers 501 for a request it could serve and the 400 for one no operation could,
    // which is the order the boundary already evaluates them in.
    violations_by_key!(
        activate_gateway::ActivateGateway,
        add_cache::AddCache,
        add_tags_to_resource::AddTagsToResource,
        add_upload_buffer::AddUploadBuffer,
        add_working_storage::AddWorkingStorage,
        assign_tape_pool::AssignTapePool,
        associate_file_system::AssociateFileSystem,
        attach_volume::AttachVolume,
        cancel_archival::CancelArchival,
        cancel_cache_report::CancelCacheReport,
        cancel_retrieval::CancelRetrieval,
        create_cachedi_scsi_volume::CreateCachediSCSIVolume,
        create_nfs_file_share::CreateNFSFileShare,
        create_smb_file_share::CreateSMBFileShare,
        create_snapshot::CreateSnapshot,
        create_snapshot_from_volume_recovery_point::CreateSnapshotFromVolumeRecoveryPoint,
        create_storedi_scsi_volume::CreateStorediSCSIVolume,
        create_tape_pool::CreateTapePool,
        create_tape_with_barcode::CreateTapeWithBarcode,
        create_tapes::CreateTapes,
        delete_automatic_tape_creation_policy::DeleteAutomaticTapeCreationPolicy,
        delete_bandwidth_rate_limit::DeleteBandwidthRateLimit,
        delete_cache_report::DeleteCacheReport,
        delete_chap_credentials::DeleteChapCredentials,
        delete_file_share::DeleteFileShare,
        delete_gateway::DeleteGateway,
        delete_snapshot_schedule::DeleteSnapshotSchedule,
        delete_tape::DeleteTape,
        delete_tape_archive::DeleteTapeArchive,
        delete_tape_pool::DeleteTapePool,
        delete_volume::DeleteVolume,
        describe_availability_monitor_test::DescribeAvailabilityMonitorTest,
        describe_bandwidth_rate_limit::DescribeBandwidthRateLimit,
        describe_bandwidth_rate_limit_schedule::DescribeBandwidthRateLimitSchedule,
        describe_cache::DescribeCache,
        describe_cache_report::DescribeCacheReport,
        describe_cachedi_scsi_volumes::DescribeCachediSCSIVolumes,
        describe_chap_credentials::DescribeChapCredentials,
        describe_file_system_associations::DescribeFileSystemAssociations,
        describe_gateway_information::DescribeGatewayInformation,
        describe_maintenance_start_time::DescribeMaintenanceStartTime,
        describe_nfs_file_shares::DescribeNFSFileShares,
        describe_smb_file_shares::DescribeSMBFileShares,
        describe_smb_settings::DescribeSMBSettings,
        describe_snapshot_schedule::DescribeSnapshotSchedule,
        describe_storedi_scsi_volumes::DescribeStorediSCSIVolumes,
        describe_tape_archives::DescribeTapeArchives,
        describe_tape_recovery_points::DescribeTapeRecoveryPoints,
        describe_tapes::DescribeTapes,
        describe_upload_buffer::DescribeUploadBuffer,
        describe_vtl_devices::DescribeVTLDevices,
        describe_working_storage::DescribeWorkingStorage,
        detach_volume::DetachVolume,
        disable_gateway::DisableGateway,
        disassociate_file_system::DisassociateFileSystem,
        evict_files_failing_upload::EvictFilesFailingUpload,
        join_domain::JoinDomain,
        list_automatic_tape_creation_policies::ListAutomaticTapeCreationPolicies,
        list_cache_reports::ListCacheReports,
        list_file_shares::ListFileShares,
        list_file_system_associations::ListFileSystemAssociations,
        list_gateways::ListGateways,
        list_local_disks::ListLocalDisks,
        list_tags_for_resource::ListTagsForResource,
        list_tape_pools::ListTapePools,
        list_tapes::ListTapes,
        list_volume_initiators::ListVolumeInitiators,
        list_volume_recovery_points::ListVolumeRecoveryPoints,
        list_volumes::ListVolumes,
        notify_when_uploaded::NotifyWhenUploaded,
        refresh_cache::RefreshCache,
        remove_tags_from_resource::RemoveTagsFromResource,
        reset_cache::ResetCache,
        retrieve_tape_archive::RetrieveTapeArchive,
        retrieve_tape_recovery_point::RetrieveTapeRecoveryPoint,
        set_local_console_password::SetLocalConsolePassword,
        set_smb_guest_password::SetSMBGuestPassword,
        shutdown_gateway::ShutdownGateway,
        start_availability_monitor_test::StartAvailabilityMonitorTest,
        start_cache_report::StartCacheReport,
        start_gateway::StartGateway,
        update_automatic_tape_creation_policy::UpdateAutomaticTapeCreationPolicy,
        update_bandwidth_rate_limit::UpdateBandwidthRateLimit,
        update_bandwidth_rate_limit_schedule::UpdateBandwidthRateLimitSchedule,
        update_chap_credentials::UpdateChapCredentials,
        update_file_system_association::UpdateFileSystemAssociation,
        update_gateway_information::UpdateGatewayInformation,
        update_gateway_software_now::UpdateGatewaySoftwareNow,
        update_maintenance_start_time::UpdateMaintenanceStartTime,
        update_nfs_file_share::UpdateNFSFileShare,
        update_smb_file_share::UpdateSMBFileShare,
        update_smb_file_share_visibility::UpdateSMBFileShareVisibility,
        update_smb_local_groups::UpdateSMBLocalGroups,
        update_smb_security_strategy::UpdateSMBSecurityStrategy,
        update_snapshot_schedule::UpdateSnapshotSchedule,
        update_vtl_device_type::UpdateVTLDeviceType,
    )
}

#[cfg(test)]
mod tests {
    use smithy_server_runtime::ViolationKind;

    use super::*;

    /// A violation of `kind` on `path`, as the framework hands one over.
    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some("whatever the caller sent".to_string()),
            sensitive: false,
        }
    }

    #[test]
    fn one_wrong_field_is_one_sentence_naming_it() {
        let violations = vec![violation(
            "tapeARN",
            ViolationKind::Pattern("^arn:".to_string()),
        )];
        assert_eq!(
            invalid_input_message(&violations).as_deref(),
            Some("The following request fields contain invalid input: tapeARN."),
            "case one wrong field: got {:?}",
            invalid_input_message(&violations)
        );
    }

    #[test]
    fn every_wrong_field_is_named_in_one_sentence_in_name_order() {
        // Reached in the order the input shape declares them, stated in name order.
        let violations = vec![
            violation("tapeARN", ViolationKind::MissingRequiredMember),
            violation("gatewayARN", ViolationKind::MissingRequiredMember),
        ];
        assert_eq!(
            invalid_input_message(&violations).as_deref(),
            Some("The following request fields contain invalid input: gatewayARN, tapeARN."),
            "case two wrong fields: got {:?}",
            invalid_input_message(&violations)
        );
    }

    #[test]
    fn the_sentence_does_not_depend_on_the_order_the_breaks_arrive_in() {
        let declared = ["poolName", "storageClass"];
        let mut reversed = declared.to_vec();
        reversed.reverse();
        let mut stated: Vec<String> = Vec::new();
        for (case, paths) in [
            ("the members in the model's own order", declared.to_vec()),
            ("the same two reversed", reversed),
        ] {
            let violations: Vec<Violation> = paths
                .iter()
                .map(|path| violation(path, ViolationKind::MissingRequiredMember))
                .collect();
            let message = invalid_input_message(&violations)
                .unwrap_or_else(|| panic!("case {case:?}: two breaks state a sentence"));
            assert_eq!(
                message,
                "The following request fields contain invalid input: poolName, storageClass.",
                "case {case:?}: got {message:?}"
            );
            stated.push(message);
        }
        assert_eq!(
            stated[0], stated[1],
            "case \"a permuted set of breaks\": the order is the field names', not the \
             arrival order"
        );
    }

    #[test]
    fn a_field_breaking_several_constraints_is_named_once() {
        let violations = vec![
            violation("tapeARN", ViolationKind::MinLength(50)),
            violation("tapeARN", ViolationKind::Pattern("^arn:".to_string())),
            violation("gatewayARN", ViolationKind::MinLength(50)),
        ];
        assert_eq!(
            offending_fields(&violations),
            vec!["gatewayARN", "tapeARN"],
            "case one field breaking two constraints: got {:?}",
            offending_fields(&violations)
        );
    }

    #[test]
    fn a_break_inside_a_member_names_the_field_the_request_carried() {
        let violations = vec![violation("tags.1.member.key", ViolationKind::MaxLength(128))];
        assert_eq!(
            invalid_input_message(&violations).as_deref(),
            Some("The following request fields contain invalid input: tags."),
            "case a break inside a list element: got {:?}",
            invalid_input_message(&violations)
        );
    }

    #[test]
    fn an_authentication_refusal_keeps_the_frameworks_wording() {
        assert!(
            refused(&Refusal::Unauthenticated).is_none(),
            "case unauthenticated: this service words no 403, got {:?}",
            refused(&Refusal::Unauthenticated)
        );
    }

    #[test]
    fn an_invalid_input_keeps_the_boundary_code_and_takes_the_sentence() {
        let violations = vec![violation("gatewayARN", ViolationKind::MinLength(50))];
        let chosen = refused(&Refusal::Invalid(violations)).expect("an invalid input is reworded");
        assert_eq!(
            chosen.code, BOUNDARY_REFUSAL_CODE,
            "case invalid input: got {:?}",
            chosen.code
        );
        assert_eq!(
            chosen.message, "The following request fields contain invalid input: gatewayARN.",
            "case invalid input: got {:?}",
            chosen.message
        );
    }
}
