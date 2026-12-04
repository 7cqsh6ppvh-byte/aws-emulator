// SPDX-License-Identifier: CC0-1.0

//! What ARITHMETIC does when its answer is not a value of its own type.
//!
//! Athena's SQL is Trino's, in which arithmetic over the exact-integer types is CHECKED and a
//! division by zero is no value at all: `2147483647 + 1` over two `integer` values fails the
//! query naming the overflow, and `1 / 0` fails it naming the division. The engine under
//! [`super`] (SQLite) does neither — it holds every whole number in 64 bits and narrows
//! nothing, so the overflow came back as the wider number it does not fit, and its division by
//! zero answers NULL — so a statement AWS refuses to complete came back SUCCEEDED, with a value
//! the caller has no reason to distrust.
//!
//! What this module does is put the check where the engine has none, in the two halves the
//! readings beside it are built from ([`super::strict_casts`], [`super::temporal_casts`]):
//!
//! * the engine function this registers on every connection ([`register_checked_arithmetic`]):
//!   one that computes the operator over the two values at the WIDTH the expression has, and
//!   refuses in Athena's own words when the answer is outside that width or the divisor is zero;
//! * the rewriting that puts it in the operator's place ([`checked`]): an arithmetic operator
//!   over two operands whose type the statement itself fixes becomes a call of that function
//!   over the SAME operands.
//!
//! The WIDTH is read off the statement, not off the values: Athena types a whole number written
//! out as an `integer` where it fits one and a `bigint` where it does not, a column by the type
//! the catalog declares it, and a sum of two `integer` values as an `integer` — which is exactly
//! why the sum of the largest `integer` and one is an overflow rather than a wider number. An
//! operand whose type the statement does not fix is left alone, operator and all: the check
//! belongs to the typed expression, and nothing here guesses a type from a value.
//!
//! The rewrite is on the PARSE — the statement is re-rendered from the tree it changed, so
//! nothing is spliced into the submitted text.

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::sqlparser::ast::{
    BinaryOperator, DataType, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList,
    FunctionArguments, Ident, ObjectName, ObjectNamePart, UnaryOperator, Value as SqlValue,
};
use std::ops::ControlFlow;

use super::trino_math::{self, Number};
use super::{ColumnType, SourceColumnTypes};
use crate::state::catalog_sql::statement::parse_statements;

/// The name the engine function is registered and called under.
///
/// It carries the prefix every name this crate puts in a statement of its own carries (see
/// `super::table_functions`), so it is no name of Athena's own SQL.
pub(super) const ARITHMETIC_FUNCTION: &str = "__athena_arithmetic";

/// How many arguments that function takes: the operator, the width its answer has, and the two
/// values.
const ARITHMETIC_ARGUMENTS: i32 = 4;

/// What Athena's message for an answer outside its own type opens with: the class of a value
/// the expression's type does not hold.
const NUMERIC_VALUE_OUT_OF_RANGE: &str = "NUMERIC_VALUE_OUT_OF_RANGE";

/// Register the checked arithmetic on `connection`, so a statement the rewriting below has put
/// it in is planned and run by the engine like any other call.
pub(super) fn register_checked_arithmetic(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    connection.create_scalar_function(
        ARITHMETIC_FUNCTION,
        ARITHMETIC_ARGUMENTS,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        computed,
    )
}

/// ONE arithmetic operator, under the name the rewriting writes it into the statement as and
/// the word Athena's own message for an overflow of it uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    /// A sum.
    Add,
    /// A difference.
    Subtract,
    /// A product.
    Multiply,
    /// A quotient.
    Divide,
    /// A remainder.
    Modulo,
}

