// SPDX-License-Identifier: CC0-1.0

//! How this service answers a request a MODELLED constraint refuses: in the
//! `ValidationException` its own model declares, carrying every member that shape
//! requires.
//!
//! RULE: `com.amazonaws.location#ValidationException` requires `Message`, `Reason`
//! and `FieldList` — `smithy_query(query="shape",shape="ValidationException")`
//! reports all three `required`, with `jsonName`s "message", "reason" and
//! "fieldList" — so every refusal this service states carries the reason naming the
//! failure's class and one `fieldList` entry per offending member, whichever layer
//! raised it. A handler-raised refusal already does
//! ([`crate::state::field_validation_exception`]); this module is the same body for
//! the refusals the request BOUNDARY raises, built by
//! [`crate::state::constraint_validation_exception`].
//!
//! # Why it has to be applied here
//!
//! A value outside a modelled constraint never reaches a handler: the framework's
//! own walk refuses it and renders that refusal through its pre-dispatch envelope,
//! which carries an error code and ONE message and has no member for anything else
//! (`vendor/smithy-server-runtime/src/pre_dispatch.rs`), and
//! `Service::override_refusal` can replace only those two. A client branching on
//! `reason`, or pointing a form field at `fieldList[].name`, is then handed
//! nothing, and a strict SDK deserialization finds null where the model declares an
//! enum and a list.
//!
//! The seam that CAN answer in a modelled shape is an operation wrapper handed back
//! from `Service::override_operation`: it sees the request before the framework's
//! walk renders anything, so [`InModelledEnvelope`] collects the refusal itself —
//! with the framework's OWN deserializer and constraint walk, so it cannot find a
//! different set of violations from the walk that follows it — and serializes the
//! model's `ValidationException` through this service's own protocol. Nothing else
//! is re-implemented: a request this wrapper does not refuse is handed to the
//! generated `ErasedOperation::run`, which owns deserialize -> validate -> handle
//! -> serialize, telemetry and every modelled error.
//!
//! The violations are the framework's as it stored them, rather than one of the
//! echo-restoring walks in `service_common::validation`: those rewrite the value
//! half of a clause — one of them un-redacting a value the walk withheld from a
//! `@sensitive` member — and this service's sentences state the member and the rule
//! it broke without echoing the value at all.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::SerdeError;
use aws_smithy_schema_server::{constraints, ProtocolError};
use smithy_server_runtime::{
    BoxFuture, DeserializableStruct, ErasedOperation, Operation, OperationContext,
    OperationRoutingTable, ServerHttpProtocol, Service, Violation, ViolationKind,
};

use crate::ops::types::shared_types::SCHEMA_VALIDATION_EXCEPTION;

/// One modelled operation, served with the refusals it owes stated in this
/// service's own `ValidationException`.
///
/// The cost is DELIBERATE: a request that IS refused is read twice, once here and
/// once by the walk, because the framework hands no already-built input to an
/// operation. Both reads are the framework's own, over bytes its body limits
/// already bound.
pub struct InModelledEnvelope<O> {
    operation: O,
}

impl<O> InModelledEnvelope<O> {
    /// Wrap one operation, already constructed from the shared engine.
    pub fn new(operation: O) -> Self {
        Self { operation }
    }
}

