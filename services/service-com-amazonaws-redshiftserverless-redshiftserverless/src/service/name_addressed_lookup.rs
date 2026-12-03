// SPDX-License-Identifier: CC0-1.0

//! The published FORM of a resource NAME, applied where this service applies it: to the
//! calls that CREATE a resource under a name, and not to the calls that LOOK ONE UP.
//!
//! # The rule
//!
//! `NamespaceName` and `WorkgroupName` are `@length(3..64)` `@pattern("^[a-z0-9-]+$")`
//! (`smithy_query(query="shape", shape="NamespaceName,WorkgroupName")`), and this service
//! holds a request to that form where the form decides what can EXIST: `CreateNamespace`
//! and `CreateWorkgroup` refuse a name outside it as invalid input, naming the member and
//! quoting the constraint, so no resource is ever held under such a name.
//!
//! A call that LOOKS a resource UP by that name — the read, the update and the delete
//! addressed by it — is answered from the lookup instead: the name resolves to nothing, so
//! the answer is the modelled `ResourceNotFoundException` this service words from the name
//! the request asked for ([`crate::state::namespace_not_found`],
//! [`crate::state::workgroup_not_found`]), whatever the name is spelled like. That is what
//! the recorded traffic shows: `GetNamespace` on a name carrying upper-case characters —
//! a name no `CreateNamespace` would accept — answers that not-found and not the
//! constraint refusal, while `CreateNamespace` on such a name answers the constraint
//! refusal.
//!
//! The two halves are one rule: the form bounds the names a resource can be created
//! under, and a lookup under a name outside it is a lookup that finds nothing. Nothing
//! else about those calls changes, and no other constraint class moves: a name outside its
//! length bounds, an absent required member and every other member's own form are refused
//! by the framework's walk exactly as before, because what the lookup is given is a name
//! and not a request this service could not read.
//!
//! # Why it has to be applied HERE
//!
//! A value outside a modelled constraint never reaches a handler: the framework's own walk
//! refuses it before `handle` runs, and `Service::override_refusal` is handed the
//! violations ALONE — no operation and no request — so it cannot tell a lookup's name
//! member from a create's, the two being the same member of the same shape. The seam that
//! CAN tell them apart is an operation wrapper handed back from
//! `Service::override_operation`, which sees the request ahead of that walk and belongs to
//! ONE operation.
//!
//! So [`NameAddressedLookup`] collects the refusal itself — with the framework's own
//! deserializer and constraint walk, through the shared collecting half
//! ([`service_common::validation::refusing_violations`]), so it cannot find a different set
//! of violations from the walk that follows it — and answers the lookup's own miss when the
//! name's published FORM is the only thing the request broke. Nothing else is
//! re-implemented: a request this wrapper does not answer is handed to the generated
//! `ErasedOperation::run`, which owns deserialize -> validate -> handle -> serialize,
//! telemetry and every modelled error.
//!
//! The miss is answered from the STORE, not assumed: the wrapper asks this service's own
//! store whether anything is held under the name and steps aside for a name it does hold,
//! so what the caller is told is what the store says.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationError,
    OperationRoutingTable, ServerHttpProtocol, Service, Violation, ViolationKind,
};

/// Which named resource a call's name member addresses: which store answers whether
/// anything is held under the name, and which member the name travels in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressedResource {
    /// A namespace, addressed by `namespaceName`.
    Namespace,
    /// A workgroup, addressed by `workgroupName`.
    Workgroup,
}

impl AddressedResource {
    /// The input member this resource's name travels in, as the model names it — which is
    /// also the path a violation of that member is reported at.
    #[must_use]
    pub fn member(self) -> &'static str {
        match self {
            Self::Namespace => "namespaceName",
            Self::Workgroup => "workgroupName",
        }
    }

    /// Whether this service's store holds a resource of this kind under `name`.
    ///
    /// `None` when the store cannot be reached at all, which is no answer about the name:
    /// such a request is left to the operation behind the wrapper, whose own handler
    /// answers the modelled server error for it.
    fn holds<Eng: Send + Sync + 'static>(self, engine: &Eng, name: &str) -> Option<bool> {
        let state = crate::state::service_state(engine)?;
        let state = state.lock();
        Some(match self {
            Self::Namespace => state.namespaces.contains_key(name),
            Self::Workgroup => state.workgroups.contains_key(name),
        })
    }
}