impl Operator {
    /// The symbol this operator is written as, which is also how a refusal names it.
    fn symbol(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply => "*",
            Self::Divide => "/",
            Self::Modulo => "%",
        }
    }

    /// The same, read back off the symbol the rewriting wrote into the statement.
    fn by_symbol(symbol: &str) -> Option<Self> {
        [
            Self::Add,
            Self::Subtract,
            Self::Multiply,
            Self::Divide,
            Self::Modulo,
        ]
        .into_iter()
        .find(|operator| operator.symbol() == symbol)
    }

    /// The operator `op` is, and `None` for every other binary operator — a comparison, a
    /// concatenation and a logical connective are no arithmetic at all.
    fn of(op: &BinaryOperator) -> Option<Self> {
        match op {
            BinaryOperator::Plus => Some(Self::Add),
            BinaryOperator::Minus => Some(Self::Subtract),
            BinaryOperator::Multiply => Some(Self::Multiply),
            BinaryOperator::Divide => Some(Self::Divide),
            BinaryOperator::Modulo => Some(Self::Modulo),
            _ => None,
        }
    }

    /// The WORD Athena's message for an overflow of this operator names it by.
    ///
    /// Source: Trino's own wording for the class, `<type> <word> overflow: <left> <symbol>
    /// <right>` — the operation named in full.
    fn named(self) -> &'static str {
        match self {
            Self::Add => "addition",
            Self::Subtract => "subtraction",
            Self::Multiply => "multiplication",
            Self::Divide => "division",
            Self::Modulo => "modulus",
        }
    }

    /// Whether a divisor of zero makes this operator no value at all.
    fn divides(self) -> bool {
        matches!(self, Self::Divide | Self::Modulo)
    }

    /// This operator over two whole numbers, at the exact-integer width `width` — `None` where
    /// the answer is outside that width, which is the overflow.
    fn whole(self, width: Width, left: i64, right: i64) -> Option<i64> {
        let answer = match self {
            Self::Add => left.checked_add(right),
            Self::Subtract => left.checked_sub(right),
            Self::Multiply => left.checked_mul(right),
            // A quotient of whole numbers is itself whole, cut toward zero, which is the
            // division both Athena's integer types and this engine perform.
            Self::Divide => left.checked_div(right),
            Self::Modulo => left.checked_rem(right),
        }?;
        width.holds(answer).then_some(answer)
    }

    /// This operator over two approximate numbers.
    fn approximate(self, left: f64, right: f64) -> f64 {
        match self {
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide => left / right,
            Self::Modulo => left % right,
        }
    }
}

/// The WIDTH an arithmetic expression's answer has, by the types the statement itself fixes for
/// its operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Width {
    /// A 32-bit integer, whose arithmetic is held to 32 bits.
    Integer,
    /// A 64-bit integer.
    BigInt,
    /// An approximate or exact-decimal number, whose arithmetic this engine performs through
    /// its own double.
    Approximate,
}

impl Width {
    /// The name the rewriting writes this width into the statement as, which is Athena's own
    /// name for the type.
    fn named(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::BigInt => "bigint",
            Self::Approximate => "double",
        }
    }

    /// The same, read back off the name the rewriting wrote.
    fn by_name(named: &str) -> Option<Self> {
        [Self::Integer, Self::BigInt, Self::Approximate]
            .into_iter()
            .find(|width| width.named() == named)
    }

    /// Whether this width holds the whole number `answer`.
    fn holds(self, answer: i64) -> bool {
        match self {
            Self::Integer => i32::try_from(answer).is_ok(),
            Self::BigInt | Self::Approximate => true,
        }
    }

    /// The type a column an expression of this width produced reports.
    fn reported(self) -> Option<ColumnType> {
        match self {
            Self::Integer => Some(ColumnType::Integer),
            Self::BigInt => Some(ColumnType::BigInt),
            // An approximate expression's type is the one the values the run produced report:
            // a sum of two exact decimals is no double, and nothing here narrows it.
            Self::Approximate => None,
        }
    }

    /// The width that holds the answer of an operator over operands of `left` and `right`: the
    /// wider of the two, as Athena widens a mixed expression.
    fn widest(left: Self, right: Self) -> Self {
        left.max(right)
    }
}

/// One arithmetic expression COMPUTED at the width its own type gives it.
fn computed(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let symbol = context.get::<String>(0).unwrap_or_default();
    let Some(operator) = Operator::by_symbol(&symbol) else {
        return Err(refused(format!(
            "{ARITHMETIC_FUNCTION} was handed {symbol:?}, which names no arithmetic operator"
        )));
    };
    let named = context.get::<String>(1).unwrap_or_default();
    let Some(width) = Width::by_name(&named) else {
        return Err(refused(format!(
            "{ARITHMETIC_FUNCTION} was handed {named:?}, which names no width it computes at"
        )));
    };
    // NULL is a value of every type, and arithmetic over it is NULL.
    let (Some(left), Some(right)) = (reading(context, 2), reading(context, 3)) else {
        return Ok(Value::Null);
    };
    match (left, right) {
        // The EXACT path: two whole numbers at an exact-integer width stay whole, and the
        // answer has to be a value of that width.
        (Number::Whole(left), Number::Whole(right)) if width != Width::Approximate => {
            if operator.divides() && right == 0 {
                return Err(trino_math::divided_by_zero());
            }
            operator
                .whole(width, left, right)
                .map(Value::Integer)
                .ok_or_else(|| overflowed(operator, width, &left.to_string(), &right.to_string()))
        }
        (left, right) => {
            let (left, right) = (left.as_double(), right.as_double());
            if operator.divides() && right == 0.0 {
                return Err(trino_math::divided_by_zero());
            }
            Ok(Value::Real(operator.approximate(left, right)))
        }
    }
}

