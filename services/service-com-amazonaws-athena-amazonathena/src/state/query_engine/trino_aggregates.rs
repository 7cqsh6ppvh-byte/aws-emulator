// SPDX-License-Identifier: CC0-1.0

//! The AGGREGATES of Athena's own SQL library that the engine under [`super`] has no
//! implementation of.
//!
//! Athena's SQL is Trino's, so every aggregate of Trino's aggregate-functions chapter is one
//! an Athena query may fold a column with. The engine under [`super`] (SQLite) carries its
//! own, much smaller set, and resolves a call of a name it does not carry as no function at
//! all — so a statement AWS computes a value for was refused as naming a function that does
//! not exist.
//!
//! What this module does is give the engine those folds, in the half the readings beside it
//! are built from ([`super::exact_decimal`], [`super::typed_literals`]): each one is
//! registered as an aggregate of the engine, under the name Athena's own SQL calls it by, so
//! a statement that writes the call is PLANNED and RUN by the engine like any other
//! aggregate — nothing rewrites the submitted statement, and nothing matches on its text.
//! The value each one answers is computed over the values the run was stepped with, and the
//! type the column reports is the signature Athena gives the call
//! ([`super::projection`]).
//!
//! The folds are EXACT: `approx_distinct` counts the distinct values it was given and
//! `approx_percentile` answers one of the values it was given, rather than estimating either
//! through a sketch. An exact answer is within every bound Trino documents for the
//! approximate one, and the values a fold holds are bounded ([`MAX_HELD_VALUES`]) so one
//! statement cannot make this process keep more than a read of one table could.

