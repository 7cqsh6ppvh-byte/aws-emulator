// SPDX-License-Identifier: CC0-1.0

//! How ONE preview read of an entity's records is narrowed and ordered: the `FilterPredicate`
//! a `GetEntityRecords` carries ("a filter predicate that you can apply in the query request")
//! and the `OrderBy` that "orders the response preview data".
//!
//! A record of an entity is a JSON document whose members are the attributes the object
//! carries, each SELF-TYPED by what it holds ([`super::entity_records`]) — unlike a partition,
//! whose values are read against the type its table declares the key with
//! ([`super::partition_predicate`]). So a comparison here is made in the class the RECORD's
//! own value is of: text compares as text, a number as a number and a truth as a truth, and a
//! literal of another class compares with nothing, which is a record the filter does not
//! select. A member the record does not carry, and one holding the source's own null, is null
//! for the filter: it satisfies `IS NULL` and no comparison, exactly as a null does in a
//! `WHERE` clause.
//!
//! The predicate is PARSED as SQL by the parser this workspace already uses rather than
//! scanned for operators here, and the comparison of two values, the reading of a numeric
//! literal, the `LIKE` matcher and the reading of a field reference are the ones that same
//! partition filter makes ([`super::partition_predicate`]) — so this service reads ONE SQL
//! filter language, over the two kinds of row it filters. The comparisons it admits are the
//! ones a connector publishes per field (`Field$SupportedFilterOperators`, reported by
//! `DescribeEntity`): equality either way, the four orderings, a range and a substring test.
//!
//! Both values are read ONCE per request, before any record is: the filter and the ordering
//! are the REQUEST's own text, so reading them costs one parse however many records the
//! segment carries.

use std::cmp::Ordering;

use ::aws_smithy_types::{Document, Number};
use ::sqlparser::ast::{BinaryOperator, Expr, UnaryOperator, Value as SqlValue, ValueWithSpan};
use ::sqlparser::dialect::GenericDialect;
use ::sqlparser::parser::Parser;
use ::sqlparser::tokenizer::Token;

use super::messages;
use super::partition_predicate::{
    column_of, compare, like_matcher, read_number, Comparison, Scalar,
};

/// How deep a nesting of the filter this module reads and evaluates.
///
/// Counted on the TREE rather than on brackets — a chain of `AND`s nests the tree without
/// nesting a bracket — so it bounds the parser's own recursion, this module's reading of the
/// parsed tree and the walk of the condition it builds per record. The predicate is request
/// text (`FilterPredicate`, up to 100,000 characters), so the work one of them can buy is
/// bounded here rather than left to grow with the text.
const MAX_FILTER_DEPTH: usize = 32;

/// What separates the ordering keys of an `OrderBy` from each other: the comma SQL's own
/// `ORDER BY` clause separates its keys with.
const ORDERING_SEPARATOR: char = ',';

/// The direction keyword that orders a field ASCENDING, which is also the direction a key
/// naming none is ordered in, as SQL's own `ORDER BY` defaults.
const ASCENDING: &str = "ASC";

/// The direction keyword that orders a field DESCENDING.
const DESCENDING: &str = "DESC";

/// A `FilterPredicate` or an `OrderBy` that is none.
///
/// Both are faults of the REQUEST — a value the service could not read as what the member is —
/// so each is answered with the preview read's own `InvalidInputException`, and neither depends
/// on what the source holds. They are told apart because they are about different members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordQueryRefusal {
    /// The `FilterPredicate` is no filter over an entity's records: it does not parse as a
    /// `WHERE`-clause expression, it carries text beyond the expression, it nests deeper than
    /// [`MAX_FILTER_DEPTH`], or it is built from something other than a field compared against
    /// a literal.
    NotAFilter,
    /// The `OrderBy` is no ordering of the records: one of its keys names no field, or carries
    /// something other than a direction after it.
    NotAnOrdering,
}

