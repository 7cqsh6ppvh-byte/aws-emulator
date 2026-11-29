// SPDX-License-Identifier: CC0-1.0

//! The CONDITION a flow's condition node routes on: the expression it carries, evaluated
//! against the values that arrived on that node's own inputs.
//!
//! A condition node "defines conditions that determine which node comes next in the flow"
//! (`smithy_query(query="shape",shape="ConditionFlowNodeConfiguration")` in the build-time
//! model), and each condition carries an `expression` that "must refer to at least one of the
//! inputs" of the node (`FlowCondition$expression`). The expression language is Bedrock's
//! own and is bounded by the model itself: `FlowConditionExpression` is
//! `@length(min: 1, max: 64)`, so one expression is at most 64 characters of text.
//!
//! The grammar evaluated here is the one that language states — a boolean expression over the
//! node's inputs, with the operators AWS documents for a condition:
//!
//! ```text
//! expression := disjunction
//! disjunction := conjunction ( "or" conjunction )*
//! conjunction := negation ( "and" negation )*
//! negation    := "not" negation | comparison
//! comparison  := term ( ( "==" | "!=" | ">=" | "<=" | ">" | "<" ) term )?
//! term        := "(" expression ")" | number | string | "true" | "false" | "null" | name
//! ```
//!
//! A `name` is one of the node's inputs, and its value is what arrived on that input — the
//! value the input's own expression projected out of what the connection carried
//! (`super::flow_graph`). Nothing else is in scope: there is no function, no property access
//! and no assignment in the grammar, so an expression can read only the values of the node it
//! belongs to and can compute nothing that leaves this process.
//!
//! Evaluation is bounded by construction: the parse is recursive descent over a text the
//! model caps at 64 characters, with its own ceiling on nesting depth
//! ([`MAX_EXPRESSION_DEPTH`]) so a malformed expression is refused rather than recursed, and
//! every value it compares is one already parsed into this process's memory.

use serde_json::Value;

/// The most nested groupings one expression may carry.
///
/// The parse below costs a stack frame per grouping and per prefix operator, so the depth is
/// capped here and a deeper expression is reported as one that could not be read rather than
/// recursed into. It is far more nesting than any condition needs.
const MAX_EXPRESSION_DEPTH: usize = 16;

/// The most bytes of expression text this evaluator reads.
///
/// The modelled `FlowConditionExpression` is `@length(min: 1, max: 64)`, so the build-time
/// plane admits no longer one; this is the evaluator's OWN ceiling, stated where the text is
/// read so the cost of a parse is bounded by this module rather than by what reached the
/// store, and it is checked before any token is produced.
const MAX_EXPRESSION_BYTES: usize = 256;

/// Why an expression could not be decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionProblem {
    /// The text is not an expression of the grammar above: the position is where the parse
    /// stopped making sense of it.
    Unreadable(String),
    /// The expression names something that is not an input of the node it belongs to.
    UnknownName(String),
    /// The expression was read, but what it computes is not a boolean, so it decides no
    /// route.
    NotABoolean,
    /// The text is longer than this evaluator reads ([`MAX_EXPRESSION_BYTES`]); the value is
    /// how long it is.
    TooLong(usize),
}

impl ConditionProblem {
    /// What this problem says about the condition, for the sentence a failed run states.
    pub fn as_detail(&self) -> String {
        match self {
            Self::Unreadable(at) => format!("it could not be read as a condition at {at:?}"),
            Self::UnknownName(name) => {
                format!("it refers to {name:?}, which is not an input of the node")
            }
            Self::NotABoolean => "it does not evaluate to true or false".to_string(),
            Self::TooLong(bytes) => format!(
                "it carries {bytes} characters, more than the {MAX_EXPRESSION_BYTES} one \
                 condition is read from"
            ),
        }
    }
}

