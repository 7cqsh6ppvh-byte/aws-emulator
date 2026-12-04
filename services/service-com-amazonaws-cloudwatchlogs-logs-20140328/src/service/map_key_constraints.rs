// SPDX-License-Identifier: CC0-1.0

//! The constraints the KEYS of a map member are held to: the one constrained leaf no walk ahead
//! of a handler judges.
//!
//! The validating walk reads a map's KEY as the path SEGMENT of the entry it descended into —
//! the position it reports that entry's value at — rather than as a value of the key shape, so a
//! key outside that shape's `@length` or `@pattern` reaches the handler unreported
//! (`aws_smithy_schema_server::constraints`, and codegen captures a map member's VALUE
//! constraints only). The operation carrying the map therefore applies the key shape's own
//! constraints, which is what this table is.
//!
//! It is the KEY counterpart of [`super::element_constraint_clauses`]: this half owns WHICH
//! constraints a map's keys are held to and which keys they admit, and
//! [`super::element_constraints::outside_map_key_constraints`] owns how the refusal is WORDED —
//! once at the map member, carrying the key shape's whole set, the same way a clause about a
//! map's VALUES is stated. So the set a clause lists and the set the service admits cannot
//! drift apart.

/// The constraints the keys of ONE map member are held to.
pub(super) struct MapKeyConstraints {
    /// The member the set belongs to, by the name the shape that declares it names it — so the
    /// entry holds wherever that member is carried, on an input and nested inside a structure
    /// the request carried alike.
    pub(super) member: &'static str,
    /// The `@length` bounds every key is held to.
    pub(super) min_length: i64,
    pub(super) max_length: i64,
    /// The expression every key has to satisfy, where the key shape declares one, stated as
    /// this service renders a shape's expression (`super::requirement`).
    pub(super) pattern: Option<&'static str>,
}

/// Every map member of this model whose key shape declares a constraint.
///
/// Source: the model. `Dimensions`, the map a metric transformation's `dimensions` targets,
/// keys it with `DimensionsKey` (`@length` 0..255); `Tags`, the map every operation that writes
/// a resource's tags carries — and the one a scheduled query's lookup-table destination nests —
/// keys it with `TagKey` (`@length` 1..128, `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$`).
pub(super) const MAP_KEY_CONSTRAINTS: &[MapKeyConstraints] = &[
    MapKeyConstraints {
        member: "dimensions",
        min_length: 0,
        max_length: 255,
        pattern: None,
    },
    MapKeyConstraints {
        member: "tags",
        min_length: 1,
        max_length: 128,
        pattern: Some(r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$"),
    },
];

/// The constraints the keys of the map member DECLARED as `member` are held to, or `None` for a
/// map member whose keys this model constrains in no way.
pub(super) fn constraints_of(member: &str) -> Option<&'static MapKeyConstraints> {
    MAP_KEY_CONSTRAINTS
        .iter()
        .find(|constraints| constraints.member == member)
}

/// Each expression in [`MAP_KEY_CONSTRAINTS`] compiled ONCE, in that table's own order, so
/// judging a map's keys costs a match per key rather than a compile. `None` for an entry that
/// declares no expression, and for one whose expression does not compile — a key that cannot be
/// judged is admitted rather than refused on a reading of its own. Nothing of the request is
/// ever compiled, and the `regex` crate matches in time linear in the key.
static MAP_KEY_MATCHERS: ::std::sync::LazyLock<Vec<Option<::regex::Regex>>> =
    ::std::sync::LazyLock::new(|| {
        MAP_KEY_CONSTRAINTS
            .iter()
            .map(|constraints| {
                constraints
                    .pattern
                    .and_then(|pattern| ::regex::Regex::new(pattern).ok())
            })
            .collect()
    });

/// Whether `constraints` admit `key`.
///
/// The bounds are asked before the expression, so a key past the maximum never reaches the
/// matcher.
pub(super) fn admits(constraints: &MapKeyConstraints, key: &str) -> bool {
    let characters = i64::try_from(key.chars().count()).unwrap_or(i64::MAX);
    if characters < constraints.min_length || characters > constraints.max_length {
        return false;
    }
    let matcher = MAP_KEY_CONSTRAINTS
        .iter()
        .position(|held| held.member == constraints.member)
        .and_then(|at| MAP_KEY_MATCHERS.get(at))
        .and_then(Option::as_ref);
    matcher.is_none_or(|compiled| compiled.is_match(key))
}