use ::rusqlite::functions::{Aggregate, Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::std::collections::HashSet;

/// How many values ONE fold may hold while it runs: the distinct values
/// `approx_distinct` has seen, and the values `approx_percentile` ranks.
///
/// The EMULATOR's own bound, with no AWS counterpart (Trino's own sketches hold a fixed
/// amount whatever the input): without it, how many rows the caller put under a table's
/// location would decide how much one aggregate makes this process hold. Set to the rows one
/// query may materialise from the catalog ([`super::MAX_MATERIALISED_ROWS`]), so a fold over
/// every row of the largest table a query may read still completes, and a statement that
/// generates more rows than that is stopped rather than growing without limit.
const MAX_HELD_VALUES: usize = super::MAX_MATERIALISED_ROWS;

/// `approx_distinct(x)`: "Returns the approximate number of distinct input values."
pub(super) const APPROX_DISTINCT: &str = "approx_distinct";

/// `approx_percentile(x, percentage)`: "Returns the approximate percentile for all input
/// values of x at the given percentage."
pub(super) const APPROX_PERCENTILE: &str = "approx_percentile";

/// `count_if(x)`: "Returns the number of TRUE input values."
pub(super) const COUNT_IF: &str = "count_if";

/// `bool_and(x)`: "Returns TRUE if every input value is TRUE, otherwise FALSE."
pub(super) const BOOL_AND: &str = "bool_and";

/// `bool_or(x)`: "Returns TRUE if any input value is TRUE, otherwise FALSE."
pub(super) const BOOL_OR: &str = "bool_or";

/// `every(x)`: "This is an alias for `bool_and()`."
pub(super) const EVERY: &str = "every";

/// `max_by(x, y)`: "Returns the value of x associated with the maximum value of y over all
/// input values."
pub(super) const MAX_BY: &str = "max_by";

/// `min_by(x, y)`: "Returns the value of x associated with the minimum value of y over all
/// input values."
pub(super) const MIN_BY: &str = "min_by";

/// The percentage `approx_percentile` takes is a fraction of the values, so it names a
/// percentile only inside this range.
const PERCENTAGE_RANGE: std::ops::RangeInclusive<f64> = 0.0..=1.0;

/// Register every aggregate of this module on `connection`, so a statement that calls one is
/// planned and run by the engine like any other aggregate.
pub(super) fn register_trino_aggregates(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    // Deterministic is deliberately NOT declared: the engine reserves that flag for scalar
    // functions, and a fold answers over the rows it was stepped with.
    let flags = FunctionFlags::SQLITE_UTF8;
    connection.create_aggregate_function(APPROX_DISTINCT, 1, flags, DistinctValues)?;
    connection.create_aggregate_function(APPROX_PERCENTILE, 2, flags, RankedValues)?;
    connection.create_aggregate_function(COUNT_IF, 1, flags, TruthCount)?;
    for (named, fold) in [
        (BOOL_AND, TruthFold::All),
        (BOOL_OR, TruthFold::Any),
        (EVERY, TruthFold::All),
    ] {
        connection.create_aggregate_function(named, 1, flags, TruthValue(fold))?;
    }
    for (named, fold) in [(MAX_BY, Extreme::Greatest), (MIN_BY, Extreme::Least)] {
        connection.create_aggregate_function(named, 2, flags, ValueAtExtreme(fold))?;
    }
    Ok(())
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

/// What a fold reports when it was given more values than it may hold; see
/// [`MAX_HELD_VALUES`].
fn too_many_values(named: &str) -> ::rusqlite::Error {
    refused(format!(
        "{named} was given more than the {MAX_HELD_VALUES} values this emulator folds in one \
         aggregate"
    ))
}

/// One value as the KEY it counts as: a value is distinct from another exactly where the two
/// are different values of the engine's own value space, so the key carries the storage class
/// beside the bytes — `1` and `'1'` are two values, and so are `1` and `1.0`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Distinct {
    /// A whole number.
    Integer(i64),
    /// A binary double, keyed by its own bits so two values that are the same number key the
    /// same way.
    Real(u64),
    /// Character data.
    Text(Vec<u8>),
    /// Binary data.
    Blob(Vec<u8>),
}

impl Distinct {
    /// The key `value` counts as, or `None` for NULL — which is no input value of an
    /// aggregate at all.
    fn of(value: ValueRef<'_>) -> Option<Self> {
        match value {
            ValueRef::Null => None,
            ValueRef::Integer(number) => Some(Self::Integer(number)),
            ValueRef::Real(number) => Some(Self::Real(number.to_bits())),
            ValueRef::Text(bytes) => Some(Self::Text(bytes.to_vec())),
            ValueRef::Blob(bytes) => Some(Self::Blob(bytes.to_vec())),
        }
    }
}

/// `approx_distinct`: the distinct values it was stepped with.
struct DistinctValues;

impl Aggregate<HashSet<Distinct>, i64> for DistinctValues {
    fn init(&self, _: &mut Context<'_>) -> ::rusqlite::Result<HashSet<Distinct>> {
        Ok(HashSet::new())
    }

    /// One row's value: counted where it is a value at all, and a NULL contributes nothing —
    /// "this function provides an approximation of `count(DISTINCT x)`", which counts no
    /// NULL.
    fn step(
        &self,
        context: &mut Context<'_>,
        held: &mut HashSet<Distinct>,
    ) -> ::rusqlite::Result<()> {
        let Some(key) = Distinct::of(context.get_raw(0)) else {
            return Ok(());
        };
        if held.len() >= MAX_HELD_VALUES && !held.contains(&key) {
            return Err(too_many_values(APPROX_DISTINCT));
        }
        held.insert(key);
        Ok(())
    }

    /// How many distinct values there were. A fold over no rows at all answers ZERO, as
    /// every counting aggregate does.
    fn finalize(
        &self,
        _: &mut Context<'_>,
        held: Option<HashSet<Distinct>>,
    ) -> ::rusqlite::Result<i64> {
        let counted = held.map_or(0, |held| held.len());
        Ok(i64::try_from(counted).unwrap_or(i64::MAX))
    }
}

/// What `approx_percentile` has accumulated: the values it was given, and the percentage it
/// was called with.
#[derive(Debug, Clone, Default)]
struct Ranked {
    /// The values, in the order they arrived; ranked when the fold finishes.
    values: Vec<OrderedValue>,
    /// The percentage the call named, which every row of one group carries.
    percentage: f64,
}

/// `approx_percentile`: the value at a RANK among the values it was stepped with.
struct RankedValues;

impl Aggregate<Ranked, Value> for RankedValues {
    fn init(&self, _: &mut Context<'_>) -> ::rusqlite::Result<Ranked> {
        Ok(Ranked::default())
    }

    fn step(&self, context: &mut Context<'_>, held: &mut Ranked) -> ::rusqlite::Result<()> {
        let percentage = percentage_of(context, 1)?;
        held.percentage = percentage;
        let value = context.get_raw(0);
        // A NULL is no input value: the percentile is over the values x holds.
        if matches!(value, ValueRef::Null) {
            return Ok(());
        }
        if held.values.len() >= MAX_HELD_VALUES {
            return Err(too_many_values(APPROX_PERCENTILE));
        }
        held.values.push(OrderedValue::of(value));
        Ok(())
    }

    /// The value at the percentage the call named: the least value whose own rank reaches
    /// that fraction of the values, which is a value the input held rather than one computed
    /// between two of them. A fold over no value at all answers NULL, as every aggregate
    /// whose result is one of its inputs does.
    fn finalize(&self, _: &mut Context<'_>, held: Option<Ranked>) -> ::rusqlite::Result<Value> {
        let Some(mut held) = held else {
            return Ok(Value::Null);
        };
        if held.values.is_empty() {
            return Ok(Value::Null);
        }
        held.values.sort();
        let count = held.values.len();
        // The rank the percentage names, counted from one: the fraction of the values at or
        // below the answer. A percentage of zero names the least value, which is rank one.
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rank = ((held.percentage * count as f64).ceil() as usize).clamp(1, count);
        Ok(held
            .values
            .get(rank - 1)
            .map_or(Value::Null, |ranked| ranked.value()))
    }
}

/// The percentage a call names, read off the argument at `index` and refused where it names
/// no fraction of the values.
fn percentage_of(context: &Context<'_>, index: usize) -> ::rusqlite::Result<f64> {
    let percentage = match context.get_raw(index) {
        ValueRef::Integer(number) => {
            #[allow(clippy::cast_precision_loss)]
            {
                number as f64
            }
        }
        ValueRef::Real(number) => number,
        _ => f64::NAN,
    };
    if !PERCENTAGE_RANGE.contains(&percentage) {
        return Err(refused(format!(
            "{APPROX_PERCENTILE} takes a percentage between {} and {}",
            PERCENTAGE_RANGE.start(),
            PERCENTAGE_RANGE.end()
        )));
    }
    Ok(percentage)
}

/// One value, ordered the way the engine orders two values of its own value space: a number
/// before character data before binary data, and two values of one class by their own order.
///
/// The order is the engine's own ([the documented storage-class order]) rather than one
/// chosen here, so the greatest of a column's values is the same value `max(x)` answers.
///
/// [the documented storage-class order]: https://sqlite.org/datatype3.html
#[derive(Debug, Clone, PartialEq)]
enum OrderedValue {
    /// A whole number, which orders with the doubles.
    Integer(i64),
    /// A binary double.
    Real(f64),
    /// Character data.
    Text(Vec<u8>),
    /// Binary data.
    Blob(Vec<u8>),
}

impl OrderedValue {
    /// The reading of `value`; a NULL is carried as the empty binary value, and no caller
    /// here steps one in.
    fn of(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Integer(number) => Self::Integer(number),
            ValueRef::Real(number) => Self::Real(number),
            ValueRef::Text(bytes) => Self::Text(bytes.to_vec()),
            ValueRef::Null | ValueRef::Blob(..) => Self::Blob(match value {
                ValueRef::Blob(bytes) => bytes.to_vec(),
                _ => Vec::new(),
            }),
        }
    }

    /// This value as the engine holds it, so an aggregate answers the value it was given
    /// rather than a rendering of it.
    fn value(&self) -> Value {
        match self {
            Self::Integer(number) => Value::Integer(*number),
            Self::Real(number) => Value::Real(*number),
            Self::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
            Self::Blob(bytes) => Value::Blob(bytes.clone()),
        }
    }

    /// Which storage class this value belongs to, which is what orders two values of
    /// different classes.
    fn class(&self) -> u8 {
        match self {
            Self::Integer(..) | Self::Real(..) => 0,
            Self::Text(..) => 1,
            Self::Blob(..) => 2,
        }
    }

    /// This value as the number it is, for the two classes that order numerically.
    fn number(&self) -> f64 {
        match self {
            #[allow(clippy::cast_precision_loss)]
            Self::Integer(number) => *number as f64,
            Self::Real(number) => *number,
            Self::Text(..) | Self::Blob(..) => 0.0,
        }
    }
}

