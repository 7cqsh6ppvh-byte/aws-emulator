// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every call it serves — accepted and REFUSED alike — is a
//! management event of `lightsail.amazonaws.com`, recorded in the account's event history
//! where CloudTrail's `LookupEvents` reads it.
//!
//! Every control-plane call of an account is a management event, read-only calls included,
//! which makes the recording a property of SERVING a call and not of any one operation — so
//! it is not written per handler: an operation that records its own call records the same
//! facts as its neighbour, and an operation nobody remembered to edit records nothing at
//! all. The shared wrapper ([`service_common::audited_operation`]) is handed the
//! deserialized input before the handler runs, the handler's own `Result` after, and the
//! rendered response last; this module is only what THIS service contributes to each
//! record:
//!
//! * its `eventSource` ([`EVENT_SOURCE`]);
//! * the Region and the account the call was served for;
//! * the request and response members whose values its records WITHHOLD
//!   ([`SENSITIVE_MEMBERS`]); and
//! * which operations REPORT state and which CHANGE it — the one fact a record cannot read
//!   off a request, so it is stated per operation in [`audited_table`].
//!
//! Every request this service serves reaches that table, because it is the routing table
//! this service's definition answers with
//! ([`service_common::audited_operation::AuditedDefinition`]), so no request can be served
//! by a path that records nothing.
//!
//! A call this emulator has not implemented answers 501 and is NOT recorded: the wrapper
//! drops it, because event history is the record of the calls an account's APIs actually
//! served.
//!
//! # What bounds the recording
//!
//! Every served call appends ONE record to the account's log, so the log is a store a caller
//! can grow per request. It is not this module's to bound and it is bounded where it lives:
//! `service_common::management_events` caps it twice over on its WRITE path — by count
//! (`MAX_RECORDED_EVENTS`, oldest dropped first) and by age (`EVENT_RETENTION`, the 90-day
//! window `LookupEvents` serves) — so a caller looping on any Lightsail write cannot grow it
//! without end. What one record itself holds is capped there too, and the values a record
//! must not carry at all are [`SENSITIVE_MEMBERS`] below.

use std::sync::Arc;

use service_common::audited_operation::{AuditedService, AuditedTable, CallKind};
use service_common::management_events::{ManagementEventLog, RecordedSession, ServedApiCall};
use smithy_server_runtime::{OperationContext, OperationRoutingTable, PreDispatchProtocol};

/// The `eventSource` every record of this service carries.
///
/// The model's own answer and not a name assembled here:
/// `smithy_query(query="service_info")` reports
/// `awsService.cloudTrailEventSource: lightsail.amazonaws.com` — the same
/// `<endpointPrefix>.amazonaws.com` form CloudTrail stamps on every event.
pub const EVENT_SOURCE: &str = "lightsail.amazonaws.com";

/// The members this service's records carry CloudTrail's redaction literal for instead of
/// the value the call carried.
///
/// Each name is one the model marks `@sensitive` at every member it reaches, so a record
/// cannot disclose a value the serving API itself withholds. Read off the model
/// (`smithy_query(query="operation",operation="CreateKeyPair,CreateBucketAccessKey,CreateRelationalDatabase,UpdateRelationalDatabase,SetupInstanceHttps")`
/// and `smithy_query(query="shape",shape="AccessKey,ContainerServiceRegistryLogin,InstanceAccessDetails,PasswordData,Session")`):
///
/// * `privateKeyBase64` — the private half of a minted key pair (`SensitiveBase64`);
/// * `privateKey`, `password`, `ciphertext` — the temporary SSH key, the RDP password and
///   its ciphertext, and the container image registry password (`SensitiveString`);
/// * `masterUserPassword` — a managed database's master password (`SensitiveString`);
/// * `accessKeyId`, `secretAccessKey` — a bucket access key's two halves
///   (`IAMAccessKeyId`, `SensitiveNonEmptyString`);
/// * `emailAddress` — the address an HTTPS setup is requested with (`EmailAddress`);
/// * `url` — a GUI session's URL (`Session$url`, `SensitiveNonEmptyString`), which carries
///   the token that opens that session. A record names its members and not the shapes they
///   were reached through, so every `url` value is withheld rather than the session's alone:
///   disclosing a session URL into event history would hand it to every reader of the
///   account's audit trail.
///
/// The set is by member NAME, so it holds for every operation carrying a member of that
/// name — the secret on a create and the same secret on an update are both withheld.
pub const SENSITIVE_MEMBERS: &[&str] = &[
    "accessKeyId",
    "ciphertext",
    "emailAddress",
    "masterUserPassword",
    "password",
    "privateKey",
    "privateKeyBase64",
    "secretAccessKey",
    "url",
];

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail reads — so it is generic over the engine type exactly as the service is.
pub struct LightsailAudit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> LightsailAudit<Eng> {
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

impl<Eng: Send + Sync + 'static> AuditedService for LightsailAudit<Eng> {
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