/// Whether `expression` holds for a node whose inputs carry `inputs`.
///
/// `inputs` maps each input of the node to the value that arrived on it. An expression that
/// cannot be decided is an `Err`: the run that reached the node reports it rather than taking
/// a route the flow did not choose.
pub fn holds(expression: &str, inputs: &[(String, Value)]) -> Result<bool, ConditionProblem> {
    if expression.len() > MAX_EXPRESSION_BYTES {
        return Err(ConditionProblem::TooLong(expression.len()));
    }
    let tokens = tokenize(expression)?;
    let mut parser = Parser {
        tokens: &tokens,
        at: 0,
        inputs,
    };
    let value = parser.expression(0)?;
    if !parser.finished() {
        return Err(ConditionProblem::Unreadable(parser.rest()));
    }
    match value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(ConditionProblem::NotABoolean),
    }
}

/// One token of an expression.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Open,
    Close,
    Or,
    And,
    Not,
    Operator(Comparison),
    Literal(Value),
    Name(String),
}

/// The comparison operators the language carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

/// The tokens of `expression`, left to right.
fn tokenize(expression: &str) -> Result<Vec<Token>, ConditionProblem> {
    let text: Vec<char> = expression.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let character = text[at];
        if character.is_whitespace() {
            at += 1;
            continue;
        }
        // What is left unread, built only where an error is reported: the whole remaining
        // text is what says where the parse stopped making sense of the expression.
        let unread = |from: usize| text[from..].iter().collect::<String>();
        match character {
            '(' => {
                tokens.push(Token::Open);
                at += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                at += 1;
            }
            '=' | '!' | '>' | '<' => {
                let two = text.get(at + 1) == Some(&'=');
                let operator = match (character, two) {
                    ('=', true) => Comparison::Equal,
                    ('!', true) => Comparison::NotEqual,
                    ('>', true) => Comparison::GreaterOrEqual,
                    ('<', true) => Comparison::LessOrEqual,
                    ('>', false) => Comparison::Greater,
                    ('<', false) => Comparison::Less,
                    // A bare `=` or `!` is not an operator of the language.
                    _ => return Err(ConditionProblem::Unreadable(unread(at))),
                };
                tokens.push(Token::Operator(operator));
                at += if two { 2 } else { 1 };
            }
            '\'' | '"' => {
                let quote = character;
                let opened = at;
                let mut literal = String::new();
                at += 1;
                loop {
                    match text.get(at) {
                        None => return Err(ConditionProblem::Unreadable(unread(opened))),
                        Some(&found) if found == quote => {
                            at += 1;
                            break;
                        }
                        Some(&found) => {
                            literal.push(found);
                            at += 1;
                        }
                    }
                }
                tokens.push(Token::Literal(Value::String(literal)));
            }
            _ if character.is_ascii_digit() || character == '-' || character == '+' => {
                let start = at;
                at += 1;
                while text
                    .get(at)
                    .is_some_and(|found| found.is_ascii_digit() || *found == '.')
                {
                    at += 1;
                }
                let literal: String = text[start..at].iter().collect();
                let number: serde_json::Number = literal
                    .parse()
                    .map_err(|_| ConditionProblem::Unreadable(literal.clone()))?;
                tokens.push(Token::Literal(Value::Number(number)));
            }
            _ if character.is_alphabetic() || character == '_' => {
                let start = at;
                while text
                    .get(at)
                    .is_some_and(|found| found.is_alphanumeric() || *found == '_')
                {
                    at += 1;
                }
                let word: String = text[start..at].iter().collect();
                tokens.push(match word.as_str() {
                    "or" => Token::Or,
                    "and" => Token::And,
                    "not" => Token::Not,
                    "true" => Token::Literal(Value::Bool(true)),
                    "false" => Token::Literal(Value::Bool(false)),
                    "null" | "none" => Token::Literal(Value::Null),
                    _ => Token::Name(word),
                });
            }
            _ => return Err(ConditionProblem::Unreadable(unread(at))),
        }
    }
    Ok(tokens)
}

/// The recursive-descent parse of the grammar in the module docs, evaluating as it goes.
struct Parser<'tokens> {
    tokens: &'tokens [Token],
    at: usize,
    inputs: &'tokens [(String, Value)],
}