impl RecordQueryRefusal {
    /// This refusal's wording, the one the read answers `InvalidInputException` with.
    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::NotAFilter => messages::INVALID_ENTITY_FILTER_PREDICATE.to_string(),
            Self::NotAnOrdering => messages::INVALID_ENTITY_ORDER_BY.to_string(),
        }
    }
}

/// One `FilterPredicate`, read into the condition it states and ready to be asked about any
/// record of the entity it was read for.
///
/// Holds no borrow of the source: a condition addresses a field by NAME, which is how a
/// record's members are addressed.
#[derive(Debug)]
pub struct EntityRecordFilter {
    condition: Condition,
}

impl EntityRecordFilter {
    /// Read `predicate` as a `WHERE`-clause expression over an entity's fields, or say it is
    /// none.
    ///
    /// Nothing about the entity is consulted: a record's members are the attributes the object
    /// itself carries, so which fields a filter may read is not a list this service holds — a
    /// field no record carries is null for every record, which is a filter that selects none
    /// of them rather than one that could not be read.
    pub fn parse(predicate: &str) -> Result<Self, RecordQueryRefusal> {
        let mut parser = Parser::new(&GenericDialect {})
            .with_recursion_limit(MAX_FILTER_DEPTH)
            .try_with_sql(predicate)
            .map_err(|_| RecordQueryRefusal::NotAFilter)?;
        let parsed = parser
            .parse_expr()
            .map_err(|_| RecordQueryRefusal::NotAFilter)?;
        // Everything the request sent has to BE the filter: text left over past the expression
        // is not a filter whose remainder can be dropped.
        if parser.peek_token().token != Token::EOF {
            return Err(RecordQueryRefusal::NotAFilter);
        }
        Ok(Self {
            condition: read_condition(&parsed, 0)?,
        })
    }

    /// Whether `record` is one this filter selects.
    #[must_use]
    pub fn selects(&self, record: &Document) -> bool {
        self.condition.holds(record)
    }
}

/// One `OrderBy`, read into the keys it orders the records by.
#[derive(Debug)]
pub struct EntityRecordOrdering {
    /// The keys, in the order they decide: the first that tells two records apart decides
    /// between them.
    keys: Vec<OrderingKey>,
}

impl EntityRecordOrdering {
    /// Read `order_by` as an ordering of the preview data, or say it is none.
    pub fn parse(order_by: &str) -> Result<Self, RecordQueryRefusal> {
        let mut keys = Vec::new();
        for term in order_by.split(ORDERING_SEPARATOR) {
            keys.push(OrderingKey::parse(term)?);
        }
        if keys.is_empty() {
            return Err(RecordQueryRefusal::NotAnOrdering);
        }
        Ok(Self { keys })
    }

    /// Order `records` by this ordering.
    ///
    /// STABLE: two records no key tells apart keep the order the source answered with, so an
    /// ordering decides only what it states. A record carrying no value for a key sorts after
    /// every record the key does order, whichever direction that key asks for: a null is no
    /// position in an ordering, so it cannot be ordered into one. Values of two CLASSES are
    /// grouped by class ([`class_rank`]), because a number and a word have no ordering between
    /// them and an ordering has to decide every pair the same way however the records reach it.
    pub fn order(&self, records: &mut [Document]) {
        records.sort_by(|left, right| self.between(left, right));
    }

    /// The ordering of two records this ordering decides.
    fn between(&self, left: &Document, right: &Document) -> Ordering {
        for key in &self.keys {
            let decided = key.between(left, right);
            if decided.is_ne() {
                return decided;
            }
        }
        Ordering::Equal
    }
}

/// ONE key of an ordering: the field it orders by and the direction it orders in.
#[derive(Debug)]
struct OrderingKey {
    /// The field, as the key names it.
    field: String,
    /// Whether the key orders DESCENDING, which is what [`DESCENDING`] after the field asks
    /// for.
    descending: bool,
}

