// SPDX-License-Identifier: CC0-1.0

//! The refusal QuickSight answers a request whose INGESTION IDENTIFIER lies outside the
//! grammar the model declares for it.
//!
//! # The rule
//!
//! An ingestion is addressed by the `IngestionId` label of its route
//! (`/accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}`, the route of
//! the create, the read and the cancel alike), and the model declares that label's grammar:
//! `@length` 1..128 over `@pattern` `^[a-zA-Z0-9-_]+$`
//! (`smithy_query(query="operation",operation="CancelIngestion,CreateIngestion,DescribeIngestion",
//! model_path="services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json")`).
//! A value outside that grammar is refused with the error every one of those operations
//! MODELS for a parameter whose value is not valid — `InvalidParameterValueException`,
//! `@httpError 400`, whose body members are `Message` and `RequestId` — stating the member
//! and the value the request carried ([`crate::state::invalid_identifier_message`]).
//!
//! The error CLASS is the whole point of answering it here. A client branches on the class,
//! which `restJson1` conveys in `x-amzn-errortype` and in the body's own shape name, and
//! reads the text out of the member the model declares; a refusal rendered in the
//! framework's synthetic envelope instead names a shape none of these operations model and
//! carries its text in a member none of them declare, so a caller's
//! `except InvalidParameterValueException` branch never fires and the text it does reach
//! for is absent.
//!
//! # Why it is answered here
//!
//! The label is validated while the request is READ, so the handler never runs and the one
//! seam over that refusal
//! ([`smithy_server_runtime::Service::override_refusal`], which [`super::validation`]
//! owns) carries an error code and a sentence alone: the rendering around them is the
//! framework's synthetic shape, whose text always travels in a `message` member, and that
//! seam is handed no request to read the offending value out of either. So the refusal is
//! answered at the seam that runs EARLIER and sees the request
//! ([`smithy_server_runtime::Service::override_operation`]), serialized through the error
//! channel the operation itself models — the same path a handler-returned
//! `InvalidParameterValueException` takes, so the body member, the shape name and the
//! status are the model's own and nothing about the rendering is restated here.
//!
//! Nothing about the model is written down here either: WHICH values are refused comes
//! from the framework's own deserializer and constraint walk over the request
//! ([`service_common::validation::refusing_violations`], the collecting half every service
//! that words its own pre-handler refusal shares), so this layer can find no refusal the
//! walk behind it would not — and it refuses nothing the model admits. A request this
//! layer declines is handed to the operation the routing table names, which still owns the
//! whole deserialize → validate → handle → serialize sequence.
//!
//! A request that breaks the ingestion identifier's grammar AND another member's
//! constraint keeps the constraint envelope: that refusal is about more than the
//! identifier, and this layer states one member's.
//!
//! No request id is minted for the refusal. `RequestId` is optional in every exception
//! shape of this model, and a refusal rendered before a handler ran has no id allocated to
//! report, so the document carries the member its class filled and no more — the same
//! document the framework's pre-handler envelope reports no id in.

use std::marker::PhantomData;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use service_common::validation::refusing_violations;
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationError, ServerHttpProtocol,
    Service, Violation, ViolationKind,
};

use super::error_document_request_id::NamespaceScopedRequestIdOperation;

/// The dotted path the validating walk reports a violation of the ingestion identifier at:
/// the member's own name in the lowerCamel spelling that walk uses for a top-level member
/// (`aws_smithy_schema_server::constraints::path`).
const INGESTION_ID_PATH: &str = "ingestionId";

/// The member as the MODEL spells it, which is how the refusal names it: the sentence is
/// about the request parameter, and a parameter is named the way the API documents it.
const INGESTION_ID_MEMBER: &str = "IngestionId";

/// The operations that address an ingestion by that label, each able to state its own
/// modelled `InvalidParameterValueException` — the error enum is per operation, so the
/// refusal is reached through this trait rather than by naming one error channel.
trait IngestionIdOperation: Operation {
    /// This operation's `InvalidParameterValueException` carrying `message`.
    fn invalid_parameter_value(message: String) -> Self::Error;
}

impl<Eng: Send + Sync + 'static> IngestionIdOperation
    for crate::ops::cancel_ingestion::CancelIngestion<Eng>
{
    fn invalid_parameter_value(message: String) -> Self::Error {
        crate::ops::cancel_ingestion::CancelIngestionErrorModeled::InvalidParameterValueException(
            invalid_parameter_value(message),
        )
        .into()
    }
}

impl<Eng: Send + Sync + 'static> IngestionIdOperation
    for crate::ops::create_ingestion::CreateIngestion<Eng>
{
    fn invalid_parameter_value(message: String) -> Self::Error {
        crate::ops::create_ingestion::CreateIngestionErrorModeled::InvalidParameterValueException(
            invalid_parameter_value(message),
        )
        .into()
    }
}

