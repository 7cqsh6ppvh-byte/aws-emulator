// SPDX-License-Identifier: CC0-1.0

//! The refusals this service states from the REQUEST rather than from the violations
//! alone: a constraint a LIST's ELEMENTS break, stated at the list member, a constraint a
//! MAP's VALUES break, stated at the map member, and a clause about a COLLECTION member,
//! which quotes the collection the request carried.
//!
//! ## The rules
//!
//! **A constraint a list's ELEMENTS or a map's VALUES break.** The framework's constraint
//! walk reports such a violation at the ELEMENT or ENTRY it found it on —
//! `'<list>.<1-based position>.member'`, `'<map member>.<key>'`, quoting that one value and
//! naming only the constraint it broke — because that is where the value is. SageMaker
//! reports it at the COLLECTION member: the subject is the WHOLE list or map that member
//! held, rendered the way one renders, and the requirement is the element (or value)
//! shape's own complete constraint set nested inside `Member must satisfy constraint:
//! [ … ]` / `Map value must satisfy constraint: [ … ]`. So a collection with two offending
//! entries is ONE validation error, and a caller is told everything an entry has to satisfy
//! rather than the one bound that happened to fail.
//!
//! **A clause about a COLLECTION member.** A `@length` on a map or a list is checked ON the
//! member, before the walk descends into the entries, so the only rendering the framework
//! has for the rejected value is a summary of that collection's SIZE — `<n> items` for a
//! list, `<n> entries` for a map (`vendor/smithy-schema-server/src/constraints.rs`) — which
//! is no value any caller sent. AWS states the collection itself: a map as
//! `{<key>=<value>, …}`, a list as `[<element>, …]` with each element rendered as its own
//! value. The rendering and every bound on it are the shared collecting walk's, and the
//! restoring is [`super::validation::quoting_collections`], the one place this service
//! words it.
//!
//! Both are one rule about every collection member of every operation rather than one about
//! a named member, so each is applied over the violations the framework's own walk found
//! ([`super::validation::refusal`]) rather than in any handler: nothing here re-checks
//! anything, and a request the framework would accept is never refused by it.
//!
//! The grouping, the nested set and the envelope are shared with the rest of the tree —
//! the set is read off the MODEL (the operation's own input schema, since the refusal
//! carries only the constraints that FAILED) through
//! [`::service_common::validation_message::element_constraint_set`], and the wrapper around
//! it is that module's [`::service_common::validation_message::element_set_requirement`].
//! What this module owns is the collecting half; which LIST an element clause may quote is
//! [`super::list_element_refusals`]'s.
//!
//! ## Where it is applied
//!
//! In an operation wrapper every routable request of this service passes through
//! ([`StatedFromRequest`]), because the collecting half needs the REQUEST:
//! `Service::override_refusal` is handed violations alone, while the value half of a clause
//! stated at a list member is that member's own value and the value half of a clause about a
//! collection member is that collection — neither of which a violation carries. The cost is
//! that a request whose operation declares such a member is read twice — once here and once
//! in the operation's own sequence — which `services/common/src/validation.rs` records as the
//! core seam this re-read exists only until.
//!
//! The pass covers EVERY operation this crate serves: the collector table ([`collector`]) is
//! generated from the crate's own `src/ops/` surface by `build.rs`, so nothing about the
//! rules' reach is kept by hand and an operation added to that directory is collected the
//! moment it is added. WHICH of those operations reads its request a second time is decided
//! from the MODEL, per request, by [`declares_a_collection`]: an input declaring only
//! scalars has no collection member for either clause to be about, and is handed straight
//! on.
//!
//! One LIMIT of the ELEMENT rule, which is the SET rather than the collecting: the element
//! shape's constraints are read off the operation's own input shape, which is the schema
//! codegen attaches a top-level collection member's element constraints to, so a collection
//! nested INSIDE a structure the input carries resolves to no set and keeps the framework's
//! own per-element clause. A recording that shows such a nested collection stated at its
//! member is the signal to hand the declaring structures' schemas over too, which is the one
//! change that needs.
//!
//! One LIMIT of the COLLECTION clause, and it is the shared walk's rather than this
//! layer's: a collection renders only when every one of its elements does, and under the
//! structure form this service's recordings show — the members a structure SET, printed
//! under its shape's name — a structure reached as a struct MEMBER has no name to print,
//! because a member schema carries the member's name and nothing of its target shape
//! (`services/common/src/validation.rs` records that as a limit of the frozen schema crate).
//! So a collection whose elements themselves nest a structure (`CreateInferenceExperiment`'s
//! `ModelVariants`, whose elements carry an infrastructure configuration) keeps the
//! framework's own size summary, which is the fail-safe direction: a clause states the
//! member and the requirement rather than a value missing a part of itself. What would
//! change it is the shared walk's declared-members form, which names such a structure — and
//! which no recording of this service distinguishes from the set-members form yet, since
//! every structure a recorded clause quotes has all of its members set.
//!
//! The one collection clause that needs NO request is the EMPTY collection, which its own
//! summary determines completely (`0 items` is `[]`, `0 entries` is `{}`): that one is also
//! stated at the centralized refusal seam, through the same renderer
//! ([`super::validation::quoting_collections`]), so it is worded identically whichever layer
//! answers the request.