impl OrderingKey {
    /// Read one key of an `OrderBy`, or say it is none.
    fn parse(term: &str) -> Result<Self, RecordQueryRefusal> {
        let term = term.trim();
        // A direction, where the key states one, is the last word of the key; everything ahead
        // of it is the field reference.
        let (reference, descending) = match term.rsplit_once(char::is_whitespace) {
            Some((ahead, last)) if last.eq_ignore_ascii_case(ASCENDING) => (ahead, false),
            Some((ahead, last)) if last.eq_ignore_ascii_case(DESCENDING) => (ahead, true),
            _ => (term, false),
        };
        Ok(Self {
            field: field_reference(reference).ok_or(RecordQueryRefusal::NotAnOrdering)?,
            descending,
        })
    }

    /// The ordering of two records this key decides, or [`Ordering::Equal`] when it decides
    /// nothing between them.
    fn between(&self, left: &Document, right: &Document) -> Ordering {
        let left = member(left, &self.field).and_then(comparable);
        let right = member(right, &self.field).and_then(comparable);
        match (left, right) {
            (Some(left), Some(right)) => {
                // The GROUP a value is ordered in is decided first, so two values of two
                // classes are ordered rather than reported as indistinguishable — which is
                // what keeps this a total order, as an ordering of records has to be.
                let by_class = class_rank(&left).cmp(&class_rank(&right));
                if by_class.is_ne() {
                    return by_class;
                }
                match compare_values(&left, &right) {
                    Some(ordering) if self.descending => ordering.reverse(),
                    Some(ordering) => ordering,
                    // Two values of one class this reading cannot order are left where they
                    // are, which no value a record of a source served here holds is.
                    None => Ordering::Equal,
                }
            }
            // A record the key orders comes before one it does not, whichever direction the
            // key asks for.
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }
}

/// Which GROUP of values one value is ordered in: the numbers, then text, then the instants a
/// typed comparison reads, then the truths — one fixed order, so an ordering decides every pair
/// of values the same way whatever classes the records carry.
fn class_rank(value: &Comparable) -> u8 {
    match value {
        Comparable::Ordered(Scalar::Integer(_) | Scalar::Real(_)) => 0,
        Comparable::Ordered(Scalar::Text(_)) => 1,
        Comparable::Ordered(Scalar::Temporal(_)) => 2,
        Comparable::Truth(_) => 3,
    }
}

/// The field a reference of an `OrderBy` key names, read by the SQL parser so a quoted name is
/// read as the name it quotes, exactly as a field reference of the filter is.
fn field_reference(reference: &str) -> Option<String> {
    let mut parser = Parser::new(&GenericDialect {})
        .with_recursion_limit(MAX_FILTER_DEPTH)
        .try_with_sql(reference)
        .ok()?;
    let parsed = parser.parse_expr().ok()?;
    if parser.peek_token().token != Token::EOF {
        return None;
    }
    column_of(&parsed)
}

/// One filter, as this module evaluates it against a record.
#[derive(Debug)]
enum Condition {
    And(Box<Condition>, Box<Condition>),
    Or(Box<Condition>, Box<Condition>),
    Not(Box<Condition>),
    /// A field compared against a literal.
    Compare {
        field: String,
        comparison: Comparison,
        value: Comparable,
    },
    /// `IN (..)`, and `NOT IN (..)` when `negated`.
    In {
        field: String,
        values: Vec<Comparable>,
        negated: bool,
    },
    /// `BETWEEN low AND high`, inclusive at both ends as SQL's own is.
    Between {
        field: String,
        low: Comparable,
        high: Comparable,
        negated: bool,
    },
    /// `LIKE`, as the matcher its pattern compiles to — which is the substring test a
    /// connector publishes for a text field.
    Like {
        field: String,
        matcher: ::regex::Regex,
        negated: bool,
    },
    /// `IS NULL`, and `IS NOT NULL` when `negated`.
    IsNull { field: String, negated: bool },
}

impl Condition {
    /// Whether this condition holds for `record`.
    fn holds(&self, record: &Document) -> bool {
        match self {
            Self::And(left, right) => left.holds(record) && right.holds(record),
            Self::Or(left, right) => left.holds(record) || right.holds(record),
            Self::Not(inner) => !inner.holds(record),
            Self::Compare {
                field,
                comparison,
                value,
            } => held(record, field)
                .and_then(|held| compare_values(&held, value))
                .is_some_and(|ordering| comparison.holds(ordering)),
            Self::In {
                field,
                values,
                negated,
            } => match held(record, field) {
                Some(held) => {
                    let found = values
                        .iter()
                        .any(|value| compare_values(&held, value) == Some(Ordering::Equal));
                    found != *negated
                }
                None => false,
            },
            Self::Between {
                field,
                low,
                high,
                negated,
            } => match held(record, field) {
                Some(held) => {
                    let inside = compare_values(&held, low).is_some_and(Ordering::is_ge)
                        && compare_values(&held, high).is_some_and(Ordering::is_le);
                    inside != *negated
                }
                None => false,
            },
            Self::Like {
                field,
                matcher,
                negated,
            } => match member(record, field).and_then(text_of) {
                Some(text) => matcher.is_match(text) != *negated,
                None => false,
            },
            Self::IsNull { field, negated } => carries_value(record, field) == *negated,
        }
    }
}

/// One value a comparison is made between: a value a record carries or a literal of the
/// expression, each in the class it is of.
#[derive(Debug, Clone, PartialEq)]
enum Comparable {
    /// Text or a number, which the partition filter's own scalar reading holds and compares
    /// ([`Scalar`]).
    Ordered(Scalar),
    /// A truth, which only another truth compares with.
    Truth(bool),
}

/// The ordering of two values, or `None` when they are of two classes and so are not
/// comparable at all.
fn compare_values(left: &Comparable, right: &Comparable) -> Option<Ordering> {
    match (left, right) {
        (Comparable::Ordered(left), Comparable::Ordered(right)) => compare(left, right),
        (Comparable::Truth(left), Comparable::Truth(right)) => Some(left.cmp(right)),
        _ => None,
    }
}

/// The member `field` of `record`, or `None` when the record carries no such member — which a
/// record of a schemaless source can be missing while another carries it.
///
/// Matched EXACTLY as the expression spells the field: a field is named as its source names
/// it, and a source that tells two attributes apart by case holds two fields.
fn member<'record>(record: &'record Document, field: &str) -> Option<&'record Document> {
    match record {
        Document::Object(members) => members.get(field),
        _ => None,
    }
}

