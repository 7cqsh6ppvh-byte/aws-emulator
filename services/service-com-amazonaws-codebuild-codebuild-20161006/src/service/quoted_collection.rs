// SPDX-License-Identifier: CC0-1.0

//! The one half of a constraint refusal of this service that [`super::refusal`] cannot
//! state: the COLLECTION a clause about a collection member is about.
//!
//! # The rule
//!
//! A value outside a constraint the model declares is refused before any handler runs, over
//! one clause per violation, each naming the value that was rejected, the member path it sat
//! at and the requirement it failed. The value is the only place the request's own input is
//! reported back, so a client comparing it against what it sent has to see its own input.
//!
//! A `@length` on a list is checked ON THE MEMBER, before the validating walk descends into
//! the elements, so the only rendering the framework has for the rejected value there is a
//! SUMMARY of its size — `<n> items`
//! (`vendor/smithy-schema-server/src/constraints.rs`) — which is not a value any caller
//! sent. The value the clause states is the list itself: its elements in request order,
//! comma-separated, in brackets.
//!
//! # Why a per-operation layer, and why this service's own
//!
//! [`Service::override_refusal`](smithy_server_runtime::Service::override_refusal) is handed
//! the violations alone and never the request they were found in, so the elements cannot be
//! recovered there. This layer is where they can: a per-operation wrapper, which has the
//! request and can re-read it.
//!
//! The tree's TURNKEY wrapper for that
//! (`service_common::submitted_collections::StatedClauseTable` over
//! `QuotingSubmittedCollections`) states each clause with the FRAMEWORK's own sentence and
//! assembles the message itself, taking only the error code and the answered-as hook from the
//! service. This service does not word its refusals that way: a violation of a rule CodeBuild
//! states ITSELF is the whole answer ([`super::refusal`] — the empty-identifier-list
//! sentences, the over-long input resource list, the timeout windows, the name character sets,
//! the sort criterion), and the shared pass would drop every one of them from any refusal that
//! also carries a quoted collection. So this service words the whole refusal through its own
//! seam and reaches the SHARED rule and the SHARED renderings from here, the way the sibling
//! services with their own clause wording do
//! (`service-com-amazonaws-rolesanywhere-rolesanywhere/src/service/submitted_collections.rs`,
//! `service-com-amazonaws-cloudhsmv2-baldrapiservice`,
//! `service-com-amazonaws-cognitoidentity-awscognitoidentityservice`): what is local is the
//! few lines of wrapper that reach them.
//!
//! Nothing is re-implemented and no check is repeated in other words: the violations and the
//! rendered collections come from the tree's shared collecting walk
//! (`service_common::validation::refusing_violations_with_echoes`, which runs the protocol's
//! own deserializer and the framework's own `constraints::validate` and owns every bound on
//! what one clause may quote), the restoring rule is
//! `service_common::validation_message::quoting_the_submitted_collection`, the whole message
//! is the one [`super::refusal`] words every other refusal of this service with, and the
//! status and the wire envelope come from the framework's own refusal channel. A refusal with
//! no such clause is left to that channel untouched, so a request this layer changes nothing
//! about is answered exactly as before — through [`super::served_operation`], which is the
//! layer every other request of this service is served through.
//!
//! # Which clauses quote their collection, and which keep the framework's summary
//!
//! Every clause stated at a member the shared walk could render the submitted collection of —
//! a list of SCALARS, including the EMPTY list a request carried nothing in, which renders as
//! `[]`. Two classes keep the framework's own count summary, both the fail-safe direction: a
//! list whose elements have no text rendering of their own, and a member whose value the walk
//! WITHHELD — one the model marks `@sensitive`, where a clause quoting the collection would be
//! the one place that value could still be disclosed. Past the walk's own position and byte
//! bounds the summary stands too. The clause still names the member, the requirement and the
//! bound that was broken.
//!
//! The operations served through this pass are the ones whose input declares a bounded list
//! whose elements the walk can render ([`quoting_submitted_collections`]): an operation whose
//! model declares none can never produce such a clause, and a request to it is not read twice
//! for nothing.

use ::std::marker::PhantomData;

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::service_common::validation::refusing_violations_with_echoes;
use ::service_common::validation_message::quoting_the_submitted_collection;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationRoutingTable, Refused,
    Service, Violation,
};

/// One modelled operation, served so that a constraint clause about a collection member
/// states the collection the request carried.
///
/// Zero-sized: it holds no engine and no operation instance. It carries the operation TYPE,
/// which is all it needs — the input shape to read the request into and that shape's
/// `Schema` to read it against — and hands a request it does not refuse to the layer the
/// generated routing table is reached through ([`super::served_operation`]), so there is no
/// second instance of any operation and no second store.
///
/// The cost is DELIBERATE: the body of a request to one of these operations is read twice,
/// here and in the operation's own sequence, because the framework hands no already-built
/// input to an operation.
struct QuotingSubmittedCollection<Op> {
    /// The operation this wrapper reads the request for; carried as a type, not a value.
    operation: PhantomData<fn() -> Op>,
}

