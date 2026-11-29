// SPDX-License-Identifier: CC0-1.0

//! How this service states a `CreateSubscription` that names NO resource at all.
//!
//! `resourceArns` is `@required` with `@length(min: 1, max: 10)`, so a request carrying an
//! empty list is refused before any handler runs, and the framework's own refusal channel
//! states it as the constraint it is — the member, the bound, and the value the request
//! carried. AWS states something else for this one request: a subscription covering nothing
//! is a subscription no tier of any plan sells, so the refusal is the business statement
//! about the PLAN — the same sentence a resource set the tier does not cover earns
//! ([`crate::state::resources_incompatible_with_plan_tier_message`]), quoting the tier the
//! request asks for — and the remedy it states is the one a caller can act on: change the
//! resources, or buy a tier that covers them. Recorded behaviour; it is the same modelled
//! `ValidationException` (HTTP 400) either way, so only the words differ.
//!
//! That sentence quotes a value from the REQUEST, and `Service::override_refusal` is handed
//! the violations alone, so it cannot be stated there. The seam that can is an operation
//! wrapper, which is handed the request: [`StatingAnEmptyResourceSet`] sits in front of the
//! collection-quoting pass this service already serves `CreateSubscription` through
//! ([`super::constraint_refusal`]) and answers that ONE refusal; every other request —
//! including every other refusal of the same member, the `@length(max: 10)` clause among
//! them — passes through untouched to the pass and then to the operation, so the framework
//! still owns the whole deserialize → validate → handle → serialize walk.
//!
//! Narrowly: the statement is made only when naming no resource is the request's ONLY
//! fault. A request that also leaves a `@required` member out breaks a rule this sentence
//! says nothing about, and nothing records how AWS words the two together, so it keeps the
//! framework's clauses. `AssociateResourcesToSubscription` and
//! `DisassociateResourcesFromSubscription` carry the same bounded member and are NOT stated
//! here: the tier such a sentence would quote is the stored subscription's rather than a
//! member of the request, and no recording shows those answers.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::constraints::ViolationKind;
use ::aws_smithy_schema_server::ProtocolError;
use ::service_common::validation::refusing_violations;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, Refused, Service, Violation,
};

/// The member whose empty list this states, as the validating walk names it in a violation
/// path and as the request writes it in its body.
const RESOURCE_ARNS_MEMBER: &str = "resourceArns";

/// The member the quoted tier is read from.
const PLAN_TIER_MEMBER: &str = "planTier";

/// One operation, served so that a request naming no resource is refused as a statement
/// about the plan it asks for.
///
/// `Op` is the modelled operation whose constraints decide whether this request IS that
/// refusal — the same operation `Inner` serves — and `Inner` is how it is served when this
/// statement does not apply: the collection-quoting pass, which hands a request it does not
/// refuse to the operation itself.
pub(super) struct StatingAnEmptyResourceSet<Op, Inner> {
    inner: Inner,
    /// Names `Op` without holding one: the violations are computed from its schemas.
    operation: ::std::marker::PhantomData<fn() -> Op>,
}

impl<Op, Inner> StatingAnEmptyResourceSet<Op, Inner> {
    /// Wrap `inner`, the way this service otherwise serves `Op`.
    pub(super) fn new(inner: Inner) -> Self {
        Self {
            inner,
            operation: ::std::marker::PhantomData,
        }
    }
}

impl<Op, Inner> ErasedOperation for StatingAnEmptyResourceSet<Op, Inner>
where
    Op: Operation,
    Inner: ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // Decided — and the borrow of the definition it is rendered through taken and
            // dropped — BEFORE the await below: `&dyn ErasedServiceDefinition` is not
            // `Sync`, so holding one across that await would make this future non-`Send`.
            if let Some(stated) = empty_resource_set_refusal::<Op>(svc, req) {
                return stated;
            }
            self.inner.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.inner.auth_schemes()
    }
}

/// The refusal `req` earns for naming no resource at all, or `None` for every other
/// request — including one the framework refuses for anything else, which its own channel
/// answers exactly as before.
fn empty_resource_set_refusal<Op: Operation>(
    svc: &dyn Service,
    req: &RtRequest,
) -> Option<RtResponse> {
    // The codec the request is SERVED in, resolved the way the framework's own dispatch
    // resolves it: this service's own `override_protocol`, else the one the definition
    // selects for this request. A pass reading the request with another codec would find a
    // different violation set, or none.
    let protocol = svc
        .override_protocol()
        .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
    let violations = refusing_violations::<Op>(protocol, req);
    if !names_no_resource(&violations) {
        return None;
    }
    let plan_tier = requested_plan_tier(req)?;
    Some(svc.definition().refusal_response(
        ProtocolError::Invalid(violations),
        Some(Refused {
            // The code the framework's refusal channel already carries for this class: a
            // restated message has to travel with the code it would have travelled with,
            // because a client branches on the code.
            code: super::constraint_refusal::VALIDATION_EXCEPTION.to_string(),
            message: crate::state::resources_incompatible_with_plan_tier_message(&plan_tier),
        }),
        req,
    ))
}