/// Whether `record` carries a value for `field` at all: a member it does not hold and one
/// holding the source's own null are both null for a filter.
fn carries_value(record: &Document, field: &str) -> bool {
    matches!(member(record, field), Some(value) if !matches!(value, Document::Null))
}

/// The value the record holds for `field`, in the class it is of, or `None` when the record
/// carries no value for it or holds a value no comparison is made on (a null, and a collection
/// or a nested object, which are no scalars to compare).
fn held(record: &Document, field: &str) -> Option<Comparable> {
    member(record, field).and_then(comparable)
}

/// `value` in the class it is compared in, or `None` when it is no value a comparison is made
/// on.
fn comparable(value: &Document) -> Option<Comparable> {
    match value {
        Document::String(text) => Some(Comparable::Ordered(Scalar::Text(text.clone()))),
        Document::Number(number) => Some(Comparable::Ordered(number_scalar(number))),
        Document::Bool(truth) => Some(Comparable::Truth(*truth)),
        _ => None,
    }
}

/// The text `value` carries, for the operand a `LIKE` reads: a substring test is made on the
/// characters of a text value, so a value of another class carries none.
fn text_of(value: &Document) -> Option<&str> {
    match value {
        Document::String(text) => Some(text.as_str()),
        _ => None,
    }
}

/// One number of a record, in the class numbers are compared in: whole where the record holds
/// a whole number, so a number beyond the range a float holds exactly still compares exactly.
fn number_scalar(number: &Number) -> Scalar {
    match number {
        Number::PosInt(whole) => Scalar::Integer(i128::from(*whole)),
        Number::NegInt(whole) => Scalar::Integer(i128::from(*whole)),
        Number::Float(real) => Scalar::Real(*real),
    }
}