/// How ONE operation answers a name its lookup found nothing under: the modelled
/// `ResourceNotFoundException` of that operation's own error channel, serialized through
/// this service's protocol.
///
/// Per operation because a modelled error belongs to the operation that declares it: the
/// shape, the sentence and the status are the same for all of them
/// ([`crate::state::namespace_not_found_error`],
/// [`crate::state::workgroup_not_found_error`] and
/// [`crate::state::RESOURCE_NAME_REFUSAL_STATUS`]), but the enum that carries it is the
/// operation's.
pub type NotFoundAnswer = fn(&dyn ServerHttpProtocol, &str) -> Option<RtResponse>;

/// One modelled operation that LOOKS a resource UP by name, served so that a name outside
/// the form the model publishes for that member is answered by the lookup rather than by
/// the constraint walk.
///
/// The cost is DELIBERATE: a request this wrapper answers is read twice, once here and
/// once by the walk, because the framework hands no already-built input to an operation.
/// Both reads are the framework's own, over bytes its body limits already bound.
pub struct NameAddressedLookup<O, Eng: Send + Sync + 'static> {
    operation: O,
    /// The shared engine, so the wrapper asks the SAME store the wrapped handler reads.
    engine: Arc<Eng>,
    /// The resource this operation's name member addresses.
    resource: AddressedResource,
    /// How this operation answers a name nothing is held under.
    answer: NotFoundAnswer,
}

impl<O, Eng: Send + Sync + 'static> NameAddressedLookup<O, Eng> {
    /// Wrap one operation, already constructed from the shared engine.
    pub fn new(
        operation: O,
        engine: Arc<Eng>,
        resource: AddressedResource,
        answer: NotFoundAnswer,
    ) -> Self {
        Self {
            operation,
            engine,
            resource,
            answer,
        }
    }
}

impl<O, Eng> ErasedOperation for NameAddressedLookup<O, Eng>
where
    O: Operation + ErasedOperation,
    Eng: Send + Sync + 'static,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The answer is computed in one call that reads, uses and drops the protocol:
            // it is reached through `&dyn ErasedServiceDefinition`, which is not `Sync`,
            // so holding it across the await below would make this future non-`Send`.
            if let Some(answered) = self.lookup_miss(svc, req) {
                return answered;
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

impl<O: Operation, Eng: Send + Sync + 'static> NameAddressedLookup<O, Eng> {
    /// This operation's answer to a request whose only fault is that its name is outside
    /// the form the model publishes for it, and `None` for every other request — which is
    /// then served by the operation behind the wrapper.
    fn lookup_miss(&self, svc: &dyn Service, req: &RtRequest) -> Option<RtResponse> {
        // The codec the framework's own dispatch reads this request with: the author's
        // `override_protocol` where the service replaces the model-derived one — this
        // service's does ([`super::date_time_members`]) — else the one the definition
        // selects for this request. A wrapper that read the request with a different codec
        // from the operation behind it would find a different violation set.
        let protocol = svc
            .override_protocol()
            .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
        let refusing = ::service_common::validation::refusing_violations::<O>(protocol, req);
        let name = name_outside_its_published_form(&refusing, self.resource.member())?;
        // Answered from the store: a name it DOES hold a resource under is the wrapped
        // handler's to answer, not this wrapper's.
        if self.resource.holds(&*self.engine, &name)? {
            return None;
        }
        (self.answer)(protocol, &name)
    }
}

/// The name a request carries at `member` when the FORM published for that member is the
/// only thing the request broke, and `None` otherwise — for a request that satisfies the
/// model, for one that breaks another constraint of that member (its length bounds), and
/// for one that breaks anything about any other member.
///
/// That narrowing is what keeps this to the one rule: a request a lookup could not be
/// given a name from at all is still refused by the framework's walk, in the service's own
/// constraint wording.
fn name_outside_its_published_form(refusing: &[Violation], member: &str) -> Option<String> {
    let mut name = None;
    for violation in refusing {
        if violation.path != member {
            return None;
        }
        match &violation.kind {
            ViolationKind::Pattern(_) => name = violation.value.clone(),
            _ => return None,
        }
    }
    name
}

