// SPDX-License-Identifier: CC0-1.0

//! How this service states a request the framework refused before any handler ran.
//!
//! The envelope, the member paths and every requirement sentence are the framework's and the
//! tree's shared ones (`service_common::validation_message`), reached rather than restated.
//! THREE renderings inside them are this service's, and each is one rule about the whole
//! surface rather than about the members one report happened to cite:
//!
//! 1. a constraint broken by an ELEMENT of a list member is stated AT THAT LIST MEMBER — no
//!    element position and no `member` step in the path — quoting the list the request sent
//!    and nesting the ELEMENT SHAPE'S WHOLE declared constraint set inside
//!    `Member must satisfy constraint: [ … ]` ([`element_set`]). The set is the element
//!    shape's, not just the constraint that happened to fail, so a request breaking two of an
//!    element's constraints — or carrying two offending elements — is ONE validation error
//!    about one member. It is read off the MODEL (the schemas handed over), because a
//!    violation carries only what failed. A constraint broken by the list ITSELF (its own
//!    `@length`), and one broken by a member inside a structure element, keep their own clause
//!    and their own path;
//! 1a. a clause about a COLLECTION member quotes the collection that member held, as AWS
//!    renders one (`[<element>, …]`), where the framework's walk has only its own size summary
//!    of it (`<n> items`), which is a value no caller sent: a collection the request carried
//!    no element in is quoted as the empty rendering of its kind, and one this layer cannot
//!    render in full keeps the valueless clause rather than a collection the caller did not
//!    send (every bound on that is the tree's shared restoring rule's);
//! 2. a `@pattern` requirement quotes the expression this service PUBLISHES for the member's
//!    shape: by default the model's expression without the `^`/`$` pair a model writes around
//!    a whole-value match, and the model's own text for the expressions this service publishes
//!    with that pair ([`PUBLISHED_AS_DECLARED`]). The CHECK always uses the model's pattern as
//!    written — only the rendering is chosen here;
//! 3. a FLOATING-POINT member's submitted value is quoted the way this service writes one
//!    (`101.0`, not `101`), and a clause about a BLOB member states NO value at all. Both are
//!    [`super`]'s rules, applied here so every path words one refusal the same way.
//!
//! ## Why part of it cannot live in `Service::override_refusal`
//!
//! That seam is handed the violations ALONE. The collection a clause about a collection member
//! quotes — the whole list the request carried — is in none of them, so it can only be read
//! where the request still is: around the operation. [`super::StatedPerOperation`] is that
//! wrapper, and [`stated_from_request`] is what it asks. A refusal that reaches the centralized
//! walk anyway is stated through the SAME [`stated`] function with no collection in hand, so
//! the two paths cannot word one refusal differently — that one just has only the violations to
//! state from.

use ::std::collections::{HashMap, HashSet};

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::aws_smithy_schema::Schema;
use ::service_common::validation::{unanchored, SubmittedEcho};
use ::service_common::validation_message::{
    aws_validation_refusal_over_elements_stating_quoting_withholding, element_constraint_set,
    element_set_requirement, quoting_an_empty_submitted_collection,
    quoting_the_submitted_collection, requirement, submitted_collection,
};
use ::smithy_server_runtime::{Operation, Refusal, Refused, ServerHttpProtocol};
use aws_smithy_schema_server::{Violation, ViolationKind};

/// The expressions this service publishes EXACTLY as its model declares them, anchors
/// included.
///
/// A `@pattern` clause quotes the expression the service publishes for the member's SHAPE, and
/// one API publishes both forms: the expression inside the whole-value `^`/`$` pair for one
/// shape, and the model's own text for another. Which of the two a shape takes cannot be read
/// off the text — both are spelled `^…$` in the model — so it is reference data about the
/// shape, keyed by the EXPRESSION, since what is published belongs to the shape and therefore
/// holds for every member targeting it: in any operation, in whatever binding carried the
/// value, and inside the constraint set stated at a collection of them.
///
/// The one row is the expression `JobId`, `MediaAnalysisJobId` and `ClientRequestToken`
/// declare (`smithy_query(query="shape",shape="JobId,MediaAnalysisJobId,ClientRequestToken")`),
/// which this service is recorded quoting with its pair — so every `jobId`, every
/// `clientRequestToken` and the media-analysis job id are quoted alike. Every other
/// expression of this model is published without the pair, which is [`unanchored`]'s rule and
/// needs no row.
const PUBLISHED_AS_DECLARED: &[&str] = &["^[a-zA-Z0-9-_]+$"];