impl Parser<'_> {
    /// Whether every token has been read.
    fn finished(&self) -> bool {
        self.at >= self.tokens.len()
    }

    /// What is left unread, for the sentence an unreadable expression states.
    fn rest(&self) -> String {
        format!("{:?}", &self.tokens[self.at.min(self.tokens.len())..])
    }

    /// The next token, without consuming it.
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    /// `disjunction` of the grammar: the whole expression.
    fn expression(&mut self, depth: usize) -> Result<Value, ConditionProblem> {
        if depth > MAX_EXPRESSION_DEPTH {
            return Err(ConditionProblem::Unreadable(self.rest()));
        }
        let mut left = self.conjunction(depth)?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            let right = self.conjunction(depth)?;
            left = Value::Bool(truth(&left)? || truth(&right)?);
        }
        Ok(left)
    }

    /// `conjunction` of the grammar.
    fn conjunction(&mut self, depth: usize) -> Result<Value, ConditionProblem> {
        if depth > MAX_EXPRESSION_DEPTH {
            return Err(ConditionProblem::Unreadable(self.rest()));
        }
        let mut left = self.negation(depth)?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            let right = self.negation(depth)?;
            left = Value::Bool(truth(&left)? && truth(&right)?);
        }
        Ok(left)
    }

    /// `negation` of the grammar. A prefix operator costs a frame of its own, so the depth
    /// grows with every one of them and a chain of them is refused at the same ceiling a
    /// chain of groupings is.
    fn negation(&mut self, depth: usize) -> Result<Value, ConditionProblem> {
        if depth > MAX_EXPRESSION_DEPTH {
            return Err(ConditionProblem::Unreadable(self.rest()));
        }
        if self.peek() == Some(&Token::Not) {
            self.at += 1;
            let value = self.negation(depth + 1)?;
            return Ok(Value::Bool(!truth(&value)?));
        }
        self.comparison(depth)
    }

    /// `comparison` of the grammar.
    fn comparison(&mut self, depth: usize) -> Result<Value, ConditionProblem> {
        if depth > MAX_EXPRESSION_DEPTH {
            return Err(ConditionProblem::Unreadable(self.rest()));
        }
        let left = self.term(depth)?;
        let Some(Token::Operator(operator)) = self.peek().cloned() else {
            return Ok(left);
        };
        self.at += 1;
        let right = self.term(depth)?;
        Ok(Value::Bool(compare(operator, &left, &right)))
    }

    /// `term` of the grammar.
    fn term(&mut self, depth: usize) -> Result<Value, ConditionProblem> {
        match self.peek().cloned() {
            Some(Token::Open) => {
                self.at += 1;
                let value = self.expression(depth + 1)?;
                if self.peek() != Some(&Token::Close) {
                    return Err(ConditionProblem::Unreadable(self.rest()));
                }
                self.at += 1;
                Ok(value)
            }
            Some(Token::Literal(value)) => {
                self.at += 1;
                Ok(value)
            }
            Some(Token::Name(name)) => {
                self.at += 1;
                self.inputs
                    .iter()
                    .find(|(declared, _)| *declared == name)
                    .map(|(_, value)| value.clone())
                    .ok_or(ConditionProblem::UnknownName(name))
            }
            _ => Err(ConditionProblem::Unreadable(self.rest())),
        }
    }
}

/// The truth of a value a logical operator was applied to: only a boolean has one, so an
/// expression that puts `and`, `or` or `not` on a value of any other type decides no route.
fn truth(value: &Value) -> Result<bool, ConditionProblem> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        _ => Err(ConditionProblem::NotABoolean),
    }
}

/// Whether `left` and `right` stand in `operator`.
///
/// Equality is the values' own, over every JSON type. An ORDERING compares two numbers
/// numerically and two strings by their code points, and holds of nothing else: values of
/// two different types, or of a type that carries no order, stand in no ordering, which is
/// what a condition over them comes to.
fn compare(operator: Comparison, left: &Value, right: &Value) -> bool {
    match operator {
        Comparison::Equal => left == right,
        Comparison::NotEqual => left != right,
        _ => {
            let Some(ordering) = ordering(left, right) else {
                return false;
            };
            match operator {
                Comparison::Greater => ordering == ::std::cmp::Ordering::Greater,
                Comparison::GreaterOrEqual => ordering != ::std::cmp::Ordering::Less,
                Comparison::Less => ordering == ::std::cmp::Ordering::Less,
                Comparison::LessOrEqual => ordering != ::std::cmp::Ordering::Greater,
                Comparison::Equal | Comparison::NotEqual => unreachable!("handled above"),
            }
        }
    }
}