/// Read one parsed expression as a condition over a record's fields.
///
/// `depth` is how deep this reading already is, bounded by [`MAX_FILTER_DEPTH`] on the tree, so
/// a filter that nests without bracketing is bounded too.
fn read_condition(expression: &Expr, depth: usize) -> Result<Condition, RecordQueryRefusal> {
    if depth > MAX_FILTER_DEPTH {
        return Err(RecordQueryRefusal::NotAFilter);
    }
    let depth = depth + 1;
    match expression {
        Expr::Nested(inner) => read_condition(inner, depth),
        Expr::BinaryOp { left, op, right } => match op {
            BinaryOperator::And => Ok(Condition::And(
                Box::new(read_condition(left, depth)?),
                Box::new(read_condition(right, depth)?),
            )),
            BinaryOperator::Or => Ok(Condition::Or(
                Box::new(read_condition(left, depth)?),
                Box::new(read_condition(right, depth)?),
            )),
            operator => {
                let comparison =
                    Comparison::of(operator).ok_or(RecordQueryRefusal::NotAFilter)?;
                // A comparison names a field and a literal, in either order.
                if let Some(field) = column_of(left) {
                    return Ok(Condition::Compare {
                        field,
                        comparison,
                        value: read_literal(right)?,
                    });
                }
                let field = column_of(right).ok_or(RecordQueryRefusal::NotAFilter)?;
                Ok(Condition::Compare {
                    field,
                    comparison: comparison.mirrored(),
                    value: read_literal(left)?,
                })
            }
        },
        Expr::UnaryOp {
            op: UnaryOperator::Not,
            expr,
        } => Ok(Condition::Not(Box::new(read_condition(expr, depth)?))),
        Expr::IsNull(inner) => Ok(Condition::IsNull {
            field: column_of(inner).ok_or(RecordQueryRefusal::NotAFilter)?,
            negated: false,
        }),
        Expr::IsNotNull(inner) => Ok(Condition::IsNull {
            field: column_of(inner).ok_or(RecordQueryRefusal::NotAFilter)?,
            negated: true,
        }),
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            let field = column_of(expr).ok_or(RecordQueryRefusal::NotAFilter)?;
            let mut values = Vec::with_capacity(list.len());
            for item in list {
                values.push(read_literal(item)?);
            }
            Ok(Condition::In {
                field,
                values,
                negated: *negated,
            })
        }
        Expr::Between {
            expr,
            negated,
            low,
            high,
        } => Ok(Condition::Between {
            field: column_of(expr).ok_or(RecordQueryRefusal::NotAFilter)?,
            low: read_literal(low)?,
            high: read_literal(high)?,
            negated: *negated,
        }),
        Expr::Like {
            negated,
            expr,
            pattern,
            escape_char,
            ..
        } => {
            let field = column_of(expr).ok_or(RecordQueryRefusal::NotAFilter)?;
            // A `LIKE` selects by the TEXT of the value, so its operand is a text pattern.
            let pattern = match read_literal(pattern)? {
                Comparable::Ordered(Scalar::Text(text)) => text,
                _ => return Err(RecordQueryRefusal::NotAFilter),
            };
            let escape = escape_char
                .as_ref()
                .and_then(|clause| clause.to_string().chars().next());
            let matcher = like_matcher(&pattern, escape).ok_or(RecordQueryRefusal::NotAFilter)?;
            Ok(Condition::Like {
                field,
                matcher,
                negated: *negated,
            })
        }
        // Anything else is no filter over an entity's records.
        _ => Err(RecordQueryRefusal::NotAFilter),
    }
}