    fn recorded_session(&self, access_key_id: &str) -> Option<RecordedSession> {
        // The account's own session directory, so a call made with a role session is
        // recorded as that session: the shared store the minting service wrote it to.
        ::service_common::on_behalf_of_calls::session_audit_directory(&*self.engine)
            .and_then(|directory| directory.lock().session(access_key_id).cloned())
    }

    fn event_source(&self) -> &'static str {
        EVENT_SOURCE
    }

    fn region(&self, ctx: &OperationContext<'_>) -> String {
        // The Region the call was served in, read the way every handler of this service
        // reads it — which is also the Region of every record the call touches.
        crate::state::request_region(ctx.parts())
    }

    fn account_id(&self) -> String {
        ::engine::emulator_account_id().to_string()
    }

    // `resources` is the shared recorder's default: none. The pairs CloudTrail reports in an
    // event's `Resources` are not this service's to invent — a record naming a resource
    // nothing measured would be reported to a lookup by `ResourceName` as fact — so a record
    // of a call to this service carries the call, its parameters and its outcome, and no
    // resource list.

    fn sensitive_members(&self) -> &'static [&'static str] {
        SENSITIVE_MEMBERS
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

/// Serve one operation of this service audited, as a call of the stated kind: `reports`
/// for an operation that only REPORTS state, `mutates` for one that CHANGES the account's
/// resources — which is the event's `readOnly`, and what a lookup can filter on.
macro_rules! audited {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident => $kind:ident ),* $(,)?
    ) => {{
        $(
            $table.serve(
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                $kind(),
            );
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine and
/// served behind the audit recorder.
///
/// EVERY one is here, the ones this emulator has not implemented included: a stub answers
/// 501 and the wrapper records nothing for it, so an operation implemented later is
/// auditable the moment it serves a call rather than when someone remembers to add it.
///
/// The kind per row is the operation's own semantics: `reports` for the `Get*` readers and
/// `IsVpcPeered`, which answer what the account holds and change none of it, and `mutates`
/// for every operation that allocates, creates, changes, attaches, detaches, starts, stops
/// or removes something the account then holds — `CheckSubdomainAvailability` included,
/// since it "optionally, reserves the subdomain for your account", and the `Create*`
/// operations that mint a credential or a session, since what the account holds afterwards
/// is a credential it did not hold before.
pub fn audited_table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let recorder = Arc::new(LightsailAudit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(recorder, JSON_ENVELOPE);
    audited!(
        table, engine,
        allocate_static_ip::AllocateStaticIp => mutates,
        attach_certificate_to_distribution::AttachCertificateToDistribution => mutates,
        attach_disk::AttachDisk => mutates,
        attach_instances_to_load_balancer::AttachInstancesToLoadBalancer => mutates,
        attach_load_balancer_tls_certificate::AttachLoadBalancerTlsCertificate => mutates,
        attach_static_ip::AttachStaticIp => mutates,
        check_subdomain_availability::CheckSubdomainAvailability => mutates,
        close_instance_public_ports::CloseInstancePublicPorts => mutates,
        copy_snapshot::CopySnapshot => mutates,
        create_bucket::CreateBucket => mutates,
        create_bucket_access_key::CreateBucketAccessKey => mutates,
        create_certificate::CreateCertificate => mutates,
        create_cloud_formation_stack::CreateCloudFormationStack => mutates,
        create_contact_method::CreateContactMethod => mutates,
        create_container_service::CreateContainerService => mutates,
        create_container_service_deployment::CreateContainerServiceDeployment => mutates,
        create_container_service_registry_login::CreateContainerServiceRegistryLogin => mutates,
        create_disk::CreateDisk => mutates,
        create_disk_from_snapshot::CreateDiskFromSnapshot => mutates,
        create_disk_snapshot::CreateDiskSnapshot => mutates,
        create_distribution::CreateDistribution => mutates,
        create_domain::CreateDomain => mutates,
        create_domain_entry::CreateDomainEntry => mutates,
        create_gui_session_access_details::CreateGUISessionAccessDetails => mutates,
        create_instance_snapshot::CreateInstanceSnapshot => mutates,
        create_instances::CreateInstances => mutates,
        create_instances_from_snapshot::CreateInstancesFromSnapshot => mutates,
        create_key_pair::CreateKeyPair => mutates,
        create_load_balancer::CreateLoadBalancer => mutates,
        create_load_balancer_tls_certificate::CreateLoadBalancerTlsCertificate => mutates,
        create_relational_database::CreateRelationalDatabase => mutates,
        create_relational_database_from_snapshot::CreateRelationalDatabaseFromSnapshot => mutates,
        create_relational_database_snapshot::CreateRelationalDatabaseSnapshot => mutates,
        create_subdomain::CreateSubdomain => mutates,
        delete_alarm::DeleteAlarm => mutates,
        delete_auto_snapshot::DeleteAutoSnapshot => mutates,
        delete_bucket::DeleteBucket => mutates,
        delete_bucket_access_key::DeleteBucketAccessKey => mutates,
        delete_certificate::DeleteCertificate => mutates,
        delete_contact_method::DeleteContactMethod => mutates,
        delete_container_image::DeleteContainerImage => mutates,
        delete_container_service::DeleteContainerService => mutates,
        delete_disk::DeleteDisk => mutates,
        delete_disk_snapshot::DeleteDiskSnapshot => mutates,
        delete_distribution::DeleteDistribution => mutates,
        delete_domain::DeleteDomain => mutates,
        delete_domain_entry::DeleteDomainEntry => mutates,
        delete_instance::DeleteInstance => mutates,
        delete_instance_snapshot::DeleteInstanceSnapshot => mutates,
        delete_key_pair::DeleteKeyPair => mutates,
        delete_known_host_keys::DeleteKnownHostKeys => mutates,
        delete_load_balancer::DeleteLoadBalancer => mutates,
        delete_load_balancer_tls_certificate::DeleteLoadBalancerTlsCertificate => mutates,
        delete_relational_database::DeleteRelationalDatabase => mutates,
        delete_relational_database_snapshot::DeleteRelationalDatabaseSnapshot => mutates,
        delete_subdomain::DeleteSubdomain => mutates,
        detach_certificate_from_distribution::DetachCertificateFromDistribution => mutates,
        detach_disk::DetachDisk => mutates,
        detach_instances_from_load_balancer::DetachInstancesFromLoadBalancer => mutates,
        detach_static_ip::DetachStaticIp => mutates,
        disable_add_on::DisableAddOn => mutates,
        download_default_key_pair::DownloadDefaultKeyPair => reports,
        enable_add_on::EnableAddOn => mutates,
        export_snapshot::ExportSnapshot => mutates,
        get_active_names::GetActiveNames => reports,
        get_alarms::GetAlarms => reports,
        get_auto_snapshots::GetAutoSnapshots => reports,
        get_blueprints::GetBlueprints => reports,
        get_bucket_access_keys::GetBucketAccessKeys => reports,
        get_bucket_bundles::GetBucketBundles => reports,
        get_bucket_metric_data::GetBucketMetricData => reports,
        get_buckets::GetBuckets => reports,
        get_bundles::GetBundles => reports,
        get_certificates::GetCertificates => reports,
        get_cloud_formation_stack_records::GetCloudFormationStackRecords => reports,
        get_contact_methods::GetContactMethods => reports,
        get_container_api_metadata::GetContainerAPIMetadata => reports,
        get_container_images::GetContainerImages => reports,
        get_container_log::GetContainerLog => reports,
        get_container_service_deployments::GetContainerServiceDeployments => reports,
        get_container_service_metric_data::GetContainerServiceMetricData => reports,
        get_container_service_powers::GetContainerServicePowers => reports,
        get_container_services::GetContainerServices => reports,
        get_cost_estimate::GetCostEstimate => reports,
        get_disk::GetDisk => reports,
        get_disk_snapshot::GetDiskSnapshot => reports,
        get_disk_snapshots::GetDiskSnapshots => reports,
        get_disks::GetDisks => reports,
        get_distribution_bundles::GetDistributionBundles => reports,
        get_distribution_latest_cache_reset::GetDistributionLatestCacheReset => reports,
        get_distribution_metric_data::GetDistributionMetricData => reports,
        get_distributions::GetDistributions => reports,
        get_domain::GetDomain => reports,
        get_domains::GetDomains => reports,
        get_export_snapshot_records::GetExportSnapshotRecords => reports,
        get_instance::GetInstance => reports,
        get_instance_access_details::GetInstanceAccessDetails => reports,
        get_instance_metric_data::GetInstanceMetricData => reports,
        get_instance_port_states::GetInstancePortStates => reports,
        get_instance_snapshot::GetInstanceSnapshot => reports,
        get_instance_snapshots::GetInstanceSnapshots => reports,
        get_instance_state::GetInstanceState => reports,
        get_instances::GetInstances => reports,
        get_key_pair::GetKeyPair => reports,
        get_key_pairs::GetKeyPairs => reports,
        get_load_balancer::GetLoadBalancer => reports,
        get_load_balancer_metric_data::GetLoadBalancerMetricData => reports,
        get_load_balancer_tls_certificates::GetLoadBalancerTlsCertificates => reports,
        get_load_balancer_tls_policies::GetLoadBalancerTlsPolicies => reports,
        get_load_balancers::GetLoadBalancers => reports,
        get_operation::GetOperation => reports,
        get_operations::GetOperations => reports,
        get_operations_for_resource::GetOperationsForResource => reports,
        get_profile::GetProfile => reports,
        get_regions::GetRegions => reports,
        get_relational_database::GetRelationalDatabase => reports,
        get_relational_database_blueprints::GetRelationalDatabaseBlueprints => reports,
        get_relational_database_bundles::GetRelationalDatabaseBundles => reports,
        get_relational_database_events::GetRelationalDatabaseEvents => reports,
        get_relational_database_log_events::GetRelationalDatabaseLogEvents => reports,
        get_relational_database_log_streams::GetRelationalDatabaseLogStreams => reports,
        get_relational_database_master_user_password::GetRelationalDatabaseMasterUserPassword
            => reports,
        get_relational_database_metric_data::GetRelationalDatabaseMetricData => reports,
        get_relational_database_parameters::GetRelationalDatabaseParameters => reports,
        get_relational_database_snapshot::GetRelationalDatabaseSnapshot => reports,
        get_relational_database_snapshots::GetRelationalDatabaseSnapshots => reports,
        get_relational_databases::GetRelationalDatabases => reports,
        get_setup_history::GetSetupHistory => reports,
        get_static_ip::GetStaticIp => reports,
        get_static_ips::GetStaticIps => reports,
        get_subdomains::GetSubdomains => reports,
        import_key_pair::ImportKeyPair => mutates,
        is_vpc_peered::IsVpcPeered => reports,
        open_instance_public_ports::OpenInstancePublicPorts => mutates,
        peer_vpc::PeerVpc => mutates,
        put_alarm::PutAlarm => mutates,
        put_instance_public_ports::PutInstancePublicPorts => mutates,
        reboot_instance::RebootInstance => mutates,
        reboot_relational_database::RebootRelationalDatabase => mutates,
        register_container_image::RegisterContainerImage => mutates,
        release_static_ip::ReleaseStaticIp => mutates,
        reset_distribution_cache::ResetDistributionCache => mutates,
        send_contact_method_verification::SendContactMethodVerification => mutates,
        set_ip_address_type::SetIpAddressType => mutates,
        set_resource_access_for_bucket::SetResourceAccessForBucket => mutates,
        setup_instance_https::SetupInstanceHttps => mutates,
        start_gui_session::StartGUISession => mutates,
        start_instance::StartInstance => mutates,
        start_relational_database::StartRelationalDatabase => mutates,
        stop_gui_session::StopGUISession => mutates,
        stop_instance::StopInstance => mutates,
        stop_relational_database::StopRelationalDatabase => mutates,
        tag_resource::TagResource => mutates,
        test_alarm::TestAlarm => mutates,
        untag_resource::UntagResource => mutates,
        unpeer_vpc::UnpeerVpc => mutates,
        update_bucket::UpdateBucket => mutates,
        update_bucket_bundle::UpdateBucketBundle => mutates,
        update_container_service::UpdateContainerService => mutates,
        update_distribution::UpdateDistribution => mutates,
        update_distribution_bundle::UpdateDistributionBundle => mutates,
        update_domain_entry::UpdateDomainEntry => mutates,
        update_instance_metadata_options::UpdateInstanceMetadataOptions => mutates,
        update_load_balancer_attribute::UpdateLoadBalancerAttribute => mutates,
        update_relational_database::UpdateRelationalDatabase => mutates,
        update_relational_database_parameters::UpdateRelationalDatabaseParameters => mutates,
        update_subdomain_association::UpdateSubdomainAssociation => mutates,
    );
    table.finish()
}