/// Whether `violations` say exactly one thing: that `resourceArns` names no resource.
///
/// The `@length` minimum on that member is what "no resource" IS, so the violation is read
/// by its kind and its path rather than by the sentence the framework would have written
/// for it. Any other violation beside it, and any other kind at the same member, is a
/// refusal this statement says nothing about.
fn names_no_resource(violations: &[Violation]) -> bool {
    matches!(
        violations,
        [violation] if violation.path == RESOURCE_ARNS_MEMBER
            && matches!(violation.kind, ViolationKind::MinLength(_))
    )
}

/// The `planTier` the request asks for, read from the body it carried.
///
/// Read from the REQUEST rather than from the built input, which no longer exists once the
/// walk has refused it. `planTier` is `@required`, so a request this is asked about carries
/// one: [`names_no_resource`] has already established that nothing else about the request
/// was refused, and an absent required member is its own violation.
fn requested_plan_tier(req: &RtRequest) -> Option<String> {
    let body = req.body().bytes()?;
    let document: ::serde_json::Value = ::serde_json::from_slice(body).ok()?;
    document
        .get(PLAN_TIER_MEMBER)
        .and_then(::serde_json::Value::as_str)
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_types::body::SdkBody;

    /// A violation of `kind` at `path`, as the validating walk reports one.
    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some(String::new()),
            sensitive: false,
        }
    }

    /// RULE: the statement is made only when naming no resource is the request's one fault.
    /// The rows differ along the kind of violation, the member it is reported at, and how
    /// many there are.
    #[test]
    fn only_a_request_whose_one_fault_is_naming_no_resource_is_stated() {
        // (case, the violations the walk reported, whether this states the refusal)
        let rows: Vec<(&str, Vec<Violation>, bool)> = vec![
            ("no violation at all", vec![], false),
            (
                "the member names no resource",
                vec![violation(RESOURCE_ARNS_MEMBER, ViolationKind::MinLength(1))],
                true,
            ),
            (
                "the member names too many resources",
                vec![violation(RESOURCE_ARNS_MEMBER, ViolationKind::MaxLength(10))],
                false,
            ),
            (
                "the member is absent altogether",
                vec![violation(
                    RESOURCE_ARNS_MEMBER,
                    ViolationKind::MissingRequiredMember,
                )],
                false,
            ),
            (
                "another member is short",
                vec![violation("clientToken", ViolationKind::MinLength(1))],
                false,
            ),
            (
                "an element of the list is short",
                vec![violation(
                    "resourceArns.1.member",
                    ViolationKind::MinLength(1),
                )],
                false,
            ),
            (
                "no resources named, and a required member left out",
                vec![
                    violation(RESOURCE_ARNS_MEMBER, ViolationKind::MinLength(1)),
                    violation(PLAN_TIER_MEMBER, ViolationKind::MissingRequiredMember),
                ],
                false,
            ),
        ];

        for (case, violations, expected) in rows {
            let actual = names_no_resource(&violations);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected names_no_resource == {expected}, got {actual}"
            );
        }
    }

    /// RULE: the quoted tier is the one the request's own body carries, and a body that
    /// carries none quotes nothing.
    #[test]
    fn the_quoted_tier_is_the_one_the_request_carried() {
        // (case, the body, the tier it asks for)
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "a free-tier request naming no resource",
                r#"{"planFamily":"CloudFront","planTier":"FREE","resourceArns":[]}"#,
                Some("FREE"),
            ),
            (
                "a paid tier",
                r#"{"planFamily":"CloudFront","planTier":"PRO","resourceArns":[]}"#,
                Some("PRO"),
            ),
            (
                "a tier this service does not offer is still the tier asked for",
                r#"{"planFamily":"CloudFront","planTier":"ULTRA","resourceArns":[]}"#,
                Some("ULTRA"),
            ),
            ("no tier in the body", r#"{"resourceArns":[]}"#, None),
            (
                "a tier that is not a string",
                r#"{"planTier":7,"resourceArns":[]}"#,
                None,
            ),
            ("a body that is not JSON", "not json at all", None),
            ("an empty body", "", None),
        ];

        for (case, body, expected) in rows {
            let req = RtRequest::new(SdkBody::from(*body));
            let actual = requested_plan_tier(&req);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
