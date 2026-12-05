// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a request that ADDRESSES a monitor by a name no monitor of
//! this service can carry.
//!
//! Every operation of this service but `CreateMonitor` and the tag plane names the monitor
//! it is about in the request URI — `/v20210603/Monitors/{MonitorName}` and the paths
//! under it (`smithy_query(query="digest")` lists each one's `http.uri`). That name is the
//! ADDRESS of the resource the call is about, read off the request line before any body
//! is, and a name carrying a character the model's monitor-name pattern does not admit
//! (`ResourceName`, `@pattern("^[a-zA-Z0-9_.-]+$")`) addresses no monitor at all. Internet
//! Monitor refuses such a request with the `ValidationException` (HTTP 400) every one of
//! those operations models, stating the class of the failure
//! ([`crate::state::INVALID_MONITOR_NAME_MESSAGE`]) and naming neither the rejected name
//! nor the pattern.
//!
//! A value outside a modelled constraint in the request BODY is a different refusal, and
//! stays one: it is answered with HTTP 400, `BadRequestException` and
//! [`crate::state::INVALID_REQUEST_BODY_MESSAGE`] — the wording `crate::service`'s refusal
//! seam gives that whole class. `CreateMonitor`, the one operation carrying `MonitorName`
//! in its body rather than its URI, therefore keeps that body refusal for a name outside
//! the same pattern: what it carries is a value of the body, not the address of the call.
//!
//! What this module does NOT decide: the pattern, which it reads off the model-derived
//! member schema rather than restating, and the status and envelope of the refusal, which
//! stay with the framework's own refusal renderer (`refusal_response`) — the same one
//! `Service::override_refusal` words the body refusal through. Only the error code and the
//! message are this service's choice.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::constraints::{validate, Violation, ViolationKind};
use ::aws_smithy_schema_server::ProtocolError;
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Refused, Service};

/// The first two path segments of every modelled URI that addresses one monitor by name:
/// this service's version segment and its monitor collection
/// (`/v20210603/Monitors/{MonitorName}`, from each such operation's `http.uri`).
const MONITOR_PATH: [&str; 2] = ["v20210603", "Monitors"];

/// The index of the path segment holding the addressed monitor's name, in a path whose
/// first segments are [`MONITOR_PATH`].
const MONITOR_NAME_SEGMENT: usize = MONITOR_PATH.len();

/// The validation path of the `MonitorName` member, as the framework's constraint walk
/// spells one: the lowerCamel of the Smithy member name.
const MONITOR_NAME_PATH: &str = "monitorName";

/// The error code this service refuses an unaddressable monitor name with: the modelled
/// 400 of every operation that addresses a monitor by name.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The name of the monitor `path` addresses, percent-escapes resolved, or `None` when the
/// path addresses no single monitor (the monitor collection itself, the tag plane, an
/// internet event).
fn addressed_monitor_name(path: &str) -> Option<String> {
    for (index, declared) in MONITOR_PATH.iter().enumerate() {
        if ::service_common::nth_path_segment(path, index) != Some(*declared) {
            return None;
        }
    }
    let segment = ::service_common::nth_path_segment(path, MONITOR_NAME_SEGMENT)?;
    (!segment.is_empty()).then(|| ::service_common::percent_decode_path_label(segment))
}

/// Every constraint the model declares on a monitor's name that `name` fails.
///
/// The rule is read off the model rather than restated here: `MonitorName` targets
/// `ResourceName` wherever it appears in this model, so one member's schema carries the
/// constraints of all of them, and the framework's own constraint walk is what checks them.
fn monitor_name_violations(name: &str) -> Vec<Violation> {
    let addressed = crate::ops::types::GetMonitorInput {
        monitor_name: name.to_string(),
        linked_account_id: None,
    };
    validate(&addressed, crate::ops::types::GET_MONITOR_INPUT_SCHEMA)
}

/// The violations that make `name` unaddressable: the ones reporting a character the
/// model's monitor-name pattern does not admit.
///
/// A name that fails a different constraint — a length bound — is not this refusal: it
/// stays the input-validation class the framework's own refusal answers.
fn unaddressable(name: &str) -> Vec<Violation> {
    monitor_name_violations(name)
        .into_iter()
        .filter(|violation| {
            violation.path == MONITOR_NAME_PATH
                && matches!(violation.kind, ViolationKind::Pattern(_))
        })
        .collect()
}

