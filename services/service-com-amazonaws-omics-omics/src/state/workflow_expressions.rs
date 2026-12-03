// SPDX-License-Identifier: CC0-1.0

//! The EXPRESSIONS a workflow's performance carries out, over the syntax tree the WDL
//! grammar built ([`::wdl_ast`]).
//!
//! # What this performs, and what it does not
//!
//! This is not an implementation of the WDL language: it PERFORMS a fixed catalog of the
//! language's forms — its literals, its name references, its operators, its `if` expression,
//! its indexing and member access, its string and command interpolation, and the standard
//! library functions named in [`PERFORMED_FUNCTIONS`] — and every other form, and every
//! function outside that catalog, FAILS CLOSED: the performance stops with an
//! [`Unperformed`] naming what it needed, which the run then reports as the reason its work
//! was not carried out. There is therefore no language subset to keep in step with a
//! specification: an expression either names one of those forms, or the run did not run it.
//!
//! The grammar itself is never read here. Which form an expression IS, and what its parts
//! are, come from the typed syntax tree the `wdl-ast` parser built.
//!
//! # Bounds
//!
//! Every expression of a run is caller-supplied text, so the work one of them can cost this
//! process is bounded in host code the definition cannot reach ([`Budget`]): a step budget
//! spent by every value produced, a wall-clock deadline checked at every step, and a
//! recursion depth. A performance past any of them stops where it stands.

use std::collections::BTreeMap;
use std::time::Instant;

use ::wdl_ast::v1::{Expr, LiteralExpr, PlaceholderOption, StringPart};
use ::wdl_ast::AstToken;

use super::workflow_values::WdlValue;

/// The names in the WDL standard library this emulator performs.
///
/// Source: the standard library of the WDL specification (the `version 1.x` document's
/// "Standard Library" section), of which these are the functions a run's declarations,
/// command placeholders and outputs are carried out with here. A call to any other name is
/// a function this emulator does not perform, and the run says so.
pub const PERFORMED_FUNCTIONS: &[&str] = &[
    "basename",
    "ceil",
    "defined",
    "floor",
    "length",
    "max",
    "min",
    "range",
    "read_boolean",
    "read_float",
    "read_int",
    "read_json",
    "read_lines",
    "read_string",
    "round",
    "select_all",
    "select_first",
    "sep",
    "stderr",
    "stdout",
];

/// The path the standard library's `stdout` names: the file a task's command's standard
/// output was collected into. A task's execution directory holds its command's streams under
/// these names, which is what makes `read_string(stdout())` the text the command wrote.
pub const TASK_STDOUT_PATH: &str = "stdout";

/// The path the standard library's `stderr` names, for the same reason.
pub const TASK_STDERR_PATH: &str = "stderr";

/// What a performance needed and this emulator does not carry out.
///
/// [`Self::what`] is ONE phrase naming the form or the condition — never the run's own
/// values — so the sentence a run reports about it is built from the workflow's text and
/// this emulator's own vocabulary and nothing else.
#[derive(Debug, Clone)]
pub struct Unperformed {
    /// The phrase naming what was needed, e.g. "a scatter statement".
    pub what: String,
}

impl Unperformed {
    pub fn new(what: impl Into<String>) -> Self {
        Self { what: what.into() }
    }
}

/// The result of performing something: the value, or what stopped the performance.
pub type Performed<T> = Result<T, Unperformed>;

/// The names a performance can see, in the order they were declared.
pub type Scope = BTreeMap<String, WdlValue>;

/// How much one run's performance may do, in host state the definition cannot reach.
#[derive(Debug)]
pub struct Budget {
    /// How many values the performance may still produce. Spent by every step, and once
    /// spent nothing further is performed.
    steps: u64,
    /// How many BYTES of values it may still produce, summed over every value every step
    /// produced. A step budget alone does not bound memory: a handful of declarations each
    /// joining the one before it to itself doubles a string per step, so what this process
    /// may be asked to hold is stated here as well.
    bytes: usize,
    /// When the performance's wall-clock allowance runs out.
    deadline: Instant,
}

impl Budget {
    /// A budget of `steps` values and `bytes` bytes of values, expiring `allowed` from now.
    pub fn new(steps: u64, bytes: usize, allowed: ::std::time::Duration) -> Self {
        Self {
            steps,
            bytes,
            deadline: Instant::now() + allowed,
        }
    }