impl Eq for OrderedValue {}

impl Ord for OrderedValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match self.class().cmp(&other.class()) {
            Ordering::Equal => {}
            ordered => return ordered,
        }
        match (self, other) {
            (Self::Text(held), Self::Text(other)) | (Self::Blob(held), Self::Blob(other)) => {
                held.cmp(other)
            }
            // Two numbers compare as numbers, whichever of the two classes each is held in;
            // a value that is not a number at all never reaches here.
            _ => self
                .number()
                .partial_cmp(&other.number())
                .unwrap_or(Ordering::Equal),
        }
    }
}

impl PartialOrd for OrderedValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// `count_if`: how many of the values it was stepped with were TRUE.
struct TruthCount;

impl Aggregate<i64, i64> for TruthCount {
    fn init(&self, _: &mut Context<'_>) -> ::rusqlite::Result<i64> {
        Ok(0)
    }

    fn step(&self, context: &mut Context<'_>, counted: &mut i64) -> ::rusqlite::Result<()> {
        if truth_of(context.get_raw(0)) == Some(true) {
            *counted = counted.saturating_add(1);
        }
        Ok(())
    }

    /// A fold over no TRUE value, and one over no row at all, answer ZERO: "returns the
    /// number of TRUE input values", which is none.
    fn finalize(&self, _: &mut Context<'_>, counted: Option<i64>) -> ::rusqlite::Result<i64> {
        Ok(counted.unwrap_or(0))
    }
}