/// Read one literal of the expression, in the class it is written in: a quoted literal is
/// text, a number is a number and `TRUE`/`FALSE` is a truth.
///
/// The class is the LITERAL's own, because a record's values carry their own types: so
/// `total > 10` compares numerically against a number the record holds, and `total > '10'`
/// compares a text value lexicographically — and either comparison selects no record whose
/// value is of the other class. `NULL` is no value a comparison is made on, and a comparison
/// against it is no filter (`IS NULL` is what asks about an absent value).
fn read_literal(expression: &Expr) -> Result<Comparable, RecordQueryRefusal> {
    match expression {
        Expr::Nested(inner) => read_literal(inner),
        Expr::UnaryOp {
            op: UnaryOperator::Plus,
            expr,
        } => read_literal(expr),
        Expr::UnaryOp {
            op: UnaryOperator::Minus,
            expr,
        } => match read_literal(expr)? {
            Comparable::Ordered(Scalar::Integer(whole)) => Ok(Comparable::Ordered(
                Scalar::Integer(whole.saturating_neg()),
            )),
            Comparable::Ordered(Scalar::Real(real)) => {
                Ok(Comparable::Ordered(Scalar::Real(-real)))
            }
            _ => Err(RecordQueryRefusal::NotAFilter),
        },
        Expr::Value(value) => literal_value(value),
        Expr::TypedString(typed) => literal_value(&typed.value),
        _ => Err(RecordQueryRefusal::NotAFilter),
    }
}