/// Athena's message for an answer the expression's own type does not hold: the class it belongs
/// to, then the type, the operation and the two values the operator was given.
fn overflowed(operator: Operator, width: Width, left: &str, right: &str) -> ::rusqlite::Error {
    refused(format!(
        "{NUMERIC_VALUE_OUT_OF_RANGE}: {} {} overflow: {left} {} {right}",
        width.named(),
        operator.named(),
        operator.symbol()
    ))
}

/// The NUMBER one operand carries, or `None` for NULL.
///
/// A value the engine holds as TEXT is read as the number that text names, and as a zero where
/// it names none — which is this engine's own numeric reading of a character value, so a stored
/// value that is not the number its column declares reaches the operator exactly as it did
/// before the check was there.
fn reading(context: &Context<'_>, index: usize) -> Option<Number> {
    match context.get_raw(index) {
        ValueRef::Null => None,
        ValueRef::Integer(value) => Some(Number::Whole(value)),
        ValueRef::Real(value) => Some(Number::Approximate(value)),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            let text = String::from_utf8_lossy(bytes).trim().to_string();
            Some(
                text.parse::<i64>()
                    .map(Number::Whole)
                    .unwrap_or_else(|_| Number::Approximate(text.parse::<f64>().unwrap_or(0.0))),
            )
        }
    }
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

/// `sql` with every arithmetic operator over typed operands computed at the width its own
/// expression has, or `None` when the statement carries none — in which case the submitted text
/// is what the engine runs.
pub(super) fn checked(sql: &str, source_types: &SourceColumnTypes) -> Option<String> {
    // Parsed through the one reader this crate reads a submitted statement with, so the bounds
    // it holds a parse to (the token count, the recursion limit) hold here too.
    let mut statements = parse_statements(sql)?;
    if statements.len() != 1 {
        return None;
    }
    let mut statement = statements.remove(0);
    let mut rewritten = false;
    let _ = ::sqlparser::ast::visit_expressions_mut(&mut statement, |expression: &mut Expr| {
        if let Some(call) = call_for(expression, source_types) {
            *expression = call;
            rewritten = true;
        }
        ControlFlow::<()>::Continue(())
    });
    rewritten.then(|| statement.to_string())
}

/// The call that computes `expression` at its own width, where it is arithmetic over operands
/// the statement types — and `None` for every other expression, which is left exactly as it was
/// written.
fn call_for(expression: &Expr, source_types: &SourceColumnTypes) -> Option<Expr> {
    let Expr::BinaryOp { left, op, right } = expression else {
        return None;
    };
    let operator = Operator::of(op)?;
    let width = Width::widest(
        width_of(left, source_types, 0)?,
        width_of(right, source_types, 0)?,
    );
    let unnamed = |expression: Expr| FunctionArg::Unnamed(FunctionArgExpr::Expr(expression));
    let quoted = |text: &str| {
        Expr::Value(SqlValue::SingleQuotedString(text.to_string()).with_empty_span())
    };
    Some(Expr::Function(Function {
        name: ObjectName(vec![ObjectNamePart::Identifier(Ident::new(
            ARITHMETIC_FUNCTION,
        ))]),
        uses_odbc_syntax: false,
        parameters: FunctionArguments::None,
        args: FunctionArguments::List(FunctionArgumentList {
            duplicate_treatment: None,
            args: vec![
                unnamed(quoted(operator.symbol())),
                unnamed(quoted(width.named())),
                unnamed(left.as_ref().clone()),
                unnamed(right.as_ref().clone()),
            ],
            clauses: Vec::new(),
        }),
        filter: None,
        null_treatment: None,
        over: None,
        within_group: Vec::new(),
    }))
}