/// Which way a truth-valued fold folds its values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TruthFold {
    /// `bool_and`: TRUE where every value was TRUE.
    All,
    /// `bool_or`: TRUE where any value was TRUE.
    Any,
}

/// `bool_and`, `bool_or` and `every`: the truth value of the values they were stepped with.
struct TruthValue(TruthFold);

impl Aggregate<Option<bool>, Value> for TruthValue {
    fn init(&self, _: &mut Context<'_>) -> ::rusqlite::Result<Option<bool>> {
        Ok(None)
    }

    /// One row's value, folded in — a NULL contributes nothing, so a fold over nothing but
    /// NULLs holds no value at all.
    fn step(&self, context: &mut Context<'_>, held: &mut Option<bool>) -> ::rusqlite::Result<()> {
        let Some(truth) = truth_of(context.get_raw(0)) else {
            return Ok(());
        };
        *held = Some(match (*held, self.0) {
            (None, _) => truth,
            (Some(held), TruthFold::All) => held && truth,
            (Some(held), TruthFold::Any) => held || truth,
        });
        Ok(())
    }

    /// The truth value it folded, or NULL where no row carried one — these aggregates
    /// answer "NULL if all input values are null".
    fn finalize(
        &self,
        _: &mut Context<'_>,
        held: Option<Option<bool>>,
    ) -> ::rusqlite::Result<Value> {
        Ok(held
            .flatten()
            .map_or(Value::Null, |truth| Value::Integer(i64::from(truth))))
    }
}

/// The truth value of one stepped value, or `None` for NULL — which is no input value of
/// these folds.
///
/// The engine holds a boolean as the whole number it answers a comparison with, so a value is
/// TRUE exactly where the engine's own `WHERE` would keep the row: a number other than zero,
/// and nothing else.
fn truth_of(value: ValueRef<'_>) -> Option<bool> {
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(number != 0),
        ValueRef::Real(number) => Some(number != 0.0),
        ValueRef::Text(..) | ValueRef::Blob(..) => Some(false),
    }
}

/// Which end of the ordering a by-value fold answers at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extreme {
    /// `max_by`: the value at the greatest `y`.
    Greatest,
    /// `min_by`: the value at the least `y`.
    Least,
}

/// What a by-value fold holds: the `y` it has seen the extreme of, and the `x` that came
/// with it.
#[derive(Debug, Clone)]
struct AtExtreme {
    /// The extreme of `y` so far.
    key: OrderedValue,
    /// The `x` of the row that carried it.
    value: Value,
}

/// `max_by` and `min_by`: the value of `x` at the extreme of `y`.
struct ValueAtExtreme(Extreme);

impl Aggregate<Option<AtExtreme>, Value> for ValueAtExtreme {
    fn init(&self, _: &mut Context<'_>) -> ::rusqlite::Result<Option<AtExtreme>> {
        Ok(None)
    }

    /// One row, folded in: a row whose `y` is NULL carries no place in the ordering, so it is
    /// passed over — the fold is "over all input values" of `y`.
    fn step(
        &self,
        context: &mut Context<'_>,
        held: &mut Option<AtExtreme>,
    ) -> ::rusqlite::Result<()> {
        let key = context.get_raw(1);
        if matches!(key, ValueRef::Null) {
            return Ok(());
        }
        let key = OrderedValue::of(key);
        let takes = match held.as_ref() {
            None => true,
            Some(at) => match self.0 {
                Extreme::Greatest => key > at.key,
                Extreme::Least => key < at.key,
            },
        };
        if takes {
            *held = Some(AtExtreme {
                key,
                value: owned(context.get_raw(0)),
            });
        }
        Ok(())
    }