/// One operation's modelled not-found, rendered on the wire: the error shape, its sentence
/// and its members come from the modelled error, and the status is the one this service
/// answers a resource-NAME refusal with ([`crate::state::RESOURCE_NAME_REFUSAL_STATUS`]),
/// exactly as the wrapped handler answers the same miss.
///
/// `None` when the error could not be serialized at all, which leaves the request to the
/// operation behind the wrapper rather than answering a response that drops the
/// diagnosis.
fn answered<E: OperationError>(
    protocol: &dyn ServerHttpProtocol,
    error: E,
) -> Option<RtResponse> {
    let error = crate::scaffolded::Scaffolded::restated(
        crate::state::RESOURCE_NAME_REFUSAL_STATUS,
        error,
    );
    protocol
        .serialize_error(
            error.as_serializable(),
            error.variant_schema(),
            error.shape_name(),
            error.http_status(),
        )
        .ok()
}

/// A namespace name that resolves to nothing, as `GetNamespace` answers it.
fn get_namespace_miss(protocol: &dyn ServerHttpProtocol, name: &str) -> Option<RtResponse> {
    answered(
        protocol,
        crate::ops::get_namespace::GetNamespaceErrorModeled::ResourceNotFoundException(
            crate::state::namespace_not_found_error(name),
        ),
    )
}

/// ...as `UpdateNamespace` answers it.
fn update_namespace_miss(protocol: &dyn ServerHttpProtocol, name: &str) -> Option<RtResponse> {
    answered(
        protocol,
        crate::ops::update_namespace::UpdateNamespaceErrorModeled::ResourceNotFoundException(
            crate::state::namespace_not_found_error(name),
        ),
    )
}

/// ...and as `DeleteNamespace` answers it.
fn delete_namespace_miss(protocol: &dyn ServerHttpProtocol, name: &str) -> Option<RtResponse> {
    answered(
        protocol,
        crate::ops::delete_namespace::DeleteNamespaceErrorModeled::ResourceNotFoundException(
            crate::state::namespace_not_found_error(name),
        ),
    )
}

/// A workgroup name that resolves to nothing, as `GetWorkgroup` answers it.
fn get_workgroup_miss(protocol: &dyn ServerHttpProtocol, name: &str) -> Option<RtResponse> {
    answered(
        protocol,
        crate::ops::get_workgroup::GetWorkgroupErrorModeled::ResourceNotFoundException(
            crate::state::workgroup_not_found_error(name),
        ),
    )
}

/// ...as `UpdateWorkgroup` answers it.
fn update_workgroup_miss(protocol: &dyn ServerHttpProtocol, name: &str) -> Option<RtResponse> {
    answered(
        protocol,
        crate::ops::update_workgroup::UpdateWorkgroupErrorModeled::ResourceNotFoundException(
            crate::state::workgroup_not_found_error(name),
        ),
    )
}

/// ...and as `DeleteWorkgroup` answers it.
fn delete_workgroup_miss(protocol: &dyn ServerHttpProtocol, name: &str) -> Option<RtResponse> {
    answered(
        protocol,
        crate::ops::delete_workgroup::DeleteWorkgroupErrorModeled::ResourceNotFoundException(
            crate::state::workgroup_not_found_error(name),
        ),
    )
}

/// Serve `operation` behind [`NameAddressedLookup`], keyed by its own modelled name — the
/// routing key the protocol resolves and the generated table is keyed by, so a wrapped
/// operation cannot be filed under a key the protocol never resolves.
fn serve<Eng, O>(
    table: &mut OperationRoutingTable,
    engine: &Arc<Eng>,
    resource: AddressedResource,
    operation: O,
    answer: NotFoundAnswer,
) where
    Eng: Send + Sync + 'static,
    O: Operation + ErasedOperation + 'static,
{
    table.add_operation(
        O::NAME,
        Box::new(NameAddressedLookup::new(
            operation,
            Arc::clone(engine),
            resource,
            answer,
        )) as Box<dyn ErasedOperation>,
    );
}