impl<Op> QuotingSubmittedCollection<Op> {
    /// The wrapper for one operation type. Const because it holds nothing.
    const fn new() -> Self {
        Self {
            operation: PhantomData,
        }
    }
}

impl<Op: Operation> ErasedOperation for QuotingSubmittedCollection<Op> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The whole refusal is decided — and the borrow of the definition it is rendered
            // through taken and dropped — BEFORE the await below:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding one across that await
            // would make this future non-`Send`.
            if let Some(refused) = quoting_refusal::<Op>(svc, req) {
                return refused;
            }
            super::served_operation::SERVED_OPERATION_LAYER
                .run(svc, req, ctx)
                .await
        })
    }

    /// `None` — the framework reads the schemes off the MODELLED operation the request's
    /// routing key names, which is where the model bakes them, so wrapping an operation
    /// cannot change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        None
    }
}

/// The refusal `req` earns from `Op`'s own constraints when at least one of its clauses can
/// state a collection the request submitted — or `None`, which is every other request,
/// including one these constraints refuse only by clauses this changes nothing about, so the
/// framework's own channel answers it exactly as before.
fn quoting_refusal<Op: Operation>(svc: &dyn Service, req: &RtRequest) -> Option<RtResponse> {
    let refusing = refusing_violations_with_echoes::<Op>(svc.definition().protocol(), req);
    let mut quoted_a_collection = false;
    // Each violation as the walk found it, paired with the collection a clause stated at its
    // member quotes: the sentence this service states is chosen from the former and the
    // shared envelope's clause from the latter ([`super::refusal::message_quoting`]).
    let mut stated: Vec<(Violation, Option<String>)> = Vec::with_capacity(refusing.len());
    for (violation, echo) in refusing {
        // A value the validating walk WITHHELD is not put back: the walk drops the value of a
        // member the model marks `@sensitive` as it records the violation, and a clause
        // quoting the collection would be the one place it could still be disclosed. The
        // clause still names the member, the requirement and the bound that was broken.
        let collection = if violation.sensitive {
            None
        } else {
            let quoted = quoting_the_submitted_collection(violation.clone(), echo);
            (quoted.value != violation.value)
                .then_some(quoted.value)
                .flatten()
        };
        quoted_a_collection |= collection.is_some();
        stated.push((violation, collection));
    }
    if !quoted_a_collection {
        return None;
    }
    // Every sentence, the envelope over the clauses and the error code are the ones this
    // service words every other refusal with — stated against THIS operation's input, which
    // is the input the violations were found against — so the only difference from the
    // refusal the framework's own channel would have rendered is the collection a clause
    // about a collection quotes.
    let message = super::refusal::message_quoting(&stated, Some(Op::INPUT_SCHEMA));
    let violations: Vec<Violation> = stated
        .into_iter()
        .map(|(violation, _)| violation)
        .collect();
    Some(svc.definition().refusal_response(
        ::aws_smithy_schema_server::ProtocolError::Invalid(violations),
        Some(Refused {
            code: super::refusal::REFUSAL_CODE.to_string(),
            message,
        }),
        req,
    ))
}

/// Wire one `crate::ops::<module>::<Operation>` per line into `table` as a
/// [`QuotingSubmittedCollection`] wrapper, keyed by the operation's own modelled name — the
/// routing key `ServerHttpProtocol::routing_key` resolves and the generated table is keyed
/// by, read off the operation rather than typed again here.
macro_rules! quoting_operations {
    ($table:expr, $($module:ident :: $operation:ident),+ $(,)?) => {
        $(
            $table.add_operation(
                <crate::ops::$module::$operation<Eng> as Operation>::NAME,
                ::std::boxed::Box::new(
                    QuotingSubmittedCollection::<crate::ops::$module::$operation<Eng>>::new(),
                ) as ::std::boxed::Box<dyn ErasedOperation>,
            );
        )+
    };
}

