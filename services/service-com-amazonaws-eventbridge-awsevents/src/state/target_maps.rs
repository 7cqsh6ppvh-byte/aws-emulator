// SPDX-License-Identifier: CC0-1.0

//! The MAPS a rule's TARGET can carry, and what each one's KEYS and VALUES have to satisfy.
//!
//! RULE: a constraint a map's KEY shape declares is enforced where the map is WRITTEN — no
//! walk ahead of a handler reports one, because that walk treats a map's key as a path
//! segment rather than as a constrained leaf — and both halves of such a map's refusal are
//! reported at the MAP MEMBER, quoting the map the request carried and listing the whole
//! declared set of the shape whose constraint was broken: the key shape's inside
//! `Map keys must satisfy constraint: [ … ]`, the value shape's inside
//! `Map value must satisfy constraint: [ … ]`. So one offending map is ONE validation error
//! about one member, however many of its entries, or of one key's constraints, were broken.
//!
//! This module is the reference data both halves read, so neither can be about a different
//! set of maps from the other: the member path a clause is stated at, the shapes the VALUE
//! set is read off the model with, the KEY shape's own declared constraints, and the map a
//! target holds at that member. The wording of a grouped VALUE clause is the refusal layer's
//! (the `collection_element_refusals` module beside this service's other refusal wording),
//! which reaches the table through [`map_of_entry`] and [`value_constraints`]; the KEY half is
//! worded here, because it is refused by the handler that writes the map.
//!
//! Only `Target` declares a map on this service's input surface, and it declares three
//! (`smithy_query(query="shape", shape="Target,InputTransformer,HttpParameters")`), so
//! `PutTargets` is the one operation these rules are read in.

use ::aws_smithy_schema::Schema;
use ::smithy_server_runtime::ViolationKind;
use ::std::collections::HashMap;

use crate::ops::types::Target;

/// One MAP member a `Target` can carry.
pub struct TargetMap {
    /// The member path a clause about this map is stated at, BELOW the target that carries
    /// it: the whole path is `targets.<1-based position>.member.` followed by this, which is
    /// the spelling the framework's constraint walk reports a member of a list element at
    /// (`aws_smithy_schema_server::constraints::path`).
    pub below_target: &'static str,
    /// The member's OWN name, as a violation path spells it (lowerCamel) — the last segment
    /// of [`Self::below_target`], and the name the VALUE constraint set is looked up under.
    pub member: &'static str,
    /// The shapes this member is looked up in to read its VALUE shape's declared constraints.
    /// A member schema carries its own traits and not the members of the shape it targets, so
    /// the structure that DECLARES the map is handed over itself.
    pub declared_in: &'static [&'static Schema],
    /// The KEY shape's `@length` bounds, as the model declares them.
    pub key_length: (i64, i64),
    /// The KEY shape's `@pattern`, as the model writes it.
    pub key_pattern: &'static str,
    /// The map this target holds at that member, or `None` for a target carrying none.
    pub held: fn(&Target) -> Option<&HashMap<String, String>>,
}

/// Every MAP member of this service's input surface, with the constraints its keys declare.
///
/// Source: `smithy_query(query="shape", shape="TransformerPaths,HeaderParametersMap,\
/// QueryStringParametersMap")` — `TransformerPaths` keys target `InputTransformerPathKey`
/// (`@length 1..256`, `@pattern ^[A-Za-z0-9\_\-]+$`), `HeaderParametersMap` keys target
/// `HeaderKey` (`@length 0..512`, `@pattern ^[!#$%&'*+-.^_`|~0-9a-zA-Z]+$`) and
/// `QueryStringParametersMap` keys target `QueryStringKey` (`@length 0..512`,
/// `@pattern ^[^\x00-\x1F\x7F]+$`). The VALUE sets are NOT stated here: codegen attaches a
/// collection member's element constraints to the member's own schema, so they are read off
/// the model itself ([`value_constraints`]).
pub const TARGET_MAPS: [TargetMap; 3] = [
    TargetMap {
        below_target: "inputTransformer.inputPathsMap",
        member: "inputPathsMap",
        declared_in: &[crate::ops::types::INPUT_TRANSFORMER_SCHEMA],
        key_length: (1, 256),
        key_pattern: r"^[A-Za-z0-9\_\-]+$",
        held: |target| {
            target
                .input_transformer
                .as_ref()
                .and_then(|transformer| transformer.input_paths_map.as_ref())
        },
    },
    TargetMap {
        below_target: "httpParameters.headerParameters",
        member: "headerParameters",
        declared_in: &[crate::ops::types::HTTP_PARAMETERS_SCHEMA],
        key_length: (0, 512),
        key_pattern: r"^[!#$%&'*+-.^_`|~0-9a-zA-Z]+$",
        held: |target| {
            target
                .http_parameters
                .as_ref()
                .and_then(|parameters| parameters.header_parameters.as_ref())
        },
    },
    TargetMap {
        below_target: "httpParameters.queryStringParameters",
        member: "queryStringParameters",
        declared_in: &[crate::ops::types::HTTP_PARAMETERS_SCHEMA],
        key_length: (0, 512),
        key_pattern: r"^[^\x00-\x1F\x7F]+$",
        held: |target| {
            target
                .http_parameters
                .as_ref()
                .and_then(|parameters| parameters.query_string_parameters.as_ref())
        },
    },
];