/// How two values of the same ordered type stand, or `None` for a pair that carries no
/// ordering.
fn ordering(left: &Value, right: &Value) -> Option<::std::cmp::Ordering> {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => left.as_f64()?.partial_cmp(&right.as_f64()?),
        (Value::String(left), Value::String(right)) => Some(left.cmp(right)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inputs of the node every case below is evaluated against.
    fn inputs() -> Vec<(String, Value)> {
        vec![
            ("amount".to_string(), ::serde_json::json!(150)),
            ("tag".to_string(), ::serde_json::json!("red")),
            ("held".to_string(), ::serde_json::json!(true)),
        ]
    }

    /// An expression of the language decides the route its own operators and values decide,
    /// over the comparisons, the logical operators, the groupings and the literal forms the
    /// grammar carries.
    #[test]
    fn an_expression_decides_what_its_operators_and_values_decide() {
        // (the expression, whether it holds)
        let rows = [
            ("amount > 100", true),
            ("amount >= 150", true),
            ("amount > 150", false),
            ("amount < 150", false),
            ("amount <= 150", true),
            ("amount == 150", true),
            ("amount != 150", false),
            ("tag == \"red\"", true),
            ("tag == 'red'", true),
            ("tag != \"blue\"", true),
            ("tag > \"blue\"", true),
            ("held", true),
            ("not held", false),
            ("held == true", true),
            ("amount > 100 and tag == \"red\"", true),
            ("amount > 100 and tag == \"blue\"", false),
            ("amount > 500 or tag == \"red\"", true),
            ("not (amount > 500 or tag == \"blue\")", true),
            ("amount > -1", true),
            ("amount > 149.5", true),
            // A comparison between two types that carry no ordering holds of nothing.
            ("tag > 1", false),
            ("amount == tag", false),
        ];
        for (expression, expected) in rows {
            assert_eq!(
                holds(expression, &inputs()),
                Ok(expected),
                "case {expression:?}: expected the condition to come to {expected}"
            );
        }
    }

    /// Text that is not an expression of the language, text that stops in the middle of one,
    /// text naming something the node does not declare, text computing something other than a
    /// boolean and text past the length ceiling all decide NOTHING: each is reported as the
    /// problem it is rather than read as a route.
    #[test]
    fn text_that_is_not_an_expression_decides_nothing() {
        // (the text, the problem it is reported as)
        let rows: Vec<(String, ConditionProblem)> = vec![
            ("amount >".to_string(), ConditionProblem::Unreadable("[]".to_string())),
            (
                "amount > quantity".to_string(),
                ConditionProblem::UnknownName("quantity".to_string()),
            ),
            ("amount".to_string(), ConditionProblem::NotABoolean),
            ("held and amount".to_string(), ConditionProblem::NotABoolean),
            (
                // Longer than this evaluator reads, which it answers before tokenizing.
                format!("held and {}", "not ".repeat(100)),
                ConditionProblem::TooLong(9 + 400),
            ),
        ];
        for (text, expected) in rows {
            assert_eq!(
                holds(&text, &inputs()),
                Err(expected.clone()),
                "case {text:?}: expected the condition to be reported as {expected:?}"
            );
        }

        // Malformed, truncated and nested-past-the-ceiling text is unreadable, whatever the
        // parse stopped on: the case states the text, since where the parse stopped is the
        // parser's own account of it.
        for text in [
            "amount == \"re",
            "amount == 'red",
            "(amount > 1",
            "amount > 1)",
            "amount >> 1",
            "amount = 1",
            "!amount",
            "amount > 1 and",
            "and amount > 1",
            "",
            "@",
            "1 2 3",
            &"(".repeat(64),
            &"not ".repeat(40),
        ] {
            assert!(
                matches!(
                    holds(text, &inputs()),
                    Err(ConditionProblem::Unreadable(_) | ConditionProblem::NotABoolean)
                ),
                "case {text:?}: expected text that is no expression to decide nothing, got {:?}",
                holds(text, &inputs())
            );
        }
    }
}
