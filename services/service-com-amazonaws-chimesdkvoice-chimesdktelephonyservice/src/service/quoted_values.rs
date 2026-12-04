// SPDX-License-Identifier: CC0-1.0

//! The value half of a constraint refusal's clause: the bytes the caller submitted, however
//! long they were.
//!
//! # The gap this closes
//!
//! An AWS constraint-validation message is built FROM THE REQUEST — `1 validation error
//! detected: Value '<value>' at '<member path>' failed to satisfy constraint: <requirement>`
//! — and the value between the quotes is the caller's own, in full: the message is the only
//! place the server reports the offending input back, so a caller comparing the echo against
//! what it sent has to find its own bytes there. The framework's own constraint walk renders
//! that value through a ceiling of its own instead (a byte-bounded prefix followed by
//! `... [<n> bytes]`), which is wire text AWS never emits — so every refusal of a value
//! longer than that ceiling quoted something the caller never submitted, and the invented
//! marker makes the message unparseable by anything matching the format.
//!
//! The rule is the PROTOCOL's, not this service's, and the walk it belongs in cannot be
//! edited here (`vendor/` is read-only), so it is applied at the one seam a service owns:
//! each operation is served behind the shared wrapper
//! ([`service_common::quoted_refusals::QuotedRefusals`]), which re-reads the request through
//! the framework's OWN deserializer and constraint walk (which owns every bound on what one
//! clause may quote) and hands the violations to this service's own wording
//! ([`crate::service::EmulatedService::override_refusal`] and the generated envelope) exactly
//! as that walk would have. The envelope, the clause count, the member path, the requirement
//! and the stated enum value-set order are therefore unchanged.
//!
//! ONE clause is touched, and only its value half: the one whose stored text IS the
//! framework's elision of the value the request carried. A clause the framework wrote from
//! something else keeps the framework's own text — the `<n> items` summary of a collection
//! whose own `@length` was broken, and, because this service's refusals state no value at all
//! for a member the model marks `@sensitive`, the clause whose value that walk WITHHELD
//! (which is why the wrapper's
//! [`service_common::quoted_refusals::QuotedRefusals::over_restoring_elided_values_keeping_withheld`]
//! mode is the one this service serves).
//!
//! # Which operations are served through it
//!
//! EVERY operation this crate holds a handler for. The rule reaches a value wherever a
//! request can carry one past the walk's ceiling, and this model's constrained string members
//! are spread across the whole surface: an id or a transaction a task is addressed by
//! (`NonEmptyString256`, 1..256), a resource ARN or a description (1..1024), a name, a tag
//! key or value, a page token. So there is no operation whose refusals could not quote an
//! elided value. An operation whose request breaks no modelled constraint pays nothing for
//! the row: the walk finds no violation and the wrapper hands the request straight to the
//! operation behind it.
//!
//! # What else each row carries
//!
//! A row is the whole chain this service serves one request through, outermost first, so the
//! order between the three is stated in one place:
//!
//! 1. the Voice Connectors a group's routing references, resolved ahead of the modelled walk
//!    ([`crate::service::referenced_connectors`]) — which is why that layer is OUTSIDE the
//!    refusal below, exactly as it was outside the framework's own walk before;
//! 2. the refusal whose clause quotes the submitted value, this module's reason to exist;
//! 3. the request-id report every response of this service passes through
//!    ([`crate::service::report_request_id`]). The refusal above passes the SAME report
//!    through the service's own error renderer, so a response an operation produced and a
//!    response no operation produced name their request alike.

use std::sync::Arc;

use service_common::query_error_envelope::RequestIdReportingOperation;
use service_common::quoted_refusals::QuotedRefusals;
use smithy_server_runtime::{ErasedOperation, Operation, OperationRoutingTable};

use super::referenced_connectors::ResolvedReferenceOperation;

/// Serve one already-constructed operation behind the chain above, filed under the
/// operation's own [`Operation::NAME`] — the model-derived key the generated routing table
/// uses, so a wrapped operation cannot land under a key the protocol never resolves.
fn serve<Eng, O>(table: &mut OperationRoutingTable, engine: &Arc<Eng>, operation: O)
where
    Eng: Send + Sync + 'static,
    O: Operation + ErasedOperation + 'static,
{
    table.add_operation(
        O::NAME,
        Box::new(ResolvedReferenceOperation::new(
            Arc::clone(engine),
            QuotedRefusals::over_restoring_elided_values_keeping_withheld::<O>(
                RequestIdReportingOperation::reported(operation, super::report_request_id),
            ),
        )),
    );
}