/// The step the framework's constraint walk names a collection's CHILD by, which a report
/// about a member INSIDE a map's entry carries and one about the entry's own value does not
/// (`aws_smithy_schema_server::constraints::path`).
const ENTRY_MEMBER_STEP: &str = ".member.";

/// The MAP MEMBER a violation reported at `path` is about an ENTRY of, or `None` for every
/// other path.
///
/// The framework reports a constraint a map's VALUE shape declares at `<map member>.<key>`,
/// where the key is the caller's own text and may itself carry a `.`, so the member is
/// matched as the head of the path up to its own name rather than by splitting at the last
/// one: a key that reads like a member name stays with the member it came from. The head has
/// to end in the whole path the map sits at ([`TargetMap::below_target`]), so a member of
/// another shape that happens to share a name is not matched, and the remainder has to be a
/// key and nothing deeper — a report about a member INSIDE an entry is about that member.
#[must_use]
pub fn map_of_entry(path: &str) -> Option<&str> {
    TARGET_MAPS.iter().find_map(|map| {
        let at = path.find(&format!(".{}.", map.member))?;
        let boundary = at + 1 + map.member.len();
        let held = path.get(..boundary)?;
        let entry = path.get(boundary + 1..)?;
        (held.ends_with(map.below_target)
            && !entry.is_empty()
            && !entry.contains(ENTRY_MEMBER_STEP))
        .then_some(held)
    })
}

/// The constraints the VALUE shape of the map at `map_path` declares, in the order a clause
/// states them, or `None` when `map_path` names no map of this service's input surface.
///
/// Read off the MODEL, through the one reading of an element constraint set this tree has
/// (`service_common::validation_message::element_constraint_set`), which is the same door a
/// clause about a LIST's elements goes through: codegen attaches a collection member's
/// element constraints to that member's own schema, and for a map those are the value
/// shape's.
#[must_use]
pub fn value_constraints(map_path: &str) -> Option<Vec<ViolationKind>> {
    let map = TARGET_MAPS
        .iter()
        .find(|map| map_path.ends_with(map.below_target))?;
    ::service_common::validation_message::element_constraint_set(map.declared_in, map.member)
}

/// Whether a constraint reported at `path` is one this API judges only AFTER the parameter
/// BLOCK the member belongs to is one the target can use, rather than ahead of it.
///
/// RULE: a target's own members are judged before the block each belongs to — a member
/// outside a modelled bound, a map's KEYS and the values of a query string alike — and the
/// VALUE of a HEADER parameter is judged after it: a target carrying `HttpParameters` it can
/// have no use for is refused for the BLOCK even when a header value inside it is past the
/// length its own shape declares, while the same target with an over-long query-string value
/// is refused for the value. The two are ordered here, beside the maps themselves, so the one
/// place that knows which member a reported path belongs to ([`map_of_entry`]) is the one
/// place that answers it.
///
/// Nothing about the CHECK changes: a header value is held to every constraint its shape
/// declares, by the same walk, for every target that can use the block it sits in. Only WHICH
/// refusal a request earns when both are owed is decided here
/// (`crate::service`'s parameter-block gate asks it; the handler never sees such a request,
/// since the walk refuses it first).
#[must_use]
pub fn judged_after_the_parameter_block(path: &str) -> bool {
    map_of_entry(path).is_some_and(|map| map.ends_with(HEADER_PARAMETERS_MEMBER))
}