/// The expression a clause quotes for the modelled `pattern`: without the `^`/`$` pair a model
/// writes around a whole-value match, and as the model writes it for the expressions this
/// service publishes that way ([`PUBLISHED_AS_DECLARED`]).
///
/// The DROP is the tree's shared one ([`unanchored`]), called rather than restated, so a
/// doubly wrapped expression — this model writes `^(^arn:…$)$` for its resource ARNs — keeps
/// the anchors of the expression the pair encloses.
pub(super) fn stated_expression(pattern: &str) -> String {
    if PUBLISHED_AS_DECLARED.contains(&pattern) {
        return pattern.to_string();
    }
    unanchored(pattern)
}

/// The shapes this model NESTS a constrained list member inside, which no operation's input
/// declares a member of itself.
///
/// A violation path names the member the model constrained in its LAST segment, and a member
/// schema carries its own traits rather than the members of the shape it targets
/// (`Schema::new_member` takes a shape type and a name), so the element set of a nested list
/// is looked up in the shape that DECLARES that member. These are those shapes; the
/// operation's own input shape is handed over beside them ([`declaring_shapes`]), which is
/// what tells two operations declaring one member name over DIFFERENT element shapes apart.
///
/// A list nested in a shape this does not name keeps the framework's own per-element clause
/// rather than being stated wrongly, and each of the three is exercised end to end by the
/// nested rows of `tests/all/constraint_clause_rules.rs` — which is what pins this list. The
/// model walk beside it (`every_operation_declaring_a_constrained_list_is_stated`) pins the
/// served OPERATIONS and not these shapes, so a fourth nesting structure needs a row there as
/// well as a line here.
const SHAPES_NESTING_A_CONSTRAINED_LIST: &[&Schema] = &[
    crate::ops::types::GENERAL_LABELS_SETTINGS_SCHEMA,
    crate::ops::types::HUMAN_LOOP_DATA_ATTRIBUTES_SCHEMA,
    crate::ops::types::PROTECTIVE_EQUIPMENT_SUMMARIZATION_ATTRIBUTES_SCHEMA,
];