/// How deep into an operand the width is read, so a statement cannot drive the reading to the
/// depth of its own parenthesis chain; the parse this reads is already held to
/// `MAX_PARSER_RECURSION`, and this bounds the walk over what it produced.
const MAX_READING_DEPTH: usize = 32;

/// The WIDTH `expression` has by the type the statement itself fixes for it, and `None` where
/// the statement fixes none — which is what leaves the operator over it as written.
fn width_of(
    expression: &Expr,
    source_types: &SourceColumnTypes,
    depth: usize,
) -> Option<Width> {
    if depth >= MAX_READING_DEPTH {
        return None;
    }
    let deeper = depth.saturating_add(1);
    // A whole number WRITTEN OUT is an `integer` where that type holds it and a `bigint` where
    // it does not, which is how Athena types such a literal.
    if let Some(value) = whole_literal(expression, depth) {
        return Some(if i32::try_from(value).is_ok() {
            Width::Integer
        } else {
            Width::BigInt
        });
    }
    match expression {
        Expr::Nested(inner) => width_of(inner, source_types, deeper),
        Expr::UnaryOp {
            op: UnaryOperator::Minus | UnaryOperator::Plus,
            expr,
        } => width_of(expr, source_types, deeper),
        // A number written with a point or an exponent is an exact decimal or an approximate
        // double, both of which this engine computes through its own double.
        Expr::Value(value) => match &value.value {
            SqlValue::Number(..) => Some(Width::Approximate),
            _ => None,
        },
        Expr::Cast { data_type, .. } => cast_width(data_type),
        // A column of the stored data this run reads has the width the CATALOG declares it.
        Expr::Identifier(..) | Expr::CompoundIdentifier(..) => {
            declared_width(expression, source_types)
        }
        // Arithmetic over typed operands is itself typed, at the wider of the two widths.
        Expr::BinaryOp { left, op, right } if Operator::of(op).is_some() => Some(Width::widest(
            width_of(left, source_types, deeper)?,
            width_of(right, source_types, deeper)?,
        )),
        // An expression this rewriting has already replaced carries its own width, which the
        // call names: this is what types a chain of operators the walk rewrote outside in.
        Expr::Function(function) => called_width(function),
        _ => None,
    }
}

/// `expression` as the WHOLE number it is written as, sign and all, and `None` when it is
/// written as anything else.
fn whole_literal(expression: &Expr, depth: usize) -> Option<i64> {
    if depth >= MAX_READING_DEPTH {
        return None;
    }
    let deeper = depth.saturating_add(1);
    match expression {
        Expr::Value(value) => match &value.value {
            SqlValue::Number(digits, _) => digits.parse::<i64>().ok(),
            _ => None,
        },
        Expr::UnaryOp {
            op: UnaryOperator::Minus,
            expr,
        } => whole_literal(expr, deeper).and_then(i64::checked_neg),
        Expr::UnaryOp {
            op: UnaryOperator::Plus,
            expr,
        } => whole_literal(expr, deeper),
        Expr::Nested(inner) => whole_literal(inner, deeper),
        _ => None,
    }
}

/// The width a CAST's target names, and `None` for a type that is no number.
fn cast_width(data_type: &DataType) -> Option<Width> {
    match data_type {
        DataType::TinyInt(..)
        | DataType::Int8(..)
        | DataType::SmallInt(..)
        | DataType::Int16
        | DataType::Int(..)
        | DataType::Integer(..)
        | DataType::Int32 => Some(Width::Integer),
        DataType::BigInt(..) | DataType::Int64 => Some(Width::BigInt),
        DataType::Real
        | DataType::Float4
        | DataType::Float(..)
        | DataType::Double(..)
        | DataType::DoublePrecision
        | DataType::Float8
        | DataType::Decimal(..)
        | DataType::Numeric(..)
        | DataType::Dec(..) => Some(Width::Approximate),
        _ => None,
    }
}

