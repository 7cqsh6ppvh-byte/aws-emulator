// SPDX-License-Identifier: CC0-1.0

//! Which of an api's routes still REFERENCE one of its models, and how a delete refused
//! over such a reference is worded.
//!
//! A module of its own under [`crate::state`], because the reference is held in two places
//! — a route's `RequestModels` ("The request models for the route") and a route response's
//! `ResponseModels` ("The response models for the route response") — while only one
//! operation acts on the answer, `DeleteModel`: removing a model those maps still name
//! would leave the route (or its response) selecting a model the api no longer holds, so
//! the scan and the sentence live together and the two kinds of reference cannot be read,
//! or worded, two ways.
//!
//! Both maps name a model by NAME, not by `ModelId` — a model's name is what the route's
//! `ModelSelectionExpression` resolves against the api's models
//! ([`crate::service::websocket::request_model`] is this service's reader of that), and a
//! name is unique within the api that holds it — so a name is what this scan matches on.

use super::{Api, RouteResponse};

/// One reference an api's routes hold to a model: WHERE the reference lives, named the way
/// a caller addresses the holder.
///
/// A route is named by its `RouteKey` ("The route key for the route") and a route response
/// by its `RouteResponseKey`, because those are the keys the caller writes, not the minted
/// ids. [`ModelReference::route_response_key`] is `None` for a reference the ROUTE itself
/// holds, through its `RequestModels`: there is no route response in that reference at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelReference {
    /// The `RouteKey` of the route that holds the reference, or that owns the route
    /// response holding it.
    pub route_key: String,
    /// The `RouteResponseKey` of the route response holding the reference, when a route
    /// response is what holds it.
    pub route_response_key: Option<String>,
}

impl Api {
    /// The first reference this api's routes hold to the model named `model_name`, in the
    /// store's stable `RouteId` order (and, within one route, its own request models before
    /// the responses it carries), or `None` when nothing of this api names it.
    ///
    /// The holders are the api's OWN routes: a model is addressed through the api that owns
    /// it, so a route of another api names none of this api's models whatever its maps say.
    pub fn model_reference(&self, model_name: &str) -> Option<ModelReference> {
        self.routes.values().find_map(|route| {
            let request_reference = route
                .request_models
                .values()
                .any(|named| named == model_name)
                .then(|| ModelReference {
                    route_key: route.route_key.clone(),
                    route_response_key: None,
                });
            request_reference.or_else(|| {
                route
                    .route_responses
                    .values()
                    .find(|response| references_model(response, model_name))
                    .map(|response| ModelReference {
                        route_key: route.route_key.clone(),
                        route_response_key: Some(response.route_response_key.clone()),
                    })
            })
        })
    }
}

/// Whether this route response's `ResponseModels` name the model called `model_name`.
fn references_model(response: &RouteResponse, model_name: &str) -> bool {
    response
        .response_models
        .values()
        .any(|named| named == model_name)
}

/// The sentence API Gateway refuses a delete of a model still in use with, answered as the
/// modelled `ConflictException` (409): a model a route of the api still selects conflicts
/// with the current state of the api's resources.
///
/// Two sentences: WHICH model cannot go, and WHERE the reference that holds it lives. Every
/// variable part is read off the emulator's own STATE rather than the request — the model's
/// `Name`, the `RouteKey` of the referencing route and, when a route response holds the
/// reference, that response's `RouteResponseKey` — because the caller addressed the model by
/// id and what it needs told is the holder it has to detach.
pub fn model_in_use_message(model_name: &str, reference: &ModelReference) -> String {
    let route_key = &reference.route_key;
    match &reference.route_response_key {
        Some(route_response_key) => format!(
            "Cannot delete model '{model_name}'. It is currently referenced from route with \
             key '{route_key}' (route response key '{route_response_key}')"
        ),
        // A reference the route itself holds names no route response, so the sentence stops
        // at the route: the parenthetical exists to identify WHICH response of the route
        // holds it.
        None => format!(
            "Cannot delete model '{model_name}'. It is currently referenced from route with \
             key '{route_key}'"
        ),
    }
}