/// Every call of this service that LOOKS a resource UP by its name, each served behind
/// [`NameAddressedLookup`] and built from the SAME shared engine the generated table's
/// copy is built from, so a wrapped operation reads and writes the one store.
///
/// The read, the update and the delete of each of the two named resources, and nothing
/// else: `CreateNamespace` and `CreateWorkgroup` are where the published form decides what
/// can exist, and `ListRecoveryPoints` — the only other call carrying a `NamespaceName` —
/// models no not-found at all, so a name it holds nothing under is no refusal of that
/// operation and this rule has no answer to give there.
pub fn name_addressed_lookups<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    serve(
        &mut table,
        engine,
        AddressedResource::Namespace,
        crate::ops::get_namespace::GetNamespace::new(Arc::clone(engine)),
        get_namespace_miss,
    );
    serve(
        &mut table,
        engine,
        AddressedResource::Namespace,
        crate::ops::update_namespace::UpdateNamespace::new(Arc::clone(engine)),
        update_namespace_miss,
    );
    serve(
        &mut table,
        engine,
        AddressedResource::Namespace,
        crate::ops::delete_namespace::DeleteNamespace::new(Arc::clone(engine)),
        delete_namespace_miss,
    );
    serve(
        &mut table,
        engine,
        AddressedResource::Workgroup,
        crate::ops::get_workgroup::GetWorkgroup::new(Arc::clone(engine)),
        get_workgroup_miss,
    );
    serve(
        &mut table,
        engine,
        AddressedResource::Workgroup,
        crate::ops::update_workgroup::UpdateWorkgroup::new(Arc::clone(engine)),
        update_workgroup_miss,
    );
    serve(
        &mut table,
        engine,
        AddressedResource::Workgroup,
        crate::ops::delete_workgroup::DeleteWorkgroup::new(Arc::clone(engine)),
        delete_workgroup_miss,
    );
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_schema_server::constraints::ViolationKind as Kind;

    /// One violation of `member`, of `kind`, carrying `value`.
    fn violation(member: &str, kind: Kind, value: &str) -> Violation {
        Violation {
            path: member.to_string(),
            kind,
            value: Some(value.to_string()),
            sensitive: false,
        }
    }

    /// RULE: the name is read out only when the published FORM of that one member is the
    /// only thing the request broke; every other refusal is left to the framework's walk.
    #[test]
    fn only_a_form_refusal_of_the_name_itself_is_answered_by_the_lookup() {
        let member = AddressedResource::Namespace.member();
        let rows: &[(&str, Vec<Violation>, Option<&str>)] = &[
            ("a request that satisfies the model", Vec::new(), None),
            (
                "a name outside the published form",
                vec![violation(
                    member,
                    Kind::Pattern("^[a-z0-9-]+$".to_string()),
                    "retail-BAD-analytics",
                )],
                Some("retail-BAD-analytics"),
            ),
            (
                "a name outside its length bounds as well",
                vec![
                    violation(member, Kind::MinLength(3), "AB"),
                    violation(member, Kind::Pattern("^[a-z0-9-]+$".to_string()), "AB"),
                ],
                None,
            ),
            (
                "a name outside its length bounds alone",
                vec![violation(member, Kind::MaxLength(64), "a-long-name")],
                None,
            ),
            (
                "the required name absent",
                vec![Violation {
                    path: member.to_string(),
                    kind: Kind::MissingRequiredMember,
                    value: None,
                    sensitive: false,
                }],
                None,
            ),
            (
                "another member of the same request outside its own form",
                vec![violation(
                    "trackName",
                    Kind::Pattern("^[a-zA-Z0-9_]+$".to_string()),
                    "a-track",
                )],
                None,
            ),
        ];
        for (case, refusing, expected) in rows {
            let answered = name_outside_its_published_form(refusing, member);
            assert_eq!(
                answered.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: each kind of name travels in the member the model names it by.
    #[test]
    fn each_resource_names_the_member_its_name_travels_in() {
        let rows = [
            (AddressedResource::Namespace, "namespaceName"),
            (AddressedResource::Workgroup, "workgroupName"),
        ];
        for (resource, expected) in rows {
            let member = resource.member();
            assert_eq!(
                member, expected,
                "case {resource:?}: expected {expected:?}, got {member:?}"
            );
        }
    }
}