/// The operations this service serves through the quoting pass: the ones whose input
/// declares a list the model BOUNDS whose elements have a text rendering, which are the only
/// ones a clause quoting a collection can arise on.
///
/// Derived from the model rather than from the members one recording exercises:
/// `tests::every_bounded_collection_input_is_served_through_the_pass` rebuilds the set from
/// the Smithy model that ships beside this crate and fails when an input the model bounds a
/// collection on is missing from this table, or when one that bounds none is in it.
///
/// Keyed by the routing key the protocol resolves — the operation's own modelled name — so a
/// wrapped operation cannot land under a key the protocol never resolves. Every other
/// operation is absent from this table and is served exactly as before.
pub(super) fn quoting_submitted_collections<Eng: Send + Sync + 'static>() -> OperationRoutingTable
{
    let mut table = OperationRoutingTable::new();
    quoting_operations!(
        table,
        batch_delete_builds::BatchDeleteBuilds,
        batch_get_build_batches::BatchGetBuildBatches,
        batch_get_builds::BatchGetBuilds,
        batch_get_command_executions::BatchGetCommandExecutions,
        batch_get_fleets::BatchGetFleets,
        batch_get_projects::BatchGetProjects,
        batch_get_report_groups::BatchGetReportGroups,
        batch_get_reports::BatchGetReports,
        create_fleet::CreateFleet,
        create_project::CreateProject,
        update_fleet::UpdateFleet,
        update_project::UpdateProject,
    );
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This service's Smithy model, as it ships beside this crate. Read at test time rather
    /// than embedded: it is megabytes of JSON that no non-test build needs.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-codebuild-codebuild-20161006.json"
    );

    /// How deep a member chain is followed looking for a bounded collection: an input's own
    /// members, and the members of the structures they target, which is where this model's
    /// nested bounded lists sit (`vpcConfig.subnets`).
    const MAX_MEMBER_DEPTH: usize = 4;

    /// The Smithy types a value has a TEXT rendering for, and so the element types a
    /// collection the shared walk can render is made of: the simple shapes, the enumerated
    /// ones, and the timestamp. A list of STRUCTURES (`TagList` of `Tag`) is not one of them —
    /// the walk records no leaf for an element that is itself a structure — so a clause about
    /// such a list keeps the framework's count summary and the operation that declares it is
    /// not read twice for nothing.
    const RENDERED_ELEMENT_TYPES: [&str; 13] = [
        "bigDecimal",
        "bigInteger",
        "blob",
        "boolean",
        "byte",
        "double",
        "enum",
        "float",
        "integer",
        "intEnum",
        "long",
        "short",
        "string",
    ];

    /// Whether `shape` is a LIST the model bounds above whose elements have a text rendering —
    /// the only kind of collection a clause of this service can be asked to quote.
    fn is_quotable_collection(
        shapes: &serde_json::Map<String, serde_json::Value>,
        shape: &serde_json::Value,
    ) -> bool {
        if shape["type"] != "list" || shape["traits"]["smithy.api#length"]["max"].is_null() {
            return false;
        }
        shape["member"]["target"]
            .as_str()
            .and_then(|target| shapes.get(target))
            .and_then(|element| element["type"].as_str())
            .is_some_and(|element| RENDERED_ELEMENT_TYPES.contains(&element))
    }

    /// Whether the structure `shape` declares a quotable collection, at its own members or
    /// below them.
    fn declares_a_bounded_collection(
        shapes: &serde_json::Map<String, serde_json::Value>,
        shape: &serde_json::Value,
        depth: usize,
    ) -> bool {
        if depth == 0 {
            return false;
        }
        let Some(members) = shape["members"].as_object() else {
            return false;
        };
        members.values().any(|member| {
            member["target"]
                .as_str()
                .and_then(|target| shapes.get(target))
                .is_some_and(|target| {
                    is_quotable_collection(shapes, target)
                        || declares_a_bounded_collection(shapes, target, depth - 1)
                })
        })
    }

    /// The simple name of a Smithy shape id (`com.amazonaws.codebuild#StopBuild` ->
    /// `StopBuild`).
    fn simple_name(shape_id: &str) -> &str {
        shape_id.rsplit('#').next().unwrap_or(shape_id)
    }

    /// RULE applied to the whole model: every operation whose input declares a collection the
    /// model bounds is served through the quoting pass, and no operation that declares none
    /// is — so an input the model gains a bounded collection on fails here instead of
    /// silently answering a clause with the framework's count summary in it.
    ///
    /// The table is built over the unit engine: the wrappers hold no engine, so which engine
    /// type the table is instantiated for decides nothing about its membership.
    #[test]
    fn every_bounded_collection_input_is_served_through_the_pass() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("the model declares shapes");
        let table = quoting_submitted_collections::<()>();
        for (shape_id, shape) in shapes {
            if shape["type"] != "operation" {
                continue;
            }
            let operation = simple_name(shape_id);
            let bounded = shape["input"]["target"]
                .as_str()
                .and_then(|target| shapes.get(target))
                .is_some_and(|input| {
                    declares_a_bounded_collection(shapes, input, MAX_MEMBER_DEPTH)
                });
            assert_eq!(
                table.get(operation).is_some(),
                bounded,
                "case {operation:?}: an input that bounds a collection is served through the \
                 pass and one that does not is not; the model says bounded={bounded}"
            );
        }
    }
}