/// File each named operation, constructed from the shared engine, through [`serve`].
macro_rules! quoting_refused_values {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident ),* $(,)?
    ) => {{
        $(
            serve(
                $table,
                $engine,
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
            );
        )*
    }};
}

/// Every operation this crate holds a handler for, each constructed from the shared engine —
/// the SAME one the generated entry is built from, so a wrapped operation serves the one
/// store — and served behind the chain above.
pub fn table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    quoting_refused_values!(
        &mut table, engine,
        associate_phone_numbers_with_voice_connector::AssociatePhoneNumbersWithVoiceConnector,
        associate_phone_numbers_with_voice_connector_group::AssociatePhoneNumbersWithVoiceConnectorGroup,
        batch_delete_phone_number::BatchDeletePhoneNumber,
        batch_update_phone_number::BatchUpdatePhoneNumber,
        create_phone_number_order::CreatePhoneNumberOrder,
        create_proxy_session::CreateProxySession,
        create_sip_media_application::CreateSipMediaApplication,
        create_sip_media_application_call::CreateSipMediaApplicationCall,
        create_sip_rule::CreateSipRule,
        create_voice_connector::CreateVoiceConnector,
        create_voice_connector_group::CreateVoiceConnectorGroup,
        create_voice_profile::CreateVoiceProfile,
        create_voice_profile_domain::CreateVoiceProfileDomain,
        delete_phone_number::DeletePhoneNumber,
        delete_proxy_session::DeleteProxySession,
        delete_sip_media_application::DeleteSipMediaApplication,
        delete_sip_rule::DeleteSipRule,
        delete_voice_connector::DeleteVoiceConnector,
        delete_voice_connector_emergency_calling_configuration::DeleteVoiceConnectorEmergencyCallingConfiguration,
        delete_voice_connector_external_systems_configuration::DeleteVoiceConnectorExternalSystemsConfiguration,
        delete_voice_connector_group::DeleteVoiceConnectorGroup,
        delete_voice_connector_origination::DeleteVoiceConnectorOrigination,
        delete_voice_connector_proxy::DeleteVoiceConnectorProxy,
        delete_voice_connector_streaming_configuration::DeleteVoiceConnectorStreamingConfiguration,
        delete_voice_connector_termination::DeleteVoiceConnectorTermination,
        delete_voice_connector_termination_credentials::DeleteVoiceConnectorTerminationCredentials,
        delete_voice_profile::DeleteVoiceProfile,
        delete_voice_profile_domain::DeleteVoiceProfileDomain,
        disassociate_phone_numbers_from_voice_connector::DisassociatePhoneNumbersFromVoiceConnector,
        disassociate_phone_numbers_from_voice_connector_group::DisassociatePhoneNumbersFromVoiceConnectorGroup,
        get_phone_number::GetPhoneNumber,
        get_phone_number_order::GetPhoneNumberOrder,
        get_proxy_session::GetProxySession,
        get_sip_media_application::GetSipMediaApplication,
        get_sip_media_application_alexa_skill_configuration::GetSipMediaApplicationAlexaSkillConfiguration,
        get_sip_media_application_logging_configuration::GetSipMediaApplicationLoggingConfiguration,
        get_sip_rule::GetSipRule,
        get_speaker_search_task::GetSpeakerSearchTask,
        get_voice_connector::GetVoiceConnector,
        get_voice_connector_emergency_calling_configuration::GetVoiceConnectorEmergencyCallingConfiguration,
        get_voice_connector_external_systems_configuration::GetVoiceConnectorExternalSystemsConfiguration,
        get_voice_connector_group::GetVoiceConnectorGroup,
        get_voice_connector_logging_configuration::GetVoiceConnectorLoggingConfiguration,
        get_voice_connector_origination::GetVoiceConnectorOrigination,
        get_voice_connector_proxy::GetVoiceConnectorProxy,
        get_voice_connector_streaming_configuration::GetVoiceConnectorStreamingConfiguration,
        get_voice_connector_termination::GetVoiceConnectorTermination,
        get_voice_connector_termination_health::GetVoiceConnectorTerminationHealth,
        get_voice_profile::GetVoiceProfile,
        get_voice_profile_domain::GetVoiceProfileDomain,
        get_voice_tone_analysis_task::GetVoiceToneAnalysisTask,
        list_phone_number_orders::ListPhoneNumberOrders,
        list_phone_numbers::ListPhoneNumbers,
        list_proxy_sessions::ListProxySessions,
        list_sip_media_applications::ListSipMediaApplications,
        list_sip_rules::ListSipRules,
        list_supported_phone_number_countries::ListSupportedPhoneNumberCountries,
        list_tags_for_resource::ListTagsForResource,
        list_voice_connector_groups::ListVoiceConnectorGroups,
        list_voice_connector_termination_credentials::ListVoiceConnectorTerminationCredentials,
        list_voice_connectors::ListVoiceConnectors,
        list_voice_profile_domains::ListVoiceProfileDomains,
        list_voice_profiles::ListVoiceProfiles,
        put_sip_media_application_alexa_skill_configuration::PutSipMediaApplicationAlexaSkillConfiguration,
        put_sip_media_application_logging_configuration::PutSipMediaApplicationLoggingConfiguration,
        put_voice_connector_emergency_calling_configuration::PutVoiceConnectorEmergencyCallingConfiguration,
        put_voice_connector_external_systems_configuration::PutVoiceConnectorExternalSystemsConfiguration,
        put_voice_connector_logging_configuration::PutVoiceConnectorLoggingConfiguration,
        put_voice_connector_origination::PutVoiceConnectorOrigination,
        put_voice_connector_proxy::PutVoiceConnectorProxy,
        put_voice_connector_streaming_configuration::PutVoiceConnectorStreamingConfiguration,
        put_voice_connector_termination::PutVoiceConnectorTermination,
        put_voice_connector_termination_credentials::PutVoiceConnectorTerminationCredentials,
        restore_phone_number::RestorePhoneNumber,
        search_available_phone_numbers::SearchAvailablePhoneNumbers,
        start_speaker_search_task::StartSpeakerSearchTask,
        start_voice_tone_analysis_task::StartVoiceToneAnalysisTask,
        stop_speaker_search_task::StopSpeakerSearchTask,
        stop_voice_tone_analysis_task::StopVoiceToneAnalysisTask,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_global_settings::UpdateGlobalSettings,
        update_phone_number::UpdatePhoneNumber,
        update_phone_number_settings::UpdatePhoneNumberSettings,
        update_proxy_session::UpdateProxySession,
        update_sip_media_application::UpdateSipMediaApplication,
        update_sip_media_application_call::UpdateSipMediaApplicationCall,
        update_sip_rule::UpdateSipRule,
        update_voice_connector::UpdateVoiceConnector,
        update_voice_connector_group::UpdateVoiceConnectorGroup,
        update_voice_profile::UpdateVoiceProfile,
        update_voice_profile_domain::UpdateVoiceProfileDomain,
        validate_e911_address::ValidateE911Address,
    );
    table
}