    /// Spend one step, or stop the performance because a bound is spent.
    pub fn spend(&mut self) -> Performed<()> {
        if self.steps == 0 {
            return Err(Unperformed::new("more steps than one run may take"));
        }
        self.steps -= 1;
        if Instant::now() >= self.deadline {
            return Err(Unperformed::new("more time than one run may take"));
        }
        Ok(())
    }

    /// Charge `bytes` of a value this performance produced against what it may hold.
    pub fn charge(&mut self, bytes: usize) -> Performed<()> {
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or_else(|| Unperformed::new("more memory than one run may hold"))?;
        Ok(())
    }
}

/// How many bytes a value takes to hold, for [`Budget::charge`]: the text of every string in
/// it, plus a word for every other member, so neither one long string nor very many short
/// ones grow this process without a stated ceiling.
fn value_bytes(value: &WdlValue) -> usize {
    match value {
        WdlValue::None | WdlValue::Boolean(_) | WdlValue::Int(_) | WdlValue::Float(_) => 8,
        WdlValue::String(text) => text.len() + 8,
        WdlValue::Array(elements) => 8 + elements.iter().map(value_bytes).sum::<usize>(),
        WdlValue::Pair(left, right) => 8 + value_bytes(left) + value_bytes(right),
        WdlValue::Map(entries) => {
            8 + entries
                .iter()
                .map(|(key, value)| value_bytes(key) + value_bytes(value))
                .sum::<usize>()
        }
        WdlValue::Object(members) => {
            8 + members
                .iter()
                .map(|(name, value)| name.len() + value_bytes(value))
                .sum::<usize>()
        }
    }
}

/// How deeply one expression may nest, which is what keeps this module's recursion in range.
pub const MAX_EXPRESSION_DEPTH: usize = 32;

/// The files a performance can read: a task's execution directory, after its command ran.
///
/// A path is a key and nothing here reaches a host path — the entries are what the command
/// wrote inside the in-process session that ran it, beside its two collected streams
/// ([`TASK_STDOUT_PATH`], [`TASK_STDERR_PATH`]).
#[derive(Debug, Clone, Default)]
pub struct FileSpace {
    /// Path -> the text the file holds.
    pub files: BTreeMap<String, String>,
}

impl FileSpace {
    /// The text the file at `path` holds, with the `./` prefix folded away because a
    /// command's `./name` and `name` are the same file to it.
    pub fn read(&self, path: &str) -> Option<&str> {
        self.files
            .get(path)
            .or_else(|| self.files.get(path.trim_start_matches("./")))
            .map(String::as_str)
    }
}

/// One performance of expressions: the names it can see, the files it can read and the
/// budget it spends.
pub struct Evaluator<'a> {
    /// The names declared so far, which is what a name reference resolves against.
    pub scope: &'a Scope,
    /// The task execution directory a `read_*` function reads, or `None` outside a task's
    /// output section — where the language states no file to read.
    pub files: Option<&'a FileSpace>,
    /// See [`Budget`].
    pub budget: &'a mut Budget,
}