/// The width the CATALOG declares for the column `expression` refers to, and `None` where it
/// refers to no one column of the stored data this run read, or to one of no numeric type.
fn declared_width(expression: &Expr, source_types: &SourceColumnTypes) -> Option<Width> {
    let named = match expression {
        Expr::Identifier(ident) => ident.value.clone(),
        Expr::CompoundIdentifier(parts) => parts.last()?.value.clone(),
        _ => return None,
    };
    match (*source_types.get(&named.to_ascii_lowercase())?)? {
        // Every exact-integer width the catalog declares is computed at this engine's
        // 32-bit width, exactly as a cast to one of them is ([`cast_width`]).
        ColumnType::TinyInt | ColumnType::SmallInt | ColumnType::Integer => Some(Width::Integer),
        ColumnType::BigInt => Some(Width::BigInt),
        ColumnType::Double | ColumnType::Decimal { .. } => Some(Width::Approximate),
        _ => None,
    }
}

/// The width the call `function` names, where it is one this rewriting wrote.
fn called_width(function: &Function) -> Option<Width> {
    let named = function
        .name
        .0
        .last()?
        .to_string()
        .trim_matches('"')
        .to_ascii_lowercase();
    if named != ARITHMETIC_FUNCTION {
        return None;
    }
    let FunctionArguments::List(FunctionArgumentList { args, .. }) = &function.args else {
        return None;
    };
    let [_, FunctionArg::Unnamed(FunctionArgExpr::Expr(width)), ..] = &args[..] else {
        return None;
    };
    let Expr::Value(value) = width else {
        return None;
    };
    let SqlValue::SingleQuotedString(named) = &value.value else {
        return None;
    };
    Width::by_name(named)
}

