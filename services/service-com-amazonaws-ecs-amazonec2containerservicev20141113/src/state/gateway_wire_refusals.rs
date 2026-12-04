// SPDX-License-Identifier: CC0-1.0

//! The gateway refusal whose wire identity this service's own model does not express, and the
//! error channel that carries it.
//!
//! Two things about an answer are decided by the MODEL for a modelled error: the shape — and
//! with it the `__type` a client branches on — and the `@httpError` status. The gateway surface
//! reports a reference it will not act on under the modelled `AccessDeniedException` but NOT at
//! the status that shape declares: RECORDED behaviour answers it in the 400 class, while the
//! model's `@httpError` on the shape says 403
//! (`smithy_query(query="operation",operation="DeleteGateway")`), which is the status this
//! service's IAM gate answers an action no policy allows with. A refusal at the recorded status
//! therefore cannot be constructed as a plain variant of an operation's `#[operation_error]`
//! enum, so it lives here as [`GatewayWireRefusal`].
//!
//! It lives here once, rather than in each operation's file: what a refusal looks like on the
//! wire is a property of the SURFACE, so the gateway operations that refuse a reference must not
//! answer one condition two ways. An operation carries it by declaring its error channel
//! [`GatewayRefusable`], which widens that operation's own modelled channel without changing
//! how any modelled error is rendered. The same sentence stated before dispatch — for a request
//! that carries no identifier at all — is answered at this same status through the pre-dispatch
//! layer's own renderer (`crate::service::refusal_wording`).

use ::aws_smithy_schema::serde::SerializableStruct;
use ::aws_smithy_schema::Schema;
use ::smithy_server_runtime::OperationError;

use crate::ops::types::AccessDeniedException;

/// The status the gateway surface answers an `AccessDeniedException` of its own with: the 400
/// of a client error, as this surface is recorded answering one, rather than the 403 the
/// modelled shape's `@httpError` declares.
///
/// Clients, and the proxies in front of them, branch on the status CLASS before they parse a
/// body, so the status is part of the answer rather than a detail of it.
pub const GATEWAY_ACCESS_DENIED_STATUS: u16 = 400;

/// The `__type` such a refusal is named by, which is the modelled shape's own name: only the
/// STATUS of this refusal differs from the model's declaration, and a client branches on the
/// code.
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// A gateway refusal this service words itself, carrying the ONE mapping from the refusal class
/// to the wire code, the HTTP status and the body it answers with.
#[derive(Debug)]
pub enum GatewayWireRefusal {
    /// A `gateway` reference the caller's account resolves no gateway of its own for. The body
    /// is the modelled `AccessDeniedException` the operation would have carried, so the
    /// sentence stays the surface's own
    /// ([`crate::state::GATEWAY_REFERENCE_DENIED_MESSAGE`]).
    AccessDenied(AccessDeniedException),
}

impl GatewayWireRefusal {
    /// The refusal of a `gateway` reference this account resolves nothing for: the one sentence
    /// this surface publishes for it, which deliberately conflates "you may not" with "there is
    /// none".
    pub fn reference_denied() -> Self {
        Self::AccessDenied(AccessDeniedException {
            message: Some(super::GATEWAY_REFERENCE_DENIED_MESSAGE.to_string()),
        })
    }

    /// The body this refusal serializes: the modelled shape itself, so its own schema decides
    /// which members the answer carries.
    fn as_serializable(&self) -> &dyn SerializableStruct {
        match self {
            Self::AccessDenied(body) => body,
        }
    }