impl Evaluator<'_> {
    /// The value of `expr`, which is the ENTRY point of one top-level expression: its
    /// nesting is counted from here.
    pub fn value(&mut self, expr: &Expr) -> Performed<WdlValue> {
        self.evaluate(expr, 0)
    }

    /// The TEXT `expr` is substituted as, inside a string or a command, `depth` levels into
    /// the expression this one is nested in.
    ///
    /// The depth is THREADED rather than restarted: a string whose placeholder holds a
    /// string whose placeholder holds another nests the evaluator's own recursion once per
    /// level, so restarting the count at each interpolation boundary would leave
    /// [`MAX_EXPRESSION_DEPTH`] unable to fire along such a chain.
    fn text_at(&mut self, expr: &Expr, depth: usize) -> Performed<String> {
        let value = self.evaluate(expr, depth)?;
        value
            .text()
            .ok_or_else(|| Unperformed::new(format!("a {} inside a string", value.type_name())))
    }

    fn evaluate(&mut self, expr: &Expr, depth: usize) -> Performed<WdlValue> {
        self.budget.spend()?;
        if depth >= MAX_EXPRESSION_DEPTH {
            return Err(Unperformed::new("an expression nested deeper than one run may"));
        }
        let next = depth + 1;
        // Every value this produces is charged against what the whole performance may hold
        // ([`Budget::charge`]), so a definition cannot ask this process for more memory
        // than one run is allowed however few steps it takes to ask.
        let value = self.produce(expr, next)?;
        self.budget.charge(value_bytes(&value))?;
        Ok(value)
    }

    /// The value `expr` produces, before it is charged against the budget.
    fn produce(&mut self, expr: &Expr, next: usize) -> Performed<WdlValue> {
        match expr {
            Expr::Literal(literal) => self.literal(literal, next),
            Expr::NameRef(reference) => {
                let name = reference.name();
                self.scope
                    .get(name.text())
                    .cloned()
                    .ok_or_else(|| Unperformed::new("a name declared nowhere above its use"))
            }
            Expr::Parenthesized(inner) => self.evaluate(&inner.expr(), next),
            Expr::If(conditional) => {
                let (condition, when_true, when_false) = conditional.exprs();
                match self.evaluate(&condition, next)? {
                    WdlValue::Boolean(true) => self.evaluate(&when_true, next),
                    WdlValue::Boolean(false) => self.evaluate(&when_false, next),
                    other => Err(Unperformed::new(format!(
                        "an if condition that is a {}",
                        other.type_name()
                    ))),
                }
            }
            Expr::LogicalNot(negated) => match self.evaluate(&negated.operand(), next)? {
                WdlValue::Boolean(flag) => Ok(WdlValue::Boolean(!flag)),
                other => Err(Unperformed::new(format!("a not of a {}", other.type_name()))),
            },
            Expr::Negation(negated) => match self.evaluate(&negated.operand(), next)? {
                WdlValue::Int(number) => number
                    .checked_neg()
                    .map(WdlValue::Int)
                    .ok_or_else(|| Unperformed::new("an integer past the range of one")),
                WdlValue::Float(number) => Ok(WdlValue::Float(-number)),
                other => Err(Unperformed::new(format!(
                    "a negation of a {}",
                    other.type_name()
                ))),
            },
            Expr::LogicalOr(operands) => {
                let (left, right) = operands.operands();
                // Short-circuiting is the language's own: the right operand of an `||`
                // whose left is true is never performed.
                match self.evaluate(&left, next)? {
                    WdlValue::Boolean(true) => Ok(WdlValue::Boolean(true)),
                    WdlValue::Boolean(false) => self.boolean(&right, next),
                    other => Err(Unperformed::new(format!("an or of a {}", other.type_name()))),
                }
            }
            Expr::LogicalAnd(operands) => {
                let (left, right) = operands.operands();
                match self.evaluate(&left, next)? {
                    WdlValue::Boolean(false) => Ok(WdlValue::Boolean(false)),
                    WdlValue::Boolean(true) => self.boolean(&right, next),
                    other => Err(Unperformed::new(format!(
                        "an and of a {}",
                        other.type_name()
                    ))),
                }
            }
            Expr::Equality(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                Ok(WdlValue::Boolean(equal(&left, &right)))
            }
            Expr::Inequality(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                Ok(WdlValue::Boolean(!equal(&left, &right)))
            }
            Expr::Less(operands) => self.compare(&operands.operands(), next, |ordering| {
                ordering == ::std::cmp::Ordering::Less
            }),
            Expr::LessEqual(operands) => self.compare(&operands.operands(), next, |ordering| {
                ordering != ::std::cmp::Ordering::Greater
            }),
            Expr::Greater(operands) => self.compare(&operands.operands(), next, |ordering| {
                ordering == ::std::cmp::Ordering::Greater
            }),
            Expr::GreaterEqual(operands) => self.compare(&operands.operands(), next, |ordering| {
                ordering != ::std::cmp::Ordering::Less
            }),
            Expr::Addition(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                add(&left, &right)
            }
            Expr::Subtraction(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                arithmetic(&left, &right, Operator::Subtract)
            }
            Expr::Multiplication(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                arithmetic(&left, &right, Operator::Multiply)
            }
            Expr::Division(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                arithmetic(&left, &right, Operator::Divide)
            }
            Expr::Modulo(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                arithmetic(&left, &right, Operator::Modulo)
            }
            Expr::Exponentiation(operands) => {
                let (left, right) = self.pair(&operands.operands(), next)?;
                arithmetic(&left, &right, Operator::Exponentiate)
            }
            Expr::Index(operands) => {
                let (collection, index) = self.pair(&operands.operands(), next)?;
                index_into(&collection, &index)
            }
            Expr::Access(access) => {
                let (operand, member) = access.operands();
                let value = self.evaluate(&operand, next)?;
                member_of(&value, member.text())
            }
            Expr::Call(call) => {
                let target = call.target();
                let mut arguments = Vec::new();
                for argument in call.arguments() {
                    arguments.push(self.evaluate(&argument, next)?);
                }
                self.function(target.text(), arguments)
            }
        }
    }

    /// `expr`, which has to be a `Boolean`.
    fn boolean(&mut self, expr: &Expr, depth: usize) -> Performed<WdlValue> {
        match self.evaluate(expr, depth)? {
            flag @ WdlValue::Boolean(_) => Ok(flag),
            other => Err(Unperformed::new(format!(
                "a logical operand that is a {}",
                other.type_name()
            ))),
        }
    }

    /// Both operands of a binary expression.
    fn pair(&mut self, operands: &(Expr, Expr), depth: usize) -> Performed<(WdlValue, WdlValue)> {
        let left = self.evaluate(&operands.0, depth)?;
        let right = self.evaluate(&operands.1, depth)?;
        Ok((left, right))
    }

    /// One of the four ordering comparisons, which `kept` selects between.
    fn compare(
        &mut self,
        operands: &(Expr, Expr),
        depth: usize,
        kept: impl Fn(::std::cmp::Ordering) -> bool,
    ) -> Performed<WdlValue> {
        let (left, right) = self.pair(operands, depth)?;
        let ordering = order(&left, &right).ok_or_else(|| {
            Unperformed::new(format!(
                "a comparison of a {} with a {}",
                left.type_name(),
                right.type_name()
            ))
        })?;
        Ok(WdlValue::Boolean(kept(ordering)))
    }

    fn literal(&mut self, literal: &LiteralExpr, depth: usize) -> Performed<WdlValue> {
        // Checked at the top of EVERY recursive helper of this module, not only in
        // [`Self::evaluate`]: the cycle a string literal, its placeholder and that
        // placeholder's own option string make is one native stack frame per level, so each
        // hop of it counts a level ([`MAX_EXPRESSION_DEPTH`]) and the guard fires along it.
        if depth >= MAX_EXPRESSION_DEPTH {
            return Err(Unperformed::new("an expression nested deeper than one run may"));
        }
        match literal {
            LiteralExpr::Boolean(value) => Ok(WdlValue::Boolean(value.value())),
            LiteralExpr::Integer(value) => value
                .value()
                .map(WdlValue::Int)
                .ok_or_else(|| Unperformed::new("an integer past the range of one")),
            LiteralExpr::Float(value) => value
                .value()
                .map(WdlValue::Float)
                .ok_or_else(|| Unperformed::new("a float past the range of one")),
            LiteralExpr::String(value) => {
                let mut text_of = String::new();
                for part in value.parts() {
                    self.budget.spend()?;
                    match part {
                        StringPart::Text(literal) => literal.unescape_to(&mut text_of),
                        StringPart::Placeholder(placeholder) => {
                            let text = self.placeholder(&placeholder, depth + 1)?;
                            self.budget.charge(text.len())?;
                            text_of.push_str(&text);
                        }
                    }
                }
                Ok(WdlValue::String(text_of))
            }
            LiteralExpr::Array(value) => {
                let mut elements = Vec::new();
                for element in value.elements() {
                    elements.push(self.evaluate(&element, depth)?);
                }
                Ok(WdlValue::Array(elements))
            }
            LiteralExpr::Pair(value) => {
                let (left, right) = value.exprs();
                let left = self.evaluate(&left, depth)?;
                let right = self.evaluate(&right, depth)?;
                Ok(WdlValue::Pair(Box::new(left), Box::new(right)))
            }
            LiteralExpr::Map(value) => {
                let mut entries = Vec::new();
                for item in value.items() {
                    let (key, item) = item.key_value();
                    let key = self.evaluate(&key, depth)?;
                    let item = self.evaluate(&item, depth)?;
                    entries.push((key, item));
                }
                Ok(WdlValue::Map(entries))
            }
            LiteralExpr::Object(value) => {
                let mut members = BTreeMap::new();
                for item in value.items() {
                    let (name, item) = item.name_value();
                    let item = self.evaluate(&item, depth)?;
                    members.insert(name.text().to_string(), item);
                }
                Ok(WdlValue::Object(members))
            }
            LiteralExpr::Struct(value) => {
                let mut members = BTreeMap::new();
                for item in value.items() {
                    let (name, item) = item.name_value();
                    let item = self.evaluate(&item, depth)?;
                    members.insert(name.text().to_string(), item);
                }
                Ok(WdlValue::Object(members))
            }
            LiteralExpr::None(_) => Ok(WdlValue::None),
            LiteralExpr::Hints(_) => Err(Unperformed::new("a hints literal")),
            LiteralExpr::Input(_) => Err(Unperformed::new("an input literal")),
            LiteralExpr::Output(_) => Err(Unperformed::new("an output literal")),
        }
    }

    /// The TEXT one placeholder of a task's COMMAND substitutes.
    ///
    /// The entry point for a command's placeholders, which are siblings of each other rather
    /// than nested, so each one's nesting is counted from here — no caller supplies a depth,
    /// so none can restart the count.
    pub fn command_placeholder(
        &mut self,
        placeholder: &::wdl_ast::v1::Placeholder,
    ) -> Performed<String> {
        self.placeholder(placeholder, 0)
    }

    /// The text ONE placeholder substitutes, under the option it carries, `depth` levels
    /// into the expression it sits in.
    ///
    /// The three options the language declares: `sep`, which joins an array's elements with
    /// a separator; `default`, which supplies the text for an expression that is the absent
    /// value; and `true`/`false`, which selects between two texts on a boolean. Each option
    /// carries a string literal of its own, which may carry a placeholder of its own — so
    /// every hop below counts a level and the guard above fires along that chain.
    fn placeholder(
        &mut self,
        placeholder: &::wdl_ast::v1::Placeholder,
        depth: usize,
    ) -> Performed<String> {
        self.budget.spend()?;
        if depth >= MAX_EXPRESSION_DEPTH {
            return Err(Unperformed::new("an expression nested deeper than one run may"));
        }
        let depth = depth + 1;
        let expr = placeholder.expr();
        match placeholder.option() {
            None => self.text_at(&expr, depth),
            Some(PlaceholderOption::Sep(option)) => {
                let separator = self.literal_text(&option.separator(), depth)?;
                match self.evaluate(&expr, depth)? {
                    WdlValue::Array(elements) => {
                        let mut texts = Vec::with_capacity(elements.len());
                        for element in &elements {
                            texts.push(element.text().ok_or_else(|| {
                                Unperformed::new(format!(
                                    "a sep of a {}",
                                    element.type_name()
                                ))
                            })?);
                        }
                        self.joined(&texts, &separator)
                    }
                    other => Err(Unperformed::new(format!(
                        "a sep of a {}",
                        other.type_name()
                    ))),
                }
            }
            Some(PlaceholderOption::Default(option)) => {
                let value = self.evaluate(&expr, depth)?;
                if value.is_none() {
                    return self.literal_text(&option.value(), depth);
                }
                value.text().ok_or_else(|| {
                    Unperformed::new(format!("a default of a {}", value.type_name()))
                })
            }
            Some(PlaceholderOption::TrueFalse(option)) => {
                let (when_true, when_false) = option.values();
                match self.evaluate(&expr, depth)? {
                    WdlValue::Boolean(true) => self.literal_text(&when_true, depth),
                    WdlValue::Boolean(false) => self.literal_text(&when_false, depth),
                    other => Err(Unperformed::new(format!(
                        "a true/false of a {}",
                        other.type_name()
                    ))),
                }
            }
        }
    }

    /// The text of a string literal an option carries, `depth` levels into the expression
    /// the placeholder carrying it sits in.
    ///
    /// The literal is reached HERE rather than through [`Self::evaluate`], so the two things
    /// `evaluate` does for every other value are done here: the level is counted, and the
    /// text it produced is charged against what the whole performance may hold.
    fn literal_text(
        &mut self,
        literal: &::wdl_ast::v1::LiteralString,
        depth: usize,
    ) -> Performed<String> {
        if depth >= MAX_EXPRESSION_DEPTH {
            return Err(Unperformed::new("an expression nested deeper than one run may"));
        }
        let value = self.literal(&LiteralExpr::String(literal.clone()), depth + 1)?;
        let text = value
            .text()
            .ok_or_else(|| Unperformed::new("a placeholder option that is not text"))?;
        self.budget.charge(text.len())?;
        Ok(text)
    }

    /// The text joining `texts` with `separator` makes — CHARGED against what the whole
    /// performance may hold before it is allocated, because what one join materialises is
    /// the sum of its parts rather than any one of them.
    fn joined(&mut self, texts: &[String], separator: &str) -> Performed<String> {
        let bytes = texts
            .iter()
            .map(String::len)
            .sum::<usize>()
            .saturating_add(separator.len().saturating_mul(texts.len().saturating_sub(1)));
        self.budget.charge(bytes)?;
        Ok(texts.join(separator))
    }

    /// One standard library call.
    fn function(&mut self, name: &str, arguments: Vec<WdlValue>) -> Performed<WdlValue> {
        let unperformed = || Unperformed::new(format!("the function {name}"));
        let argument = |at: usize| -> Performed<&WdlValue> {
            arguments.get(at).ok_or_else(|| {
                Unperformed::new(format!("the function {name} with too few arguments"))
            })
        };
        match name {
            "defined" => Ok(WdlValue::Boolean(!argument(0)?.is_none())),
            "select_first" => match argument(0)? {
                WdlValue::Array(elements) => elements
                    .iter()
                    .find(|element| !element.is_none())
                    .cloned()
                    .ok_or_else(|| Unperformed::new("a select_first over nothing defined")),
                _ => Err(unperformed()),
            },
            "select_all" => match argument(0)? {
                WdlValue::Array(elements) => Ok(WdlValue::Array(
                    elements
                        .iter()
                        .filter(|element| !element.is_none())
                        .cloned()
                        .collect(),
                )),
                _ => Err(unperformed()),
            },
            "length" => match argument(0)? {
                WdlValue::Array(elements) => Ok(WdlValue::Int(elements.len() as i64)),
                WdlValue::Map(entries) => Ok(WdlValue::Int(entries.len() as i64)),
                WdlValue::Object(members) => Ok(WdlValue::Int(members.len() as i64)),
                WdlValue::String(text) => Ok(WdlValue::Int(text.chars().count() as i64)),
                _ => Err(unperformed()),
            },
            "basename" => {
                let path = argument(0)?.text().ok_or_else(unperformed)?;
                let base = path.rsplit('/').next().unwrap_or(&path).to_string();
                match arguments.get(1).and_then(WdlValue::text) {
                    Some(suffix) => Ok(WdlValue::String(
                        base.strip_suffix(&suffix).unwrap_or(&base).to_string(),
                    )),
                    None => Ok(WdlValue::String(base)),
                }
            }
            "floor" => Ok(WdlValue::Int(number(argument(0)?)?.floor() as i64)),
            "ceil" => Ok(WdlValue::Int(number(argument(0)?)?.ceil() as i64)),
            "round" => Ok(WdlValue::Int(number(argument(0)?)?.round() as i64)),
            "min" | "max" => {
                let left = argument(0)?.clone();
                let right = argument(1)?.clone();
                let ordering = order(&left, &right).ok_or_else(unperformed)?;
                let keep_left = if name == "min" {
                    ordering != ::std::cmp::Ordering::Greater
                } else {
                    ordering != ::std::cmp::Ordering::Less
                };
                Ok(if keep_left { left } else { right })
            }
            "sep" => {
                let separator = argument(0)?.text().ok_or_else(unperformed)?;
                match argument(1)? {
                    WdlValue::Array(elements) => {
                        let mut texts = Vec::with_capacity(elements.len());
                        for element in elements {
                            texts.push(element.text().ok_or_else(unperformed)?);
                        }
                        let joined = self.joined(&texts, &separator)?;
                        Ok(WdlValue::String(joined))
                    }
                    _ => Err(unperformed()),
                }
            }
            "range" => match argument(0)? {
                WdlValue::Int(count) if *count >= 0 && *count <= MAX_RANGE_LENGTH => Ok(
                    WdlValue::Array((0..*count).map(WdlValue::Int).collect()),
                ),
                _ => Err(unperformed()),
            },
            "stdout" => Ok(WdlValue::String(TASK_STDOUT_PATH.to_string())),
            "stderr" => Ok(WdlValue::String(TASK_STDERR_PATH.to_string())),
            "read_string" | "read_lines" | "read_int" | "read_float" | "read_boolean"
            | "read_json" => {
                let path = argument(0)?.text().ok_or_else(unperformed)?;
                let text = self
                    .files
                    .and_then(|files| files.read(&path))
                    .ok_or_else(|| {
                        Unperformed::new("a read of a file the command left nowhere")
                    })?
                    .to_string();
                read_as(name, &text).ok_or_else(|| {
                    Unperformed::new(format!("a {name} of what the command wrote"))
                })
            }
            _ => Err(unperformed()),
        }
    }
}