/// The value one parsed SQL literal is.
fn literal_value(value: &ValueWithSpan) -> Result<Comparable, RecordQueryRefusal> {
    match &value.value {
        SqlValue::Number(digits, _) => read_number(digits)
            .map(Comparable::Ordered)
            .ok_or(RecordQueryRefusal::NotAFilter),
        SqlValue::SingleQuotedString(text)
        | SqlValue::DoubleQuotedString(text)
        | SqlValue::EscapedStringLiteral(text)
        | SqlValue::UnicodeStringLiteral(text) => {
            Ok(Comparable::Ordered(Scalar::Text(text.clone())))
        }
        SqlValue::Boolean(truth) => Ok(Comparable::Truth(*truth)),
        // `NULL`, a placeholder and every other literal is no value a comparison is made on.
        _ => Err(RecordQueryRefusal::NotAFilter),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record every case below is asked about: one object carrying a value of each class a
    /// record's member can be of, and one member holding the source's own null.
    fn record() -> Document {
        Document::Object(
            [
                ("id".to_string(), Document::String("a-1".to_string())),
                (
                    "total".to_string(),
                    Document::Number(Number::PosInt(120)),
                ),
                ("open".to_string(), Document::Bool(true)),
                ("note".to_string(), Document::Null),
            ]
            .into_iter()
            .collect(),
        )
    }

    /// A predicate selects a record by the class the record's own value is of, over every
    /// comparison a connector publishes for a field.
    #[test]
    fn a_filter_predicate_selects_by_the_class_the_record_holds() {
        let record = record();
        for (predicate, expected) in [
            ("id = 'a-1'", true),
            ("'a-1' = id", true),
            ("id <> 'a-1'", false),
            ("id LIKE 'a-%'", true),
            ("id LIKE 'b-%'", false),
            ("total > 100", true),
            ("total >= 120", true),
            ("total < 100", false),
            ("total BETWEEN 100 AND 200", true),
            ("total NOT BETWEEN 100 AND 200", false),
            ("total IN (10, 120)", true),
            ("total IN (10, 20)", false),
            ("open = TRUE", true),
            ("open = FALSE", false),
            ("note IS NULL", true),
            ("note IS NOT NULL", false),
            ("missing IS NULL", true),
            ("missing = 'a-1'", false),
            ("id = 'a-1' AND total > 100", true),
            ("id = 'b-1' OR total > 100", true),
            ("NOT total > 100", false),
            // A literal of another class than the value compares with nothing.
            ("total = '120'", false),
            ("id = 120", false),
        ] {
            let filter = EntityRecordFilter::parse(predicate)
                .unwrap_or_else(|refusal| panic!("case {predicate}: must parse, got {refusal:?}"));
            assert_eq!(
                filter.selects(&record),
                expected,
                "case {predicate}: expected the record to be selected {expected}"
            );
        }
    }

    /// A value that is no `WHERE`-clause filter over a record's fields is refused as none.
    #[test]
    fn a_value_that_is_no_filter_is_refused() {
        for predicate in [
            "",
            "id =",
            "id = 'a-1' AND",
            "SELECT * FROM orders",
            "id = 'a-1' extra",
            "id + 1",
            "id = NULL",
        ] {
            assert_eq!(
                EntityRecordFilter::parse(predicate).err(),
                Some(RecordQueryRefusal::NotAFilter),
                "case {predicate:?}: a value that is no filter must be refused as none"
            );
        }
    }

    /// An ordering orders the records by each key it states, in the direction that key asks
    /// for, and leaves a record it does not order after the ones it does.
    #[test]
    fn an_ordering_orders_the_records_by_its_keys() {
        let rows = |values: &[Option<i64>]| -> Vec<Document> {
            values
                .iter()
                .map(|value| {
                    let member = match value {
                        Some(number) => Document::Number(Number::NegInt(*number)),
                        None => Document::Null,
                    };
                    Document::Object([("total".to_string(), member)].into_iter().collect())
                })
                .collect()
        };
        let totals = |records: &[Document]| -> Vec<Option<i64>> {
            records
                .iter()
                .map(|record| match member(record, "total") {
                    Some(Document::Number(Number::NegInt(number))) => Some(*number),
                    _ => None,
                })
                .collect()
        };

        for (order_by, expected) in [
            ("total", vec![Some(1), Some(2), Some(3), None]),
            ("total ASC", vec![Some(1), Some(2), Some(3), None]),
            ("total desc", vec![Some(3), Some(2), Some(1), None]),
            ("\"total\" DESC", vec![Some(3), Some(2), Some(1), None]),
        ] {
            let ordering = EntityRecordOrdering::parse(order_by)
                .unwrap_or_else(|refusal| panic!("case {order_by}: must parse, got {refusal:?}"));
            let mut records = rows(&[Some(2), None, Some(3), Some(1)]);
            ordering.order(&mut records);
            assert_eq!(
                totals(&records),
                expected,
                "case {order_by}: expected the records ordered by the key"
            );
        }
    }

    /// An ordering over a field whose records hold values of SEVERAL classes groups them by
    /// class and orders each group, so every pair of records is decided the same way however
    /// they reached the ordering.
    #[test]
    fn an_ordering_groups_values_of_several_classes() {
        let carrying = |held: Document| {
            Document::Object([("total".to_string(), held)].into_iter().collect())
        };
        let held = |record: &Document| member(record, "total").cloned().unwrap_or(Document::Null);
        let ordering = EntityRecordOrdering::parse("total")
            .unwrap_or_else(|refusal| panic!("the ordering must parse, got {refusal:?}"));

        let mut records = vec![
            carrying(Document::String("b".to_string())),
            carrying(Document::Number(Number::PosInt(2))),
            carrying(Document::Bool(true)),
            carrying(Document::Null),
            carrying(Document::String("a".to_string())),
            carrying(Document::Number(Number::PosInt(1))),
        ];
        ordering.order(&mut records);
        assert_eq!(
            records.iter().map(held).collect::<Vec<Document>>(),
            vec![
                Document::Number(Number::PosInt(1)),
                Document::Number(Number::PosInt(2)),
                Document::String("a".to_string()),
                Document::String("b".to_string()),
                Document::Bool(true),
                Document::Null,
            ],
            "the ordering must group the values by class and order each group"
        );
    }

    /// A value that is no ordering of the preview data is refused as none.
    #[test]
    fn a_value_that_is_no_ordering_is_refused() {
        for order_by in ["", "total,", "total DESC NULLS LAST", "1 + 1"] {
            assert_eq!(
                EntityRecordOrdering::parse(order_by).err(),
                Some(RecordQueryRefusal::NotAnOrdering),
                "case {order_by:?}: a value that is no ordering must be refused as none"
            );
        }
    }
}