use std::collections::HashMap;

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema::{Schema, ShapeType};
use ::aws_smithy_schema_server::ProtocolError;
use ::service_common::submitted_collections::submitted_scalar_map_entries_at;
use ::service_common::validation::{
    list_of_element, refusing_violations_with_mapped_echoes, SubmittedEcho,
};
use ::service_common::validation_message::element_constraint_set;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, Refused, ServerHttpProtocol, Service,
    Violation,
};

/// How one operation's refusing violations and submitted collections are collected: the
/// framework's own walk over that operation's input schema, which is why a collector is
/// needed per operation rather than one for the service.
type Collect = fn(&dyn ServerHttpProtocol, &RtRequest) -> Option<(Vec<Violation>, Refused)>;

/// The collector for each operation of this service, resolved by the operation's own wire
/// name ([`Operation::NAME`], so no name is spelled twice).
///
/// The operation TYPE is named with a placeholder engine, because nothing here constructs
/// one: only the operation's name and its input schema are read, and both are associated
/// constants of the type.
macro_rules! collected_per_operation {
    ( $( $module:ident :: $operation:ident ),* $(,)? ) => {
        /// The collector for the operation `key` names, or `None` when the key names no
        /// operation of this service.
        fn collector(key: &str) -> Option<Collect> {
            $(
                if key == <crate::ops::$module::$operation<()> as Operation>::NAME {
                    return Some(stated_from_request::<crate::ops::$module::$operation<()>>);
                }
            )*
            None
        }
    };
}

// EVERY operation this crate serves, generated from its own `src/ops/` surface by
// `build.rs` — the rules above are about every collection member of every operation, so the
// pass is applied over the whole surface and nothing about its reach is kept by hand. Which
// of those operations actually reads its request a second time is decided from the MODEL,
// per request, by [`declares_a_collection`].
include!(concat!(env!("OUT_DIR"), "/collected_operations.rs"));

/// Whether `input` declares a member a clause of either class can be about: a LIST or a MAP
/// member, or a STRUCTURE (or union) member, which may carry one.
///
/// This is what decides the REACH of the two rules, and it reads the MODEL: an operation
/// whose input declares only scalars has no collection member for either clause to be
/// about, so its request is never read a second time, and an operation that does declare
/// one is collected whether or not any recording covers it.
///
/// A member schema carries its own shape type but not the members of the shape it targets
/// (the frozen schema crate's limit, which `services/common/src/validation.rs` records), so
/// a collection nested inside a structure the input carries cannot be seen from here: a
/// structure member therefore counts as possibly carrying one. That is the fail-safe
/// direction — a second read of a request that turns out to carry no collection, never a
/// clause this service fails to state.
fn declares_a_collection(input: &Schema) -> bool {
    input.members().iter().any(|member| {
        matches!(
            member.shape_type(),
            ShapeType::List | ShapeType::Map | ShapeType::Structure | ShapeType::Union
        )
    })
}

