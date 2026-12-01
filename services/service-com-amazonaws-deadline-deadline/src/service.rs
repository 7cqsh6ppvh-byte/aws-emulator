// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-deadline-deadline` service: how it claims requests and how it words the
//! failures the framework hands back.
//!
//! EDIT THIS FILE. It is emitted once with working defaults and is never
//! regenerated, so a choice made here survives adding another service or
//! re-running the generator.
//!
//! `EmulatedService` is what the router mounts (`EmulatedService::new(engine)`).
//! It wraps the generated [`ServiceDefinition`], which carries the model-derived half
//! of this service — its identity, its wire protocol, and its operation routing
//! table — built from the Smithy model at compile time. You do not edit the
//! entry; you edit the behavioral seams below.
//!
//! Five opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. The default returns `None`, so every request resolves through the
//!   generated routing table. Return `Some(op)` to route one yourself.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. The default returns `None`, keeping the framework's
//!   wording. See the inline note on that method for how to reword.
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! A sixth seam, `override_protocol`, is the one this service DOES take: every timestamp
//! shape of this model declares `@timestampFormat("date-time")`, so each instant it
//! reports is an RFC 3339 string rather than the protocol's default epoch-seconds number,
//! and a date-time string a request carries for one is read back the same way.
//!
//! `override_operation` is the other: every modelled operation is served behind this
//! service's FRONT DOOR ([`service_common::front_door::FrontDoorTable`]), because a request a
//! modelled constraint refuses is worded by the layer that found the value and WHERE in the
//! request a member travels is what tells those layers apart — a fact `override_refusal` is
//! handed no request and no operation to read. The door reads it off each operation's own
//! input schema and asks [`validation`] for the words of the values the URI carries and
//! [`constraint_refusal`] for the words of the body's own schema validator.

/// How this service words a refusal of a resource id that does not match its modelled
/// pattern, which is the one class the values a request carries in its URI are reworded in.
mod validation;

/// How this service words a refusal of a value its request carries in its BODY.
pub mod constraint_refusal;

use service_common::front_door::FrontDoorTable;
use smithy_server_runtime::{http, ErasedOperation, OperationRoutingTable, Service};
use std::sync::Arc;

/// Serve one `crate::ops::<module>::<Operation>` per line behind this service's front door,
/// keyed by its own modelled name — the routing key `ServerHttpProtocol::routing_key`
/// resolves and the generated table is keyed by
/// ([`FrontDoorTable::serve`](service_common::front_door::FrontDoorTable::serve)).
///
/// Every operation of the service is listed, because the rule the door applies is the
/// service's own and not one operation's; `every_modelled_operation_is_served_behind_the_front_door`
/// holds this list to the model's own operation set.
macro_rules! serve_behind_the_front_door {
    ($door:expr, $engine:expr, $($module:ident :: $operation:ident),+ $(,)?) => {
        $(
            $door.serve(crate::ops::$module::$operation::new(::std::sync::Arc::clone(&$engine)));
        )+
    };
}