impl<O> ErasedOperation for InModelledEnvelope<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The protocol is read, used and dropped before the await below: it is
            // reached through `&dyn ErasedServiceDefinition`, which is not `Sync`,
            // and this future is.
            {
                let protocol = served_protocol(svc);
                let violations = refused_by::<O>(protocol, req);
                if let Some(refusal) = validation_exception(protocol, &violations) {
                    return refusal;
                }
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not
    /// change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The protocol the framework's own dispatch sequence reads this service's requests
/// with: the author's `Service::override_protocol` where it states one — this
/// service's does ([`super::date_time_timestamps`]) — else the model-derived codec.
///
/// The SAME codec, so a value this wrapper reads is the value the walk behind it
/// reads.
fn served_protocol(svc: &dyn Service) -> &dyn ServerHttpProtocol {
    svc.override_protocol()
        .unwrap_or_else(|| svc.definition().protocol())
}

/// Every violation that refuses `req` before `O`'s handler runs: a `@required`
/// member absent, or a value outside a declared constraint. Empty when the request
/// is valid, and empty for a failure that is NOT a refusal — a body the codec
/// cannot read at all is a serialization failure, which the framework answers in
/// its own envelope.
///
/// Both classes come from the framework's own machinery (the protocol's
/// deserializer and `constraints::validate` over the built input), so this cannot
/// find a different set of violations from the walk that follows it.
fn refused_by<O: Operation>(protocol: &dyn ServerHttpProtocol, req: &RtRequest) -> Vec<Violation> {
    let mut deserializer = match protocol.deserialize_input(req, O::INPUT_SCHEMA) {
        Ok(deserializer) => deserializer,
        // A refusal the PROTOCOL made while reading the request states the same
        // thing the walk states — values the request carried are not ones the shape
        // admits — so it is the same refusal here.
        Err(ProtocolError::Invalid(violations)) => return violations,
        Err(_) => return Vec::new(),
    };
    match <O::Input as DeserializableStruct>::deserialize(&mut *deserializer) {
        Ok(input) => constraints::validate(&input, O::INPUT_SCHEMA),
        // Absence is found while READING the request and a bad value while walking
        // what was read; to a caller they are one refusal, so they are one here.
        Err(SerdeError::MissingMember { member_name }) => vec![Violation {
            path: member_name,
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        }],
        Err(_) => Vec::new(),
    }
}

/// This service's answer to `violations`: the modelled `ValidationException` at the
/// status its shape declares, serialized through the model's own schema.
///
/// `None` when there is nothing to refuse, and when the error could not be
/// serialized at all — which leaves the framework's walk to refuse the request in
/// its own envelope rather than answering a 400 that drops the diagnosis.
fn validation_exception(
    protocol: &dyn ServerHttpProtocol,
    violations: &[Violation],
) -> Option<RtResponse> {
    let refused = crate::state::constraint_validation_exception(violations)?;
    protocol
        .serialize_error(
            &refused,
            &SCHEMA_VALIDATION_EXCEPTION,
            crate::state::VALIDATION_EXCEPTION_CODE,
            crate::state::VALIDATION_EXCEPTION_STATUS,
        )
        .ok()
}

/// Wire one `crate::ops::<module>::<Operation>` per line into `table`, each wrapped
/// in [`InModelledEnvelope`] and keyed by its operation shape name — the routing key
/// `ServerProtocol::routing_key` resolves and the generated table is keyed by.
macro_rules! wrap_operations {
    ($table:expr, $engine:expr, $($module:ident :: $operation:ident),+ $(,)?) => {
        $(
            $table.add_operation(
                stringify!($operation),
                ::std::boxed::Box::new(InModelledEnvelope::new(
                    crate::ops::$module::$operation::new(::std::sync::Arc::clone(&$engine)),
                )) as ::std::boxed::Box<dyn ErasedOperation>,
            );
        )+
    };
}

/// Every operation of this service, each served behind [`InModelledEnvelope`] and
/// built from the SAME shared engine the generated table's copy is built from, so a
/// wrapped operation reads and writes the one store.
///
/// Every operation, not only the ones a recording exercised: the refusal a modelled
/// constraint owes is the same refusal whichever operation declared the member, and
/// every operation of this model declares `ValidationException`.
pub fn in_modelled_envelope<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    wrap_operations!(
        table,
        engine,
        associate_tracker_consumer::AssociateTrackerConsumer,
        batch_delete_device_position_history::BatchDeleteDevicePositionHistory,
        batch_delete_geofence::BatchDeleteGeofence,
        batch_evaluate_geofences::BatchEvaluateGeofences,
        batch_get_device_position::BatchGetDevicePosition,
        batch_put_geofence::BatchPutGeofence,
        batch_update_device_position::BatchUpdateDevicePosition,
        calculate_route::CalculateRoute,
        calculate_route_matrix::CalculateRouteMatrix,
        cancel_job::CancelJob,
        create_geofence_collection::CreateGeofenceCollection,
        create_key::CreateKey,
        create_map::CreateMap,
        create_place_index::CreatePlaceIndex,
        create_route_calculator::CreateRouteCalculator,
        create_tracker::CreateTracker,
        delete_geofence_collection::DeleteGeofenceCollection,
        delete_key::DeleteKey,
        delete_map::DeleteMap,
        delete_place_index::DeletePlaceIndex,
        delete_route_calculator::DeleteRouteCalculator,
        delete_tracker::DeleteTracker,
        describe_geofence_collection::DescribeGeofenceCollection,
        describe_key::DescribeKey,
        describe_map::DescribeMap,
        describe_place_index::DescribePlaceIndex,
        describe_route_calculator::DescribeRouteCalculator,
        describe_tracker::DescribeTracker,
        disassociate_tracker_consumer::DisassociateTrackerConsumer,
        forecast_geofence_events::ForecastGeofenceEvents,
        get_device_position::GetDevicePosition,
        get_device_position_history::GetDevicePositionHistory,
        get_geofence::GetGeofence,
        get_job::GetJob,
        get_map_glyphs::GetMapGlyphs,
        get_map_sprites::GetMapSprites,
        get_map_style_descriptor::GetMapStyleDescriptor,
        get_map_tile::GetMapTile,
        get_place::GetPlace,
        list_device_positions::ListDevicePositions,
        list_geofence_collections::ListGeofenceCollections,
        list_geofences::ListGeofences,
        list_jobs::ListJobs,
        list_keys::ListKeys,
        list_maps::ListMaps,
        list_place_indexes::ListPlaceIndexes,
        list_route_calculators::ListRouteCalculators,
        list_tags_for_resource::ListTagsForResource,
        list_tracker_consumers::ListTrackerConsumers,
        list_trackers::ListTrackers,
        put_geofence::PutGeofence,
        search_place_index_for_position::SearchPlaceIndexForPosition,
        search_place_index_for_suggestions::SearchPlaceIndexForSuggestions,
        search_place_index_for_text::SearchPlaceIndexForText,
        start_job::StartJob,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_geofence_collection::UpdateGeofenceCollection,
        update_key::UpdateKey,
        update_map::UpdateMap,
        update_place_index::UpdatePlaceIndex,
        update_route_calculator::UpdateRouteCalculator,
        update_tracker::UpdateTracker,
        verify_device_position::VerifyDevicePosition,
    );
    table
}