impl<Eng: Send + Sync + 'static> IngestionIdOperation
    for crate::ops::describe_ingestion::DescribeIngestion<Eng>
{
    fn invalid_parameter_value(message: String) -> Self::Error {
        crate::ops::describe_ingestion::DescribeIngestionErrorModeled::InvalidParameterValueException(
            invalid_parameter_value(message),
        )
        .into()
    }
}

/// The modelled shape every one of those operations carries this refusal in, filled with
/// `message` alone: no id is minted for a refusal no handler allocated one for (see the
/// module docs).
fn invalid_parameter_value(message: String) -> crate::ops::types::InvalidParameterValueException {
    crate::ops::types::InvalidParameterValueException {
        message: Some(message),
        request_id: None,
    }
}

/// Whether `violation` is the ingestion identifier outside its declared grammar — the two
/// halves of that grammar, its `@length` and its `@pattern`, and nothing else.
///
/// A member the request did not carry at all is a different refusal (there is no value to
/// name in the sentence) and is left to the constraint envelope.
fn names_the_ingestion_id(violation: &Violation) -> bool {
    violation.path == INGESTION_ID_PATH
        && matches!(
            violation.kind,
            ViolationKind::MinLength(_) | ViolationKind::MaxLength(_) | ViolationKind::Pattern(_)
        )
}

/// The sentence this layer states for `violations`, or `None` when the refusal is not one
/// it owns.
///
/// EVERY violation has to be the ingestion identifier's: a request that also breaks another
/// member's constraint is refused for more than the identifier, and the constraint envelope
/// is what states several clauses at once. The value comes from the violation itself, where
/// the shared collecting walk restored the bytes the caller sent, so the sentence quotes the
/// identifier exactly as the request carried it; a refusal whose value that walk did not
/// restore keeps the envelope rather than naming no value.
fn invalid_ingestion_id(violations: &[Violation]) -> Option<String> {
    if violations.is_empty() || !violations.iter().all(names_the_ingestion_id) {
        return None;
    }
    let submitted = violations.iter().find_map(|violation| violation.value.as_deref())?;
    Some(crate::state::invalid_identifier_message(
        INGESTION_ID_MEMBER,
        submitted,
    ))
}

/// The modelled refusal `req` earns before `O`'s handler runs, rendered in this service's
/// own error envelope, or `None` where it earns none.
fn probe<O: IngestionIdOperation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<RtResponse> {
    let message = invalid_ingestion_id(&refusing_violations::<O>(protocol, req))?;
    let refusal = O::invalid_parameter_value(message);
    match protocol.serialize_error(
        refusal.as_serializable(),
        refusal.variant_schema(),
        refusal.shape_name(),
        refusal.http_status(),
    ) {
        Ok(response) => Some(response),
        // A refusal that will not serialize leaves the request to the framework, which
        // refuses it in its synthetic envelope — the very divergence this layer removes, so
        // it is traced rather than passed over silently.
        Err(error) => {
            tracing::warn!(
                operation = O::NAME,
                %error,
                "the modelled InvalidParameterValueException would not serialize; this refusal \
                 falls back to the framework's own envelope"
            );
            None
        }
    }
}

/// The response this layer answers `req` with, or `None` to leave the request to the
/// framework and the operation it names.
///
/// Keyed on the routing key, one arm per operation that addresses an ingestion by the
/// label; the arm's key is the operation's shape name, which is also the name of the
/// generated operation type. Every other request is declined before a byte of it is read
/// again.
fn refusal_response_for<Eng: Send + Sync + 'static>(
    key: &str,
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<RtResponse> {
    match key {
        "CancelIngestion" => {
            probe::<crate::ops::cancel_ingestion::CancelIngestion<Eng>>(protocol, req)
        }
        "CreateIngestion" => {
            probe::<crate::ops::create_ingestion::CreateIngestion<Eng>>(protocol, req)
        }
        "DescribeIngestion" => {
            probe::<crate::ops::describe_ingestion::DescribeIngestion<Eng>>(protocol, req)
        }
        _ => None,
    }
}

/// The operation every request the generated routing table can serve is served through: the
/// modelled refusal above where the request earns one, and otherwise the wrapper that owns
/// the request-id rule ([`NamespaceScopedRequestIdOperation`]), which delegates to that same
/// table entry.
///
/// It stores no operation and no engine: the refusal is re-derived from the same request the
/// router passes back into [`ErasedOperation::run`], so one value serves every request.
/// `Eng` is the engine the service is generic over — never touched here, since the refusal
/// reads nothing and writes nothing, but naming it is what lets this value sit on
/// `EmulatedService<Eng>` and reach the per-operation types, which are generic over the same
/// engine.
pub struct IngestionIdCheckedOperation<Eng> {
    /// The answer for every request this layer has nothing to say about.
    served: NamespaceScopedRequestIdOperation,
    engine: PhantomData<Eng>,
}

