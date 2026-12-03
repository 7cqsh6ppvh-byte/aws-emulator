// SPDX-License-Identifier: CC0-1.0

//! The modelled FORM of the `ChecksumAlgorithm` header member, stated once for every
//! operation that carries it.
//!
//! `PutSnapshotBlock` and `CompleteSnapshot` both bind this member to
//! `x-amz-Checksum-Algorithm` and both take it off the request boundary
//! (`skip_validation`), and taking it off the boundary takes its modelled constraint traits
//! off the generated member schema with it, so there is none left at the boundary to read
//! them from. So the traits are restated here, once, and each of those operations writes
//! them into its own constraint walk — the same walk, the same clause and the same ceiling
//! on how much of a rejected value is echoed that every other member it judges gets.
//!
//! One module for the member rather than one per operation: both bind the SAME target
//! shape, so the form and the clause it produces are the same, and a second copy could only
//! drift from the first. What the two operations do with a value that FITS that form
//! differs, and is an opt-in here rather than a second schema in each of them:
//! `PutSnapshotBlock` answers an algorithm it does not support with its own sentence, so it
//! judges the form alone, and `CompleteSnapshot` refuses a value outside the set its enum
//! declares by that modelled constraint, so it takes the schema that carries the value set
//! too.

use std::sync::LazyLock;

use ::aws_smithy_schema::{Schema, ShapeId, ShapeType, TraitMap};
use ::aws_smithy_schema_server::constraints::{EnumTrait, LengthTrait, PatternTrait};

use crate::ops::types::CHECKSUM_ALGORITHM_VALUES;

/// The modelled `@length` of `com.amazonaws.ebs#ChecksumAlgorithm`
/// (`smithy_query(query="shape",shape="com.amazonaws.ebs#ChecksumAlgorithm")` reports
/// `@length` 0..32), which every member targeting that shape carries.
pub const CHECKSUM_ALGORITHM_LENGTH: (i64, i64) = (0, 32);

/// The modelled `@pattern` of `com.amazonaws.ebs#ChecksumAlgorithm`
/// (`^[A-Za-z0-9]+$`, from the same shape).
pub const CHECKSUM_ALGORITHM_PATTERN: &str = "^[A-Za-z0-9]+$";

/// The FORM the model declares for `ChecksumAlgorithm`, restated because `skip_validation`
/// takes it off the generated member schemas of both operations that carry the member. The
/// value set its enum declares is not part of it: the operation that refuses an out-of-set
/// value by that modelled constraint adds the clause to its own walk.
static CHECKSUM_ALGORITHM_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(PatternTrait::new(CHECKSUM_ALGORITHM_PATTERN)));
    traits.insert(Box::new(LengthTrait::new(
        Some(CHECKSUM_ALGORITHM_LENGTH.0),
        Some(CHECKSUM_ALGORITHM_LENGTH.1),
    )));
    traits
});

/// `ChecksumAlgorithm` as a MEMBER schema carrying [`CHECKSUM_ALGORITHM_TRAITS`], so the
/// check is the framework's walk rather than a handler's own: the violation it reports —
/// its kind, its lower-camelled path (`checksumAlgorithm`) and its ceiling on how much of
/// the rejected value is echoed — is the framework's too, exactly as for the sibling
/// members each operation judges beside this one.
///
/// Written into the operation's own walk rather than validated here on its own, so a
/// request breaking several of an operation's constraints at once is reported in ONE
/// envelope, as the boundary would have reported it.
///
/// The shape id is the TARGET shape's rather than one input shape's member id (the sibling
/// schemas, each used by a single operation, name theirs): two input shapes bind this
/// member, so neither member id would be true of both. Nothing reads it — the path a clause
/// states comes from the member name below — so what it names is the shape whose
/// constraints these are.
pub static CHECKSUM_ALGORITHM_SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    member_schema(&CHECKSUM_ALGORITHM_TRAITS)
});

/// The FORM above PLUS the value set the modelled `ChecksumAlgorithm` enum declares, read
/// from the generated set rather than spelled again here.
static CHECKSUM_ALGORITHM_VALUE_SET_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(PatternTrait::new(CHECKSUM_ALGORITHM_PATTERN)));
    traits.insert(Box::new(LengthTrait::new(
        Some(CHECKSUM_ALGORITHM_LENGTH.0),
        Some(CHECKSUM_ALGORITHM_LENGTH.1),
    )));
    traits.insert(Box::new(EnumTrait::new(CHECKSUM_ALGORITHM_VALUES)));
    traits
});

/// `ChecksumAlgorithm` as a MEMBER schema carrying its form AND its enum value set: the
/// schema for the operation whose refusal of a value outside that set IS the modelled
/// constraint, so the clause naming the admitted set comes from the framework's walk beside
/// the form clauses rather than from a sentence the handler words.
///
/// The opt-in half of the one member declaration: the operation that answers an unsupported
/// algorithm with its own sentence judges the form alone
/// ([`CHECKSUM_ALGORITHM_SCHEMA`]), and neither operation restates a constraint.
pub static CHECKSUM_ALGORITHM_WITH_VALUE_SET_SCHEMA: LazyLock<Schema> =
    LazyLock::new(|| member_schema(&CHECKSUM_ALGORITHM_VALUE_SET_TRAITS));

/// The member schema both of the above are, carrying `traits`.
fn member_schema(traits: &'static LazyLock<TraitMap>) -> Schema {
    Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.ebs#ChecksumAlgorithm",
            "com.amazonaws.ebs",
            "ChecksumAlgorithm",
        ),
        ShapeType::String,
        "ChecksumAlgorithm",
        0,
    )
    .with_traits(traits)
}