    /// The schema the answer is written against.
    fn variant_schema(&self) -> &'static Schema {
        match self {
            Self::AccessDenied(_) => &crate::ops::types::SCHEMA_ACCESS_DENIED_EXCEPTION,
        }
    }

    /// The code on the wire, which the framework reads from an operation's `shape_name` rather
    /// than from the schema.
    fn error_code(&self) -> &'static str {
        match self {
            Self::AccessDenied(_) => ACCESS_DENIED_CODE,
        }
    }

    /// The HTTP status this refusal answers with.
    fn http_status(&self) -> u16 {
        match self {
            Self::AccessDenied(_) => GATEWAY_ACCESS_DENIED_STATUS,
        }
    }

    /// The sentence the body states, for the [`std::fmt::Display`] rendering below.
    fn message(&self) -> &str {
        match self {
            Self::AccessDenied(body) => body.message.as_deref().unwrap_or_default(),
        }
    }
}

impl ::std::fmt::Display for GatewayWireRefusal {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        write!(f, "{}: {}", self.error_code(), self.message())
    }
}

impl ::std::error::Error for GatewayWireRefusal {}

/// One gateway operation's error channel, widened by the refusal above.
///
/// `Channel` is the operation's own channel — its modelled errors, the scaffold's 501 and the
/// framework's synthetic `ValidationException` — rendered exactly as it is rendered without this
/// wrapper. `Refused` is this surface's own refusal, rendered by [`GatewayWireRefusal`]. An
/// operation declares `type Error = GatewayRefusable<{Op}ErrorModeled>` and keeps writing
/// `Err(SomeModeledError.into())` for every modelled failure.
#[derive(Debug)]
pub enum GatewayRefusable<E> {
    /// The operation's own error channel.
    Channel(crate::scaffolded::Scaffolded<E>),
    /// A refusal this surface words itself.
    Refused(GatewayWireRefusal),
}

impl<E> From<crate::scaffolded::Scaffolded<E>> for GatewayRefusable<E> {
    fn from(channel: crate::scaffolded::Scaffolded<E>) -> Self {
        Self::Channel(channel)
    }
}

impl<E> From<GatewayWireRefusal> for GatewayRefusable<E> {
    fn from(refusal: GatewayWireRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl<E: ::std::fmt::Display> ::std::fmt::Display for GatewayRefusable<E> {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        match self {
            Self::Channel(error) => write!(f, "{error}"),
            Self::Refused(refusal) => write!(f, "{refusal}"),
        }
    }
}

/// `source()` forwards to the wrapped failure rather than taking the default `None`.
impl<E: ::std::error::Error + 'static> ::std::error::Error for GatewayRefusable<E> {
    fn source(&self) -> Option<&(dyn ::std::error::Error + 'static)> {
        match self {
            Self::Channel(error) => error.source(),
            Self::Refused(refusal) => refusal.source(),
        }
    }
}

/// Every method delegates: the operation's own channel renders a modelled error exactly as it
/// would without this wrapper, and a refusal renders as [`GatewayWireRefusal`] states it — so
/// every operation that carries this channel answers that condition exactly as its siblings do.
impl<E: OperationError> OperationError for GatewayRefusable<E> {
    fn as_serializable(&self) -> &dyn SerializableStruct {
        match self {
            Self::Channel(error) => error.as_serializable(),
            Self::Refused(refusal) => refusal.as_serializable(),
        }
    }

    fn variant_schema(&self) -> &'static Schema {
        match self {
            Self::Channel(error) => error.variant_schema(),
            Self::Refused(refusal) => refusal.variant_schema(),
        }
    }

    fn shape_name(&self) -> &'static str {
        match self {
            Self::Channel(error) => error.shape_name(),
            Self::Refused(refusal) => refusal.error_code(),
        }
    }

    fn http_status(&self) -> u16 {
        match self {
            Self::Channel(error) => error.http_status(),
            Self::Refused(refusal) => refusal.http_status(),
        }
    }

    fn query_error_code(&self) -> Option<&'static str> {
        match self {
            Self::Channel(error) => error.query_error_code(),
            // Nothing to honour: the modelled `AccessDeniedException` carries no
            // `awsQueryError` trait, and this service speaks `awsJson1_1` in any case.
            Self::Refused(_) => None,
        }
    }
}
