// SPDX-License-Identifier: CC0-1.0

//! WHERE a failure of this signaling endpoint names its error SHAPE, and WHICH shape each
//! layer names there.
//!
//! `restJson1` carries a failure's error shape in the `x-amzn-errortype` response header —
//! the header a client of that protocol resolves the shape from — so every failure of this
//! endpoint names a shape there, and its body carries the shape's own modelled members and
//! nothing else ([`super::rest_json_error_body`], which owns that rule and the layers it is
//! applied at).
//!
//! WHICH shape is named depends on WHICH LAYER answered, and the two are not the same:
//!
//! * a refusal the layer AHEAD of the service states for a body it would not accept is the
//!   front end's own, rendered before the service's code was reached at all, so the shape it
//!   names is that door's ([`BODY_REJECTION_SHAPE`]) and not one of this model's — which is
//!   also why its sentence travels under the lowercase member rather than under the `Message`
//!   this model's error shapes declare ([`super::body_rejection`]);
//! * a refusal this service's OWN code states names the shape its model declares for that
//!   failure ([`super::channel_refusal::INVALID_ARGUMENT`], and the handlers' own modelled
//!   errors).
//!
//! Neither shape is written out here: the door's is the one shared constant every front door
//! of this tree names, re-exported so this endpoint's name for it is that one constant, and
//! the service's own are its model's.

/// The error shape the layer ahead of the service names for a body it would not accept.
///
/// Not a shape in this service's model, and deliberately so: the refusal happens ahead of the
/// code that owns the modelled errors, which is what the header then tells a client.
pub use service_common::front_door::BAD_REQUEST_EXCEPTION as BODY_REJECTION_SHAPE;