impl<Eng> IngestionIdCheckedOperation<Eng> {
    /// The one value a service holds.
    pub const fn new() -> Self {
        Self {
            served: NamespaceScopedRequestIdOperation,
            engine: PhantomData,
        }
    }
}

impl<Eng> Default for IngestionIdCheckedOperation<Eng> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for IngestionIdCheckedOperation<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The protocol is read, used and dropped inside this one block: a borrow of the
            // service definition is not `Sync`, so holding one across the await below would
            // make this future non-`Send`.
            let answered = {
                let definition = svc.definition();
                // The routing key is read off the MODEL-derived protocol, the one whose
                // table the generated service definition carries: a protocol a service
                // overrides drives the modelled sequence (deserialize, serialize) and
                // registers no routes at all, so asking it to name a route answers
                // nothing. The request is then read and the refusal rendered through the
                // protocol the dispatch sequence itself would serve it in — the service's
                // own override where it has one — so a refusal answered here is rendered
                // exactly as the operation's own would be.
                let routed: &dyn ServerHttpProtocol = definition.protocol();
                let serving: &dyn ServerHttpProtocol = svc.override_protocol().unwrap_or(routed);
                routed
                    .routing_key(req)
                    .ok()
                    .and_then(|key| refusal_response_for::<Eng>(key, serving, req))
            };
            match answered {
                Some(response) => response,
                None => self.served.run(svc, req, ctx).await,
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // Deferred to the wrapper behind this one, which defers to the MODELLED operation
        // the routing key names: a request is signed (or not) as the model says for the
        // operation it names, so standing in front of one cannot weaken its schemes.
        self.served.auth_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A violation as the framework's walk records one for a path label.
    fn violation(path: &str, kind: ViolationKind, value: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some(value.to_string()),
            sensitive: false,
        }
    }

    /// Which refusals this layer owns, and how it words them: the two halves of the
    /// identifier's grammar are one sentence naming the member and the submitted value,
    /// whatever the value's form or length.
    #[test]
    fn a_value_outside_the_identifiers_grammar_is_stated_as_that_parameters_refusal() {
        let over_length = "i".repeat(129);
        let rows = [
            (
                "a value past the declared maximum",
                vec![violation(
                    INGESTION_ID_PATH,
                    ViolationKind::MaxLength(128),
                    &over_length,
                )],
                Some(over_length.clone()),
            ),
            (
                "a value outside the declared character grammar",
                vec![violation(
                    INGESTION_ID_PATH,
                    ViolationKind::Pattern("^[a-zA-Z0-9-_]+$".to_string()),
                    "ingestion/one",
                )],
                Some("ingestion/one".to_string()),
            ),
            (
                "a value that breaks both halves at once",
                vec![
                    violation(INGESTION_ID_PATH, ViolationKind::MaxLength(128), "a b"),
                    violation(
                        INGESTION_ID_PATH,
                        ViolationKind::Pattern("^[a-zA-Z0-9-_]+$".to_string()),
                        "a b",
                    ),
                ],
                Some("a b".to_string()),
            ),
            (
                "an empty value under the declared minimum",
                vec![violation(INGESTION_ID_PATH, ViolationKind::MinLength(1), "")],
                Some(String::new()),
            ),
        ];
        for (case, violations, submitted) in rows {
            let expected = submitted.map(|value| {
                crate::state::invalid_identifier_message(INGESTION_ID_MEMBER, &value)
            });
            let actual = invalid_ingestion_id(&violations);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// Which refusals this layer leaves alone: another member's constraint, a refusal that
    /// is about more than the identifier, and a request that satisfies the model.
    #[test]
    fn every_other_refusal_keeps_the_constraint_envelope() {
        let rows = [
            (
                "another label's grammar",
                vec![violation(
                    "awsAccountId",
                    ViolationKind::Pattern("^[0-9]{12}$".to_string()),
                    "nope",
                )],
            ),
            (
                "the identifier beside another member's constraint",
                vec![
                    violation(INGESTION_ID_PATH, ViolationKind::MaxLength(128), "a b"),
                    violation(
                        "awsAccountId",
                        ViolationKind::Pattern("^[0-9]{12}$".to_string()),
                        "nope",
                    ),
                ],
            ),
            (
                "the identifier absent rather than outside its grammar",
                vec![Violation {
                    path: INGESTION_ID_PATH.to_string(),
                    kind: ViolationKind::MissingRequiredMember,
                    value: None,
                    sensitive: false,
                }],
            ),
            ("a request the model admits", Vec::new()),
        ];
        for (case, violations) in rows {
            let actual = invalid_ingestion_id(&violations);
            assert_eq!(
                actual, None,
                "case {case:?}: expected the constraint envelope, got {actual:?}"
            );
        }
    }
}