/// The most elements `range` produces, so a declaration cannot ask this process for an
/// unbounded array. The EMULATOR's number.
pub const MAX_RANGE_LENGTH: i64 = 4_096;

/// What one of the `read_*` functions makes of the text a file holds.
///
/// Each is the language's own reading: the whole text with one trailing newline removed, the
/// lines of it, the number or boolean it spells, or the JSON value it carries.
fn read_as(name: &str, text: &str) -> Option<WdlValue> {
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    match name {
        "read_string" => Some(WdlValue::String(trimmed.to_string())),
        "read_lines" => Some(WdlValue::Array(
            trimmed
                .split('\n')
                .map(|line| WdlValue::String(line.to_string()))
                .collect(),
        )),
        "read_int" => trimmed.trim().parse().ok().map(WdlValue::Int),
        "read_float" => trimmed.trim().parse().ok().map(WdlValue::Float),
        "read_boolean" => match trimmed.trim() {
            "true" => Some(WdlValue::Boolean(true)),
            "false" => Some(WdlValue::Boolean(false)),
            _ => None,
        },
        "read_json" => ::serde_json::from_str::<::serde_json::Value>(trimmed)
            .ok()
            .map(|value| WdlValue::from_json(&value)),
        _ => None,
    }
}

/// A numeric value as a float, for the rounding functions.
fn number(value: &WdlValue) -> Performed<f64> {
    match value {
        WdlValue::Int(number) => Ok(*number as f64),
        WdlValue::Float(number) => Ok(*number),
        other => Err(Unperformed::new(format!(
            "a rounding of a {}",
            other.type_name()
        ))),
    }
}