/// The shapes an element set is looked up in while stating one operation's refusal: that
/// operation's own input shape, when it is known, and the shapes this model nests a
/// constrained list member inside.
///
/// The input shape is what resolves a member NAME two operations declare over different
/// element shapes (`features` is a `DetectLabelsFeatureName` list on one operation and a
/// `LabelDetectionFeatureName` list on another), since a violation does not say which
/// operation it came from. `None` is the request-less path, which has no operation to name: a
/// top-level list member then keeps the framework's own clause, which costs nothing, because
/// every operation whose input declares such a list is served through the wrapper that DOES
/// know it.
fn declaring_shapes(input_schema: Option<&'static Schema>) -> Vec<&'static Schema> {
    input_schema
        .into_iter()
        .chain(SHAPES_NESTING_A_CONSTRAINED_LIST.iter().copied())
        .collect()
}

/// The requirement a clause stated at `collection` nests: the element shape's whole declared
/// constraint set, with each `@pattern` in it quoted as this service publishes one.
///
/// The set itself is the shared reading of this model's own schemas
/// ([`element_constraint_set`]) — constraint for constraint — so it carries the constraints a
/// value SATISFIED as well as the one it broke, which no violation can. `None` where no
/// handed-over shape declares an element constraint set for that member, which leaves the
/// clause the framework's own.
fn element_set(shapes: &[&'static Schema], collection: &str) -> Option<String> {
    // The member the model constrained is the path's last segment, declared by the shape that
    // nests it.
    let member = collection.split('.').next_back()?;
    let declared = element_constraint_set(shapes, member)?;
    let requirements: Vec<String> = declared
        .into_iter()
        .map(|kind| match kind {
            // The CHECK used the model's pattern as written; only the rendering of the
            // expression is this service's.
            ViolationKind::Pattern(pattern) => {
                requirement(ViolationKind::Pattern(stated_expression(&pattern)))
            }
            other => requirement(other),
        })
        .collect();
    Some(element_set_requirement(&requirements))
}

/// `violation` with the value half of a clause about a COLLECTION member restored to the
/// collection that member held, where the framework's walk stored its own size summary of one.
///
/// `quoted` holds the collections the request carried, keyed by the member path the walk
/// reports each at; both restorings are the tree's shared ones, which own every bound on what
/// one clause may quote and leave the summary in place where the request's own collection
/// cannot be rendered in full. A collection the request carried NO element in has no element
/// to render and is determined completely by the summary, so it is restored without the
/// request at all — which is what the request-less path states.
fn quoting_the_collection(violation: Violation, quoted: &HashMap<String, String>) -> Violation {
    let restored = match quoted.get(&violation.path) {
        Some(rendered) => {
            quoting_the_submitted_collection(violation, SubmittedEcho::Rendered(rendered.clone()))
        }
        None => violation,
    };
    quoting_an_empty_submitted_collection(restored)
}

/// The refusal this service states for `violations`.
///
/// `quoted` answers the value a clause about a COLLECTION member quotes — the collection the
/// request sent, keyed by the member path the walk reports it at — and is EMPTY on the path
/// that has no request in hand, where such a clause states no value at all rather than one
/// rebuilt from the violations: the subject is the value the member held, which only the
/// request carries. `input_schema` is the operation's own input shape where it is known
/// ([`declaring_shapes`]).
pub(super) fn stated(
    violations: &[Violation],
    quoted: &HashMap<String, String>,
    input_schema: Option<&'static Schema>,
) -> Option<Refused> {
    // A FLOATING-POINT member's submitted value is quoted the way this service writes one, and
    // a COLLECTION member's clause states the collection it held, before any clause is
    // rendered.
    let restated: Vec<Violation> = violations
        .iter()
        .map(super::in_float_value_rendering)
        .map(|violation| quoting_the_collection(violation, quoted))
        .collect();
    // The members whose clause states NO value: the ones whose violation is about the
    // `@length` of a BLOB ([`super::withholds_blob_value`], which reads the violation rather
    // than naming a member). The decision is taken here and handed on as the set of paths it
    // picked out, because the grouped renderer asks it by member path.
    let withheld: HashSet<String> = restated
        .iter()
        .filter(|violation| super::withholds_blob_value(violation))
        .map(|violation| violation.path.clone())
        .collect();
    let shapes = declaring_shapes(input_schema);
    aws_validation_refusal_over_elements_stating_quoting_withholding(
        &Refusal::Invalid(restated),
        stated_expression,
        |collection| quoted.get(collection).cloned(),
        |path| withheld.contains(path),
        |collection| element_set(&shapes, collection),
    )
}

/// The refusal this service states for `req` under the operation `O`, and the violations it is
/// about — or `None`, which hands `req` to the operation behind this layer: either it breaks no
/// modelled constraint at all, or no clause could be stated for the ones it breaks, and the
/// generated sequence then runs the SAME framework walk and refuses it through
/// `Service::override_refusal`. So falling through can never serve a request the framework's
/// own validation refuses.
///
/// The violations come from the tree's shared collecting walk — the protocol's own
/// deserializer and the framework's own `constraints::validate` over the built input — so this
/// cannot refuse a request the framework's own walk would accept, nor accept one it would
/// refuse. ONE read of the request yields both halves a clause about a collection needs, and
/// every bound on what one clause may quote is that module's: the collection a clause about a
/// list's own `@length` quotes comes from that violation's own echo, and the one a clause
/// stated at a list MEMBER for a constraint its elements broke comes from the lists collected
/// beside them, since no violation on an element carries the list it belonged to.
pub(super) fn stated_from_request<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let (refusing, lists) =
        ::service_common::validation::refusing_violations_with_mapped_echoes::<O>(protocol, req);
    if refusing.is_empty() {
        return None;
    }
    let mut quoted = lists;
    for (violation, echo) in &refusing {
        // Only a clause the walk wrote from its own SIZE SUMMARY of a collection has a
        // collection to restore; a violation about a caller's own scalar keeps the value the
        // framework stored for it.
        if let (SubmittedEcho::Rendered(rendered), Some(_)) =
            (echo, submitted_collection(violation))
        {
            quoted.insert(violation.path.clone(), rendered.clone());
        }
    }
    let violations: Vec<Violation> = refusing
        .into_iter()
        .map(|(violation, _)| violation)
        .collect();
    let refused = stated(&violations, &quoted, Some(O::INPUT_SCHEMA))?;
    Some((violations, refused))
}