/// The type a column this checked arithmetic produced reports: the width the call names.
pub(super) fn projected_type(function: &Function) -> Option<ColumnType> {
    called_width(function).and_then(Width::reported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::std::collections::HashMap;

    /// The declared types of the stored data a statement reads, as the rewriting is handed
    /// them.
    fn declared() -> SourceColumnTypes {
        HashMap::from([
            ("small".to_string(), Some(ColumnType::Integer)),
            ("big".to_string(), Some(ColumnType::BigInt)),
            ("rate".to_string(), Some(ColumnType::Double)),
            ("label".to_string(), Some(ColumnType::VarChar)),
        ])
    }

    /// RULE: an arithmetic operator over operands the statement types is computed at that
    /// expression's own width, and one over an operand it types not at all is left as written.
    ///
    /// The rows differ along the operator, the widths of the operands, whether a width comes
    /// from a literal, a column or a cast, and whether the statement types both operands.
    #[test]
    fn arithmetic_over_typed_operands_is_computed_at_its_own_width() {
        // (case, the statement submitted, what the engine must be handed: `None` for the text
        // as written)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            (
                "two whole numbers each held by the narrow type",
                "SELECT 2147483647 + 1 AS n",
                Some("SELECT __athena_arithmetic('+', 'integer', 2147483647, 1) AS n"),
            ),
            (
                "a quotient of two whole numbers",
                "SELECT 1 / 0 AS n",
                Some("SELECT __athena_arithmetic('/', 'integer', 1, 0) AS n"),
            ),
            (
                "a whole number the narrow type does not hold",
                "SELECT 9223372036854775000 + 1 AS n",
                Some("SELECT __athena_arithmetic('+', 'bigint', 9223372036854775000, 1) AS n"),
            ),
            (
                "a number written with a point, which is no exact integer",
                "SELECT 1.5 * 2 AS n",
                Some("SELECT __athena_arithmetic('*', 'double', 1.5, 2) AS n"),
            ),
            (
                "a column the catalog declares as a 32-bit integer",
                "SELECT small + 1 AS n FROM \"t\"",
                Some("SELECT __athena_arithmetic('+', 'integer', small, 1) AS n FROM \"t\""),
            ),
            (
                "a column the catalog declares as a 64-bit integer",
                "SELECT big - small AS n FROM \"t\"",
                Some("SELECT __athena_arithmetic('-', 'bigint', big, small) AS n FROM \"t\""),
            ),
            (
                "a column the catalog declares as approximate",
                "SELECT rate * 2 AS n FROM \"t\"",
                Some("SELECT __athena_arithmetic('*', 'double', rate, 2) AS n FROM \"t\""),
            ),
            (
                "a cast, whose width is the type it names",
                "SELECT CAST(label AS bigint) + 1 AS n FROM \"t\"",
                Some(
                    "SELECT __athena_arithmetic('+', 'bigint', CAST(label AS BIGINT), 1) AS n \
                     FROM \"t\"",
                ),
            ),
            (
                "a chain of operators, each computed at its own width",
                "SELECT 1 + 2 + 3 AS n",
                Some(
                    "SELECT __athena_arithmetic('+', 'integer', __athena_arithmetic('+', \
                     'integer', 1, 2), 3) AS n",
                ),
            ),
            (
                "an operand the statement types not at all",
                "SELECT label + 1 AS n FROM \"t\"",
                None,
            ),
            (
                "a comparison, which is no arithmetic",
                "SELECT small > 1 AS n FROM \"t\"",
                None,
            ),
            (
                "a concatenation, which is no arithmetic either",
                "SELECT label || 'x' AS n FROM \"t\"",
                None,
            ),
            ("no operator at all", "SELECT 1 AS one", None),
        ];

        for (case, sql, expected) in &cases {
            let actual = checked(sql, &declared());
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: an answer the expression's own width does not hold, and a division by zero, are
    /// refused in the words of their class; every other answer is the value the operator
    /// computed.
    ///
    /// Driven through the engine itself, so what is asserted is what a statement computing the
    /// expression answers. The rows span the operators, both exact widths, the published bounds
    /// of the narrow one and one past them, and the approximate path.
    #[test]
    fn an_answer_outside_the_expressions_own_width_is_refused() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_checked_arithmetic(&connection).expect("the reading must register");
        trino_math::register_trino_math(&connection).expect("the math readings must register");

        // (the call, the text the engine answers for it: `None` where it must be refused)
        let cases: Vec<(&str, Option<&str>)> = vec![
            ("__athena_arithmetic('+', 'integer', 2147483646, 1)", Some("2147483647")),
            ("__athena_arithmetic('+', 'integer', 2147483647, 1)", None),
            ("__athena_arithmetic('-', 'integer', -2147483648, 1)", None),
            ("__athena_arithmetic('*', 'integer', 2147483647, 2)", None),
            ("__athena_arithmetic('+', 'bigint', 2147483647, 1)", Some("2147483648")),
            (
                "__athena_arithmetic('+', 'bigint', 9223372036854775807, 1)",
                None,
            ),
            ("__athena_arithmetic('/', 'integer', 7, 2)", Some("3")),
            ("__athena_arithmetic('/', 'integer', -7, 2)", Some("-3")),
            ("__athena_arithmetic('/', 'integer', 1, 0)", None),
            ("__athena_arithmetic('%', 'integer', 7, 0)", None),
            ("__athena_arithmetic('/', 'double', 1.0, 0.0)", None),
            ("__athena_arithmetic('%', 'integer', 7, 3)", Some("1")),
            ("__athena_arithmetic('*', 'double', 1.5, 2)", Some("3.0")),
            ("__athena_arithmetic('+', 'integer', NULL, 1)", Some("")),
            // A value the engine holds as the text of a number reads as that number, which is
            // what it did before the check was there.
            ("__athena_arithmetic('+', 'integer', '41', 1)", Some("42")),
        ];

        for (expression, expected) in &cases {
            let answered: Result<Option<String>, _> =
                connection.query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                });
            match expected {
                None => assert!(
                    answered.is_err(),
                    "case {expression:?}: the call must be refused, got {answered:?}"
                ),
                Some(value) => {
                    let got = answered
                        .unwrap_or_else(|error| {
                            panic!("case {expression:?}: the engine refused: {error}")
                        })
                        .unwrap_or_default();
                    assert_eq!(
                        got, *value,
                        "case {expression:?}: expected {value:?}, got {got:?}"
                    );
                }
            }
        }
    }

    /// RULE: the refusal of an overflow names the type, the operation and the two values the
    /// operator was given; the refusal of a division by zero names that class.
    #[test]
    fn the_refusal_of_an_overflow_names_the_type_the_operation_and_the_values() {
        let message = overflowed(Operator::Add, Width::Integer, "2147483647", "1").to_string();
        assert!(
            message.contains("NUMERIC_VALUE_OUT_OF_RANGE: integer addition overflow: 2147483647 + 1"),
            "case the largest 32-bit sum: unexpected refusal {message:?}"
        );
        let wider = overflowed(Operator::Multiply, Width::BigInt, "3", "4").to_string();
        assert!(
            wider.contains("bigint multiplication overflow: 3 * 4"),
            "case a 64-bit product: unexpected refusal {wider:?}"
        );
    }
}