/// Which arithmetic an operator performs.
#[derive(Debug, Clone, Copy)]
enum Operator {
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Exponentiate,
}

/// `left + right`: the language's addition, which is numeric for numbers and CONCATENATION
/// when either side is a string — the form a command line is built with.
fn add(left: &WdlValue, right: &WdlValue) -> Performed<WdlValue> {
    if let (WdlValue::Int(left), WdlValue::Int(right)) = (left, right) {
        return left
            .checked_add(*right)
            .map(WdlValue::Int)
            .ok_or_else(|| Unperformed::new("an integer past the range of one"));
    }
    if let (Some(left), Some(right)) = (float_of(left), float_of(right)) {
        return Ok(WdlValue::Float(left + right));
    }
    match (left.text(), right.text()) {
        (Some(left), Some(right)) => Ok(WdlValue::String(format!("{left}{right}"))),
        _ => Err(Unperformed::new(format!(
            "an addition of a {} and a {}",
            left.type_name(),
            right.type_name()
        ))),
    }
}

/// The other four arithmetic operators, which are numeric only.
///
/// Integer division truncates and integer exponentiation stays an integer, which is what the
/// language states for two `Int` operands; any `Float` operand makes the result a `Float`.
fn arithmetic(left: &WdlValue, right: &WdlValue, operator: Operator) -> Performed<WdlValue> {
    let overflow = || Unperformed::new("an integer past the range of one");
    if let (WdlValue::Int(left), WdlValue::Int(right)) = (left, right) {
        let (left, right) = (*left, *right);
        return match operator {
            Operator::Subtract => left.checked_sub(right).map(WdlValue::Int).ok_or_else(overflow),
            Operator::Multiply => left.checked_mul(right).map(WdlValue::Int).ok_or_else(overflow),
            Operator::Divide => left
                .checked_div(right)
                .map(WdlValue::Int)
                .ok_or_else(|| Unperformed::new("a division by zero")),
            Operator::Modulo => left
                .checked_rem(right)
                .map(WdlValue::Int)
                .ok_or_else(|| Unperformed::new("a division by zero")),
            Operator::Exponentiate => u32::try_from(right)
                .ok()
                .and_then(|exponent| left.checked_pow(exponent))
                .map(WdlValue::Int)
                .ok_or_else(overflow),
        };
    }
    match (float_of(left), float_of(right)) {
        (Some(left), Some(right)) => match operator {
            Operator::Subtract => Ok(WdlValue::Float(left - right)),
            Operator::Multiply => Ok(WdlValue::Float(left * right)),
            Operator::Divide if right == 0.0 => Err(Unperformed::new("a division by zero")),
            Operator::Divide => Ok(WdlValue::Float(left / right)),
            Operator::Modulo if right == 0.0 => Err(Unperformed::new("a division by zero")),
            Operator::Modulo => Ok(WdlValue::Float(left % right)),
            Operator::Exponentiate => Ok(WdlValue::Float(left.powf(right))),
        },
        _ => Err(Unperformed::new(format!(
            "an arithmetic operand that is a {}",
            left.type_name()
        ))),
    }
}

