// SPDX-License-Identifier: CC0-1.0

//! Which of this service's two endpoints is answering the request being served.
//!
//! This API is reached through two endpoints, and the MODEL says which operation belongs
//! to which: the eight image-set operations each carry an endpoint host prefix of
//! `runtime-`
//! (`smithy_query(query="operation",operation="GetImageSet",model_path="services/service-com-amazonaws-medicalimaging-ahigatewayservice/smithy-model/com-amazonaws-medicalimaging-ahigatewayservice.json")`),
//! and every other operation — the data stores, the DICOM import jobs and the tagging
//! calls — carries none. The two endpoints do not word a constraint violation the same
//! way: the control-plane endpoint states the standard `Value '<v>' at '<member>'` subject
//! for a value the request's QUERY STRING carried, where the data-plane endpoint names the
//! member alone ([`crate::state::constraint_clause`] applies the whole rule).
//!
//! So the one function that words a refusal has to know which endpoint is answering, and
//! the framework hands the service the request and the refusal at two different seams: the
//! whole request when it routes the operation
//! ([`smithy_server_runtime::Service::override_operation`]), the violations alone when it
//! refuses one ([`smithy_server_runtime::Service::override_refusal`]). The endpoint is
//! therefore RECORDED when the request is routed and READ when its refusal is worded.
//!
//! Both happen in the same synchronous stretch of the same request — the framework names
//! the operation, deserializes the request and validates it without yielding, so no other
//! request can be routed on this thread in between — which is what makes a thread-local
//! per-request state here. A refusal worded without that stretch (nothing routed on this
//! thread yet) reads [`RequestEndpoint::DataPlane`], the half of the rule that withholds
//! the value: the words of a refusal are never a reason to reflect a caller's value back
//! when the endpoint answering is unknown.

use std::cell::Cell;

/// The two endpoints this service answers on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestEndpoint {
    /// The data stores, the DICOM import jobs and the tagging calls: the operations the
    /// model gives no endpoint host prefix.
    ControlPlane,
    /// The image-set operations, which the model marks with the `runtime-` host prefix.
    DataPlane,
}

/// The operations the model serves on the DATA-PLANE endpoint — every operation whose
/// `@endpoint` trait carries the `runtime-` host prefix, listed one by one so the class is
/// exactly the one the model declares and an operation added to the model cannot join it
/// silently. The routing key the protocol resolves for a request is the operation's shape
/// name, which is what these are matched against.
const DATA_PLANE_OPERATIONS: &[&str] = &[
    "CopyImageSet",
    "DeleteImageSet",
    "GetImageFrame",
    "GetImageSet",
    "GetImageSetMetadata",
    "ListImageSetVersions",
    "SearchImageSets",
    "UpdateImageSetMetadata",
];

thread_local! {
    /// The endpoint serving the request this thread is in the middle of. See the module
    /// docs for why the default is the data plane.
    static SERVING: Cell<RequestEndpoint> = const { Cell::new(RequestEndpoint::DataPlane) };
}

/// Record the endpoint serving the request the protocol resolved `routing_key` for — the
/// operation's shape name, or `None` for a request that names no operation at all (which
/// is never served, and so never refused for a constraint).
pub(crate) fn record(routing_key: Option<&str>) {
    let endpoint = match routing_key {
        Some(operation) if !DATA_PLANE_OPERATIONS.contains(&operation) => {
            RequestEndpoint::ControlPlane
        }
        _ => RequestEndpoint::DataPlane,
    };
    SERVING.with(|serving| serving.set(endpoint));
}

/// The endpoint serving the request being answered.
pub(crate) fn current() -> RequestEndpoint {
    SERVING.with(Cell::get)
}