    /// The `x` of the extreme row, or NULL where no row carried a `y` at all.
    fn finalize(
        &self,
        _: &mut Context<'_>,
        held: Option<Option<AtExtreme>>,
    ) -> ::rusqlite::Result<Value> {
        Ok(held.flatten().map_or(Value::Null, |at| at.value))
    }
}

/// One stepped value as the engine's own owned value, so a fold can keep it past the row it
/// arrived on.
fn owned(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => Value::Integer(number),
        ValueRef::Real(number) => Value::Real(number),
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the value at a percentage is the least value whose own rank reaches that
    /// fraction of the values, so every answer is one of the values the fold was given.
    ///
    /// The rows span the published bounds of the percentage and the points between them, an
    /// even and an odd count of values, values arriving out of order, and one value on its
    /// own.
    #[test]
    fn the_percentile_is_the_value_at_the_rank_the_percentage_names() {
        // (the values, the percentage, the rank's own value)
        let cases: Vec<(Vec<i64>, f64, i64)> = vec![
            (vec![1, 2, 3, 4], 0.0, 1),
            (vec![1, 2, 3, 4], 0.25, 1),
            (vec![1, 2, 3, 4], 0.5, 2),
            (vec![1, 2, 3, 4], 0.75, 3),
            (vec![1, 2, 3, 4], 1.0, 4),
            (vec![1, 2, 3, 4, 5], 0.5, 3),
            (vec![5, 1, 4, 2, 3], 0.5, 3),
            (vec![7], 0.5, 7),
            (vec![10, 20], 0.1, 10),
        ];

        for (values, percentage, expected) in &cases {
            let mut ranked = Ranked {
                values: values.iter().map(|number| OrderedValue::Integer(*number)).collect(),
                percentage: *percentage,
            };
            ranked.values.sort();
            let count = ranked.values.len();
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let rank = ((percentage * count as f64).ceil() as usize).clamp(1, count);
            let actual = ranked.values.get(rank - 1).cloned();
            assert_eq!(
                actual,
                Some(OrderedValue::Integer(*expected)),
                "case ({values:?}, {percentage}): expected {expected}, got {actual:?}"
            );
        }
    }

    /// RULE: two values are ordered by their storage class first and by their own order
    /// inside it, which is the order the engine itself puts two values in.
    #[test]
    fn values_order_by_their_class_and_then_by_themselves() {
        let ordered = vec![
            OrderedValue::Real(-1.5),
            OrderedValue::Integer(0),
            OrderedValue::Integer(2),
            OrderedValue::Real(2.5),
            OrderedValue::Text(b"alpha".to_vec()),
            OrderedValue::Text(b"beta".to_vec()),
            OrderedValue::Blob(vec![0]),
        ];
        let mut shuffled = vec![
            OrderedValue::Text(b"beta".to_vec()),
            OrderedValue::Integer(2),
            OrderedValue::Blob(vec![0]),
            OrderedValue::Real(-1.5),
            OrderedValue::Text(b"alpha".to_vec()),
            OrderedValue::Real(2.5),
            OrderedValue::Integer(0),
        ];
        shuffled.sort();
        assert_eq!(
            shuffled, ordered,
            "case the whole order: expected {ordered:?}, got {shuffled:?}"
        );
    }

    /// RULE: a value is TRUE to these folds exactly where the engine's own predicate keeps
    /// the row, and a NULL is no input value at all.
    #[test]
    fn a_stepped_value_is_true_where_the_engine_would_keep_the_row() {
        // (case, the value, its truth)
        let cases: Vec<(&str, ValueRef<'_>, Option<bool>)> = vec![
            ("a null", ValueRef::Null, None),
            ("the engine's own true", ValueRef::Integer(1), Some(true)),
            ("the engine's own false", ValueRef::Integer(0), Some(false)),
            ("a whole number", ValueRef::Integer(-3), Some(true)),
            ("a double", ValueRef::Real(0.5), Some(true)),
            ("a zero double", ValueRef::Real(0.0), Some(false)),
            ("character data", ValueRef::Text(b"true"), Some(false)),
        ];

        for (case, value, expected) in &cases {
            let actual = truth_of(*value);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