#[cfg(test)]
mod tests {
    use super::table;
    use std::sync::Arc;

    /// Every operation this crate holds a handler for, read off the `//! @op <Name>` header of
    /// each file in `src/ops/` rather than written out here — which is the SAME place the
    /// build's scaffold reader takes this service's generated routing table from, so the
    /// enumeration above cannot drift from the handlers: an operation left out of it fails
    /// this test instead of silently falling back to the generated table.
    fn served_operations() -> Vec<String> {
        let ops = ::std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ops");
        let mut named: Vec<String> = ::std::fs::read_dir(&ops)
            .expect("this crate's operation handlers")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "rs"))
            .filter_map(|path| ::std::fs::read_to_string(path).ok())
            .filter_map(|text| {
                text.lines()
                    .find_map(|line| line.trim().strip_prefix("//! @op ").map(str::trim))
                    .filter(|name| !name.is_empty())
                    .map(::std::string::ToString::to_string)
            })
            .collect();
        named.sort();
        named
    }

    /// Every operation this crate serves is filed under the key the protocol resolves — its
    /// modelled operation name — and nothing else is.
    #[test]
    fn every_served_operation_is_filed_behind_the_wrapper() {
        let table = table(&Arc::new(()));
        let served = served_operations();
        assert!(
            served.len() > 90,
            "expected a handler per operation of this model's surface, got {} operation(s)",
            served.len()
        );
        for name in &served {
            assert!(
                table.get(name).is_some(),
                "case {name:?}: expected the operation to be served behind the quoting wrapper"
            );
        }
        // Names this crate holds no handler for: one the model binds without one, and one no
        // model declares.
        for name in ["GetGlobalSettings", "ListAvailableVoiceConnectorRegions", "Nonesuch"] {
            assert!(
                table.get(name).is_none(),
                "case {name:?}: expected no row for a name this crate serves no handler for"
            );
        }
    }
}