/// The member the headers a target sends sit at, as a violation path spells it — the one map
/// whose VALUES are judged after the block they belong to
/// ([`judged_after_the_parameter_block`]).
const HEADER_PARAMETERS_MEMBER: &str = "httpParameters.headerParameters";

/// Why one map of the target at `index` of the request holds a KEY its own key shape does not
/// admit, or `None` when every key of every map it carries is admissible.
///
/// `index` is the target's 0-based position in the request's `Targets` list, which is what the
/// member path a clause is stated at reports as its 1-based one ([`member_path`]).
///
/// The keys are judged in a stable order — each map in the order this model declares them,
/// and within one map its keys sorted — because a map reaches a handler unordered and a
/// refusal has to name the same member for the same request every time.
///
/// The clause is the shared one for this class
/// (`service_common::validation_message::map_key_requirements_refusal`): the counted envelope
/// over one clause naming the MAP MEMBER, quoting the map the request carried and listing the
/// key shape's whole declared set. A map whose rendering is past the largest value one clause
/// quotes states no value at all, which is that clause's own valueless form.
#[must_use]
pub fn key_violation(index: usize, target: &Target) -> Option<String> {
    TARGET_MAPS.iter().find_map(|map| {
        let held = (map.held)(target)?;
        let mut keys: Vec<&String> = held.keys().collect();
        keys.sort();
        keys.into_iter()
            .find(|key| !admissible_key(map, key))
            .map(|_| key_refusal(index, map, held))
    })
}

/// Whether `key` is a key the shape of `map`'s keys admits: within its declared `@length`
/// bounds and matching its declared `@pattern`.
///
/// The expression is matched the way every request of this tree is held to a `@pattern`
/// (`service_common::unapplied_patterns::modelled_pattern_admits`), so a key is judged by the
/// same engine the boundary validator would have judged it with had it reached keys at all.
fn admissible_key(map: &TargetMap, key: &str) -> bool {
    let length = i64::try_from(key.chars().count()).unwrap_or(i64::MAX);
    let (least, most) = map.key_length;
    length >= least
        && length <= most
        && ::service_common::unapplied_patterns::modelled_pattern_admits(map.key_pattern, key)
}

/// The refusal a map holding an inadmissible key earns: the clause stated at that map's
/// member of the target at `index`, quoting `held` and listing the key shape's whole declared
/// set.
fn key_refusal(index: usize, map: &TargetMap, held: &HashMap<String, String>) -> String {
    let entries: Vec<(&str, String)> = held
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    let quoted = ::service_common::validation::rendered_map_in_key_order(&entries);
    ::service_common::validation_message::map_key_requirements_refusal(
        &member_path(index, map),
        quoted.as_deref(),
        &key_requirements(map),
    )
}

/// The requirement sentences the key shape of `map` declares, in the order a clause states
/// them: the bounds on its length and then the expression it has to match.
///
/// Each sentence is the framework's own
/// (`service_common::validation_message::requirement`), with the `@pattern` rendered as this
/// service PUBLISHES the expression for the member's shape
/// ([`crate::state::pattern_requirement`]) — so a requirement inside a grouped clause reads
/// exactly like the same requirement on a member the walk reported.
fn key_requirements(map: &TargetMap) -> Vec<String> {
    use ::service_common::validation_message::requirement;

    let (least, most) = map.key_length;
    vec![
        requirement(ViolationKind::MaxLength(most)),
        requirement(ViolationKind::MinLength(least)),
        crate::state::pattern_requirement(map.key_pattern),
    ]
}

/// The whole member path a clause about `map` is stated at, for the target at `index` of the
/// request: the `Targets` list member, that element's 1-based position and the collection
/// step, then the path the map sits at inside the target — spelled through the shared home for
/// that form (`service_common::validation::element_member_path`, which is where the 1-based
/// rule lives).
fn member_path(index: usize, map: &TargetMap) -> String {
    ::service_common::validation::element_member_path(TARGETS_MEMBER, index, map.below_target)
}

/// The member the targets of a `PutTargets` request sit at, as a violation path spells it.
const TARGETS_MEMBER: &str = "targets";