/// The `com-amazonaws-deadline-deadline` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// This service's wire protocol, built ONCE here because
    /// [`Service::override_protocol`] hands back a borrow of it.
    protocol: service_common::date_time_json::DateTimeRestJson,
    /// The same modelled operations the generated table holds, each served behind this
    /// service's front door and built from the SAME shared engine, so a door and the operation
    /// behind it read and write the one store. Keyed by the routing key the protocol resolves,
    /// and held on the service because [`Service::override_operation`] hands back a borrow of
    /// `self`.
    front_door: OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        // The two wordings this service's front door states: its body-schema layer's
        // findings ([`constraint_refusal`]), and the one class it words for the values a
        // request carries in its URI ([`validation`]).
        let mut front_door = FrontDoorTable::worded_with_uri(
            constraint_refusal::body_findings,
            validation::refused,
        );
        serve_behind_the_front_door!(
            front_door,
            engine,
            associate_member_to_farm::AssociateMemberToFarm,
            associate_member_to_fleet::AssociateMemberToFleet,
            associate_member_to_job::AssociateMemberToJob,
            associate_member_to_queue::AssociateMemberToQueue,
            assume_fleet_role_for_read::AssumeFleetRoleForRead,
            assume_fleet_role_for_worker::AssumeFleetRoleForWorker,
            assume_queue_role_for_read::AssumeQueueRoleForRead,
            assume_queue_role_for_user::AssumeQueueRoleForUser,
            assume_queue_role_for_worker::AssumeQueueRoleForWorker,
            batch_get_job::BatchGetJob,
            batch_get_job_entity::BatchGetJobEntity,
            batch_get_session::BatchGetSession,
            batch_get_session_action::BatchGetSessionAction,
            batch_get_step::BatchGetStep,
            batch_get_task::BatchGetTask,
            batch_get_worker::BatchGetWorker,
            batch_update_job::BatchUpdateJob,
            batch_update_task::BatchUpdateTask,
            copy_job_template::CopyJobTemplate,
            create_budget::CreateBudget,
            create_farm::CreateFarm,
            create_fleet::CreateFleet,
            create_job::CreateJob,
            create_license_endpoint::CreateLicenseEndpoint,
            create_limit::CreateLimit,
            create_monitor::CreateMonitor,
            create_queue::CreateQueue,
            create_queue_environment::CreateQueueEnvironment,
            create_queue_fleet_association::CreateQueueFleetAssociation,
            create_queue_limit_association::CreateQueueLimitAssociation,
            create_storage_profile::CreateStorageProfile,
            create_worker::CreateWorker,
            delete_budget::DeleteBudget,
            delete_farm::DeleteFarm,
            delete_fleet::DeleteFleet,
            delete_license_endpoint::DeleteLicenseEndpoint,
            delete_limit::DeleteLimit,
            delete_metered_product::DeleteMeteredProduct,
            delete_monitor::DeleteMonitor,
            delete_queue::DeleteQueue,
            delete_queue_environment::DeleteQueueEnvironment,
            delete_queue_fleet_association::DeleteQueueFleetAssociation,
            delete_queue_limit_association::DeleteQueueLimitAssociation,
            delete_storage_profile::DeleteStorageProfile,
            delete_volume::DeleteVolume,
            delete_worker::DeleteWorker,
            disassociate_member_from_farm::DisassociateMemberFromFarm,
            disassociate_member_from_fleet::DisassociateMemberFromFleet,
            disassociate_member_from_job::DisassociateMemberFromJob,
            disassociate_member_from_queue::DisassociateMemberFromQueue,
            get_budget::GetBudget,
            get_farm::GetFarm,
            get_fleet::GetFleet,
            get_job::GetJob,
            get_license_endpoint::GetLicenseEndpoint,
            get_limit::GetLimit,
            get_monitor::GetMonitor,
            get_monitor_settings::GetMonitorSettings,
            get_queue::GetQueue,
            get_queue_environment::GetQueueEnvironment,
            get_queue_fleet_association::GetQueueFleetAssociation,
            get_queue_limit_association::GetQueueLimitAssociation,
            get_session::GetSession,
            get_session_action::GetSessionAction,
            get_sessions_statistics_aggregation::GetSessionsStatisticsAggregation,
            get_step::GetStep,
            get_storage_profile::GetStorageProfile,
            get_storage_profile_for_queue::GetStorageProfileForQueue,
            get_task::GetTask,
            get_volume::GetVolume,
            get_worker::GetWorker,
            list_available_metered_products::ListAvailableMeteredProducts,
            list_budgets::ListBudgets,
            list_farm_members::ListFarmMembers,
            list_farms::ListFarms,
            list_fleet_members::ListFleetMembers,
            list_fleets::ListFleets,
            list_job_members::ListJobMembers,
            list_job_parameter_definitions::ListJobParameterDefinitions,
            list_jobs::ListJobs,
            list_license_endpoints::ListLicenseEndpoints,
            list_limits::ListLimits,
            list_memberships::ListMemberships,
            list_metered_products::ListMeteredProducts,
            list_monitors::ListMonitors,
            list_queue_environments::ListQueueEnvironments,
            list_queue_fleet_associations::ListQueueFleetAssociations,
            list_queue_limit_associations::ListQueueLimitAssociations,
            list_queue_members::ListQueueMembers,
            list_queues::ListQueues,
            list_session_actions::ListSessionActions,
            list_sessions::ListSessions,
            list_sessions_for_worker::ListSessionsForWorker,
            list_step_consumers::ListStepConsumers,
            list_step_dependencies::ListStepDependencies,
            list_steps::ListSteps,
            list_storage_profiles::ListStorageProfiles,
            list_storage_profiles_for_queue::ListStorageProfilesForQueue,
            list_tags_for_resource::ListTagsForResource,
            list_tasks::ListTasks,
            list_volumes::ListVolumes,
            list_workers::ListWorkers,
            put_metered_product::PutMeteredProduct,
            search_jobs::SearchJobs,
            search_steps::SearchSteps,
            search_tasks::SearchTasks,
            search_workers::SearchWorkers,
            start_sessions_statistics_aggregation::StartSessionsStatisticsAggregation,
            tag_resource::TagResource,
            untag_resource::UntagResource,
            update_budget::UpdateBudget,
            update_farm::UpdateFarm,
            update_fleet::UpdateFleet,
            update_job::UpdateJob,
            update_limit::UpdateLimit,
            update_monitor::UpdateMonitor,
            update_monitor_settings::UpdateMonitorSettings,
            update_queue::UpdateQueue,
            update_queue_environment::UpdateQueueEnvironment,
            update_queue_fleet_association::UpdateQueueFleetAssociation,
            update_queue_limit_association::UpdateQueueLimitAssociation,
            update_session::UpdateSession,
            update_step::UpdateStep,
            update_storage_profile::UpdateStorageProfile,
            update_task::UpdateTask,
            update_worker::UpdateWorker,
            update_worker_schedule::UpdateWorkerSchedule,
        );
        Self {
            entry: crate::ServiceDefinition::new(engine),
            protocol: service_common::date_time_json::DateTimeRestJson::new(),
            front_door: front_door.finish(),
        }
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry.
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => false,
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Every modelled operation is served behind this service's front door, which refuses
        // a value outside a modelled constraint in the words of the layer that found it and
        // hands every other request to the very operation the generated table names (see the
        // module docs and [`constraint_refusal`]). A request this table cannot serve is
        // declined, so the router answers it as the unroutable request it is.
        let operation = self.definition().protocol().routing_key(req).ok()?;
        self.front_door.get(operation)
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
        let _ = req;
        None
    }

    fn override_framework_error(
        &self,
        error: &aws_smithy_schema_server::ProtocolError,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this on a transport-level failure it detects up front —
        // before (or instead of) naming an operation — such as a malformed
        // `aws-chunked` body. Returning `None` keeps the entry's protocol-correct
        // rendering. Return `Some(resp)` to reword that failure in your own
        // envelope. The error is borrowed, so the default renderer can still
        // consume it on `None`.
        let _ = error;
        None
    }

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // Every timestamp shape this model declares carries
        // `@timestampFormat("date-time")` — a resource's `createdAt`/`updatedAt`, a
        // session's `startedAt`/`endedAt`, a budget schedule's `startTime`/`endTime`, a
        // search filter's `dateTime` — and the model declares no other timestamp format
        // anywhere, so every instant this service reports is an RFC 3339 string rather
        // than the protocol's default epoch-seconds number, and a date-time string a
        // request carries for one of them is read back the same way. The schemas built
        // from the model carry no member-level format, so without this seam a declared
        // date-time member went out as a bare number. `tests/all/date_time_wire_form.rs`
        // pins both halves. The codec is otherwise the model's own `restJson1`.
        Some(&self.protocol)
    }
}