/// The refusal this service states for `req` under the operation `O`, or `None` when the
/// request breaks no constraint this module words from the request — which leaves the
/// framework's own answer, and this service's other wording of it, exactly as they are.
fn stated_from_request<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    // An operation whose input declares no collection member at all has nothing either
    // clause can be about, so its request is not read a second time.
    if !declares_a_collection(O::INPUT_SCHEMA) {
        return None;
    }
    // The violations, the RENDERINGS of the values they are about and the lists the request
    // carried, out of ONE walk: the value half of a clause stated at a list member is that
    // member's own value, and the value half of a clause about a collection member is that
    // collection, neither of which a violation carries.
    let (refusing, submitted) = refusing_violations_with_mapped_echoes::<O>(protocol, req);
    let (found, echoes): (Vec<Violation>, Vec<SubmittedEcho>) = refusing.into_iter().unzip();
    let stated_at_the_list = found
        .iter()
        .any(|violation| list_of_element(&violation.path).is_some());
    // The maps a clause stated at a MAP member quotes, read back out of the request the
    // same way the lists above are: a map reaches the validating walk as the built input's
    // own unordered map, so the member's own value is in the REQUEST and nowhere else.
    let maps = submitted_maps::<O>(&found, req);
    let violations = super::validation::quoting_collections(found.clone(), &echoes);
    // Only these classes are reworded here. A refusal this layer restored nothing for
    // is handed back to the centralized seam untouched — an absent required member, a bound
    // on a plain member, a value outside an enum a plain member targets — which words it
    // through the SAME renderers, so the wording cannot differ between the two paths.
    if !stated_at_the_list && maps.is_empty() && quotes_the_same_values(&found, &violations) {
        return None;
    }
    let quoted = super::list_element_refusals::quotable_lists(&violations, submitted);
    let stated =
        super::validation::refusal(&violations, &[O::INPUT_SCHEMA], &quoted, &maps)?;
    Some((violations, stated))
}

/// The most distinct MAP members one refusal reads the request's body for.
///
/// The read count has to be bounded by the MODEL and not by the request: a constraint
/// broken by one of a map's VALUES is reported at `<map member>.<key>`, where the key is
/// the caller's own text, so one request can present as many distinct paths as it sent
/// entries. This bounds the DISTINCT members read instead — well above the map members any
/// input of this model declares, and a constant — so one refusal reads the body a fixed
/// number of times whatever a request chooses. The same bound
/// `::service_common::submitted_collections` states for its own reader, restated here
/// because this layer reads through that module's per-path entry point rather than through
/// its private table.
const MAX_PARSED_MAP_MEMBERS: usize = 16;

/// The maps the request carried at the members a clause of the MAP-VALUE class is stated
/// at, keyed by that member and rendered the way a clause quotes one
/// ([`super::validation::rendered_submitted_map`]).
///
/// A member is read only when the operation's own input declares a VALUE constraint set for
/// it ([`element_constraint_set`], which answers for a collection member and for nothing
/// else), so a nested structure member whose body happens to be an object of strings is
/// never read and never quoted; a violation whose value the validating walk WITHHELD (a
/// `@sensitive` member's) is skipped, so no map a refusal may not disclose is read back at
/// all; and only [`MAX_PARSED_MAP_MEMBERS`] distinct members are read. The entries come
/// from the shared reader, which reads the body the server has already buffered, over that
/// one member, through the codec's own parser.
fn submitted_maps<O: Operation>(
    violations: &[Violation],
    req: &RtRequest,
) -> HashMap<String, String> {
    let body = req.body().bytes().unwrap_or_default();
    let mut members: Vec<&str> = violations
        .iter()
        .filter(|violation| !violation.sensitive)
        .filter_map(|violation| violation.path.split_once('.'))
        .map(|(member, _)| member)
        .filter(|member| element_constraint_set(&[O::INPUT_SCHEMA], member).is_some())
        .collect();
    members.sort_unstable();
    members.dedup();
    members
        .into_iter()
        .take(MAX_PARSED_MAP_MEMBERS)
        .filter_map(|member| {
            let entries = submitted_scalar_map_entries_at(body, &[member])?;
            Some((
                member.to_string(),
                super::validation::rendered_submitted_map(&entries),
            ))
        })
        .collect()
}

/// Whether every clause of `stated` quotes the value the framework's own walk stored, i.e.
/// whether this layer restored nothing the centralized seam would not restore itself.
fn quotes_the_same_values(found: &[Violation], stated: &[Violation]) -> bool {
    found
        .iter()
        .zip(stated)
        .all(|(found, stated)| found.value == stated.value)
}

/// The refusal this service states for one request from the request itself, by the operation
/// its routing key names, or `None` for an operation these classes cannot arise in and for a
/// request that breaks no such constraint.
fn stated(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let key = protocol.routing_key(req).ok()?;
    collector(key)?(protocol, req)
}