/// A number as a float, which is what mixing an `Int` with a `Float` produces.
fn float_of(value: &WdlValue) -> Option<f64> {
    match value {
        WdlValue::Int(number) => Some(*number as f64),
        WdlValue::Float(number) => Some(*number),
        _ => None,
    }
}

/// Whether two values are the language's `==`: structural, with an `Int` comparing equal to
/// the `Float` of the same number, as the coercion between them states.
fn equal(left: &WdlValue, right: &WdlValue) -> bool {
    match (left, right) {
        (WdlValue::Int(_) | WdlValue::Float(_), WdlValue::Int(_) | WdlValue::Float(_)) => {
            float_of(left) == float_of(right)
        }
        _ => left == right,
    }
}

/// How two values order, for the four comparison operators and for `min`/`max`.
///
/// `None` for a pair the language states no ordering of, which is every pair that is not two
/// numbers, two strings or two booleans.
fn order(left: &WdlValue, right: &WdlValue) -> Option<::std::cmp::Ordering> {
    match (left, right) {
        (WdlValue::Int(left), WdlValue::Int(right)) => Some(left.cmp(right)),
        (WdlValue::Int(_) | WdlValue::Float(_), WdlValue::Int(_) | WdlValue::Float(_)) => {
            float_of(left)?.partial_cmp(&float_of(right)?)
        }
        (WdlValue::String(left), WdlValue::String(right)) => Some(left.cmp(right)),
        (WdlValue::Boolean(left), WdlValue::Boolean(right)) => Some(left.cmp(right)),
        _ => None,
    }
}