#[cfg(test)]
mod tests {
    //! That the SURFACE this service's front door stands in front of is the model's own.

    use super::*;

    /// The model that generated this crate, beside it.
    const MODEL_PATH: &str = "smithy-model/com-amazonaws-deadline-deadline.json";

    /// How many operations this service's model declares.
    ///
    /// Stated so the test below is a statement of this service's surface: a model that grows
    /// or shrinks fails here rather than quietly leaving a new operation outside the door.
    const MODELLED_OPERATIONS: usize = 127;

    /// RULE applied to the whole surface: every operation the model declares is served behind
    /// this service's front door, under the same key the generated routing table is keyed by.
    ///
    /// The names come from the MODEL rather than from a second hand-written list, so an
    /// operation added to the model and not to `serve_behind_the_front_door!` fails here
    /// instead of silently answering a constraint refusal in the framework's wording — and a
    /// key spelled differently from the generated table's fails here instead of silently never
    /// being reached by `override_operation`.
    #[test]
    fn every_modelled_operation_is_served_behind_the_front_door() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");
        let operations: Vec<&str> = shapes
            .iter()
            .filter(|(_, shape)| shape["type"] == "operation")
            .filter_map(|(id, _)| id.rsplit('#').next())
            .collect();
        assert_eq!(
            operations.len(),
            MODELLED_OPERATIONS,
            "case the model's surface: expected this service's {MODELLED_OPERATIONS} \
             operations, got {}",
            operations.len()
        );

        let service = EmulatedService::new(Arc::new(engine::InMemoryEngine::new()));
        for operation in operations {
            assert!(
                service.entry.routing_table().get(operation).is_some(),
                "case {operation}: the generated table keys an operation by its shape name; \
                 this one resolved to nothing, so the wrapper's key spelling is wrong"
            );
            assert!(
                service.front_door.get(operation).is_some(),
                "case {operation}: every modelled operation is served behind the front door; \
                 this one is missing from serve_behind_the_front_door!, so a value outside a \
                 modelled constraint is refused in the framework's wording instead of this \
                 service's"
            );
        }
    }
}