/// This service's refusal of `req`, when the monitor name its URI addresses carries a
/// character a monitor's name cannot; `None` for every other request, which is served.
///
/// The envelope and the status come from the framework's refusal renderer, so this refusal
/// is rendered exactly as the one `Service::override_refusal` words.
pub fn refusal(svc: &dyn Service, req: &RtRequest) -> Option<RtResponse> {
    let name = addressed_monitor_name(::service_common::uri_path(req.uri()))?;
    let violations = unaddressable(&name);
    if violations.is_empty() {
        return None;
    }
    Some(svc.definition().refusal_response(
        ProtocolError::Invalid(violations),
        Some(Refused {
            code: VALIDATION_EXCEPTION.to_string(),
            message: crate::state::INVALID_MONITOR_NAME_MESSAGE.to_string(),
        }),
        req,
    ))
}

/// Serves a request through the service's envelope — so the framework still owns the whole
/// deserialize → validate → handle → serialize sequence — unless the monitor its URI
/// addresses cannot be named at all, in which case it is refused on its address before the
/// operation it names runs.
pub struct AddressedMonitorOperation {
    /// The envelope this wrapper delegates to, held in a field because
    /// [`ErasedOperation::run`] borrows the operation it runs for the whole call.
    envelope: super::error_code::ErrorCodeOperation,
}

impl AddressedMonitorOperation {
    /// The wrapper, built once by the service that hands it back from
    /// `Service::override_operation`.
    pub fn new() -> Self {
        Self {
            envelope: super::error_code::ErrorCodeOperation,
        }
    }
}

impl Default for AddressedMonitorOperation {
    fn default() -> Self {
        Self::new()
    }
}

impl ErasedOperation for AddressedMonitorOperation {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The refusal goes through the envelope's own rewrite too, so it names its
            // exception in `code` exactly as every other failure of this service does.
            match refusal(svc, req) {
                Some(refused) => super::error_code::with_error_code(refused),
                None => self.envelope.run(svc, req, ctx).await,
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", which is the
        // operation the envelope this wrapper delegates to serves, so its model-declared
        // schemes decide and this wrapper cannot weaken them.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the name a request addresses is the segment after the monitor collection,
    /// percent-escapes resolved — and a path that addresses no single monitor has none.
    #[test]
    fn the_addressed_name_is_the_segment_after_the_collection() {
        for (case, path, expected) in [
            ("a monitor", "/v20210603/Monitors/probe-1", Some("probe-1")),
            (
                "a monitor's queries",
                "/v20210603/Monitors/probe-1/Queries",
                Some("probe-1"),
            ),
            (
                "a query of a monitor",
                "/v20210603/Monitors/probe-1/Queries/abc/Status",
                Some("probe-1"),
            ),
            (
                "an escaped name",
                "/v20210603/Monitors/probe%7Ex",
                Some("probe~x"),
            ),
            ("the collection", "/v20210603/Monitors", None),
            (
                "the collection, trailing slash",
                "/v20210603/Monitors/",
                None,
            ),
            ("an internet event", "/v20210603/InternetEvents/e-1", None),
            ("the tag plane", "/tags/arn%3Aaws%3A", None),
            ("the root", "/", None),
        ] {
            let actual = addressed_monitor_name(path);
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a name is unaddressable exactly when it carries a character the model's
    /// monitor-name pattern does not admit. The rows span the pattern's own character
    /// classes and a sample of what it excludes; a length bound is deliberately NOT this
    /// refusal, so a name past the modelled maximum is addressable here.
    #[test]
    fn only_a_character_outside_the_pattern_makes_a_name_unaddressable() {
        for (case, name, refused) in [
            ("lower-case letters", "probe", false),
            ("every admitted class", "Probe_9.a-b", false),
            ("one character", "x", false),
            ("at the modelled maximum length", &"m".repeat(255), false),
            (
                "one past the modelled maximum length",
                &"m".repeat(256),
                false,
            ),
            ("a tilde", "probe~x", true),
            ("a space", "probe x", true),
            ("a slash", "probe/x", true),
            ("a colon", "probe:x", true),
            ("a non-ASCII letter", "probé", true),
        ] {
            let violations = unaddressable(name);
            assert_eq!(
                !violations.is_empty(),
                refused,
                "case {case:?}: expected unaddressable={refused}, got {violations:?}"
            );
        }
    }
}