/// `collection[index]`: an array by position, a map by key.
fn index_into(collection: &WdlValue, index: &WdlValue) -> Performed<WdlValue> {
    match (collection, index) {
        (WdlValue::Array(elements), WdlValue::Int(at)) => usize::try_from(*at)
            .ok()
            .and_then(|at| elements.get(at))
            .cloned()
            .ok_or_else(|| Unperformed::new("an index outside the array")),
        (WdlValue::Map(entries), key) => entries
            .iter()
            .find(|(candidate, _)| equal(candidate, key))
            .map(|(_, value)| value.clone())
            .ok_or_else(|| Unperformed::new("a map key the map does not carry")),
        _ => Err(Unperformed::new(format!(
            "an index of a {}",
            collection.type_name()
        ))),
    }
}

/// `value.member`: a struct or object member, a pair's `left`/`right`, and the outputs of a
/// call, which a workflow reads by the call's own name.
fn member_of(value: &WdlValue, member: &str) -> Performed<WdlValue> {
    match (value, member) {
        (WdlValue::Object(members), _) => members
            .get(member)
            .cloned()
            .ok_or_else(|| Unperformed::new("a member the value does not carry")),
        (WdlValue::Pair(left, _), "left") => Ok(left.as_ref().clone()),
        (WdlValue::Pair(_, right), "right") => Ok(right.as_ref().clone()),
        _ => Err(Unperformed::new(format!(
            "a member of a {}",
            value.type_name()
        ))),
    }
}