/// The modelled operation this service's routing table names for this request, or `None`
/// when the request names none.
fn modeled_operation<'s>(svc: &'s dyn Service, req: &RtRequest) -> Option<&'s dyn ErasedOperation> {
    let key = svc.definition().protocol().routing_key(req).ok()?;
    svc.definition().routing_table().get(key)
}

/// Serves a modelled operation through the framework exactly as the routing table would,
/// after answering the refusals this service states from the REQUEST rather than from the
/// violations alone (see the module header).
///
/// It stores no operation of its own: the one it delegates to is the one the service's
/// routing table names for the request, so the framework still owns the whole
/// deserialize → validate → handle → serialize sequence, every status, code and message it
/// answers with, and that operation's own telemetry.
pub struct StatedFromRequest;

impl ErasedOperation for StatedFromRequest {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The definition is read, used and dropped inside each statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused = stated(svc.definition().protocol(), req);
            if let Some((violations, stated)) = refused {
                return svc.definition().refusal_response(
                    ProtocolError::Invalid(violations),
                    Some(stated),
                    req,
                );
            }
            match modeled_operation(svc, req) {
                Some(operation) => operation.run(svc, req, ctx).await,
                // Unreachable through `Service::override_operation`, which hands this
                // wrapper back only for a request the routing table holds the key of;
                // answered as the framework answers an unroutable request rather than
                // guessed at.
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names" — the operation
        // this wrapper delegates to, so its model-declared schemes decide and wrapping an
        // operation cannot weaken them.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every operation this crate serves is collected — the table is the whole
    /// `src/ops/` surface — and a key that names no operation of this service is not.
    #[test]
    fn every_operation_of_this_service_is_collected() {
        // Rows span the operation surface: the batch node calls and the lineage updates
        // whose input declares a list of scalars, the two the recordings of this rule
        // reached, a create whose only collections are nested in structures, and the
        // readers and deletes whose input declares nothing but scalars.
        for key in [
            "BatchDeleteClusterNodes",
            "BatchRebootClusterNodes",
            "BatchReplaceClusterNodes",
            "BatchDescribeModelPackage",
            "DeleteTags",
            "CreateOptimizationJob",
            "UpdateTrialComponent",
            "Search",
            "StopInferenceExperiment",
            "CreateInferenceExperiment",
            "UpdateInferenceExperiment",
            "CreateTrainingJob",
            "AttachClusterNodeVolume",
            "CreateComputeQuota",
            "CreateMlflowTrackingServer",
            "DescribeCluster",
            "DeletePipeline",
        ] {
            assert!(
                collector(key).is_some(),
                "case {key:?}: expected the operation to be collected"
            );
        }
        for key in ["NotAnOperation", "", "Search "] {
            assert!(
                collector(key).is_none(),
                "case {key:?}: expected a key naming no operation not to be collected"
            );
        }
    }

    /// RULE: the REACH of the two rules is the model's — an input that declares a
    /// collection member, or a structure that may carry one, is read a second time, and an
    /// input of scalars alone is not.
    #[test]
    fn the_inputs_read_a_second_time_are_the_ones_declaring_a_collection() {
        // Rows differ along the collection kind the input declares and where it sits: a
        // list of scalars, a bounded map, a list of structures nested in a structure
        // member, and an input that declares neither.
        let rows: [(&str, &'static Schema, bool); 6] = [
            (
                "a list of scalars of its own",
                crate::ops::types::BATCH_DELETE_CLUSTER_NODES_INPUT_SCHEMA,
                true,
            ),
            (
                "a bounded map of its own",
                crate::ops::types::STOP_INFERENCE_EXPERIMENT_INPUT_SCHEMA,
                true,
            ),
            (
                "a bounded list nested in a structure member",
                crate::ops::types::SEARCH_INPUT_SCHEMA,
                true,
            ),
            (
                "a bounded list of structures of its own",
                crate::ops::types::CREATE_INFERENCE_EXPERIMENT_INPUT_SCHEMA,
                true,
            ),
            (
                "one name and nothing else",
                crate::ops::types::DESCRIBE_CLUSTER_INPUT_SCHEMA,
                false,
            ),
            (
                "a pipeline name and a client token",
                crate::ops::types::DELETE_PIPELINE_INPUT_SCHEMA,
                false,
            ),
        ];

        for (case, input, expected) in rows {
            assert_eq!(
                declares_a_collection(input),
                expected,
                "case {case:?}: expected declares_a_collection to be {expected}"
            );
        }
    }
}
