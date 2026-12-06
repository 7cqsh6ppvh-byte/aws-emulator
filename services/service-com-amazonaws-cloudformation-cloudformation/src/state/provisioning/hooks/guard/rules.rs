// SPDX-License-Identifier: CC0-1.0

//! The CLOUDFORMATION GUARD RULE LANGUAGE: reading a Hook's rule set and evaluating it over the
//! document a stack operation deploys.
//!
//! ## Why this is written here
//!
//! A Guard Hook's verdict is what running its rule set says, so the rule set has to be
//! EVALUATED — and its language is AWS's own policy-as-code DSL. The one maintained
//! implementation of that DSL is AWS's `cfn-guard` crate, and this project cannot ship it: its
//! `colored` dependency is MPL-2.0, which the license policy does not allow and which cannot be
//! changed from here, and its 3.x line resolves `quick-xml 0.30` (RUSTSEC-2026-0194) while its
//! 2.x line resolves `lexical-core 0.7.6` (RUSTSEC-2023-0086) — so no released version and no
//! feature set clears both gates (the crate declares no features, so `default-features = false`
//! removes nothing). No other crate in the registry implements the language. The reader and
//! evaluator are therefore this crate's own, and because they read text a CLIENT staged they are
//! BOUNDED throughout ([`MAX_TOKENS`], [`MAX_NESTING`], [`MAX_STEPS`], [`MAX_RESOLVED`], and the
//! size bound its caller applies to the object itself).
//!
//! Nothing here guesses. A rule set this reader cannot read is reported as a rule set that could
//! not be evaluated, which is the Hook's modelled `HOOK_FAILED` — "the Hook encountered an error
//! during execution" — and never a pass: no verdict is produced for an evaluation that did not
//! happen.
//!
//! ## The language this reads
//!
//! The clause forms a Guard rule set is written in, as the Guard documentation states them:
//!
//! ```text
//! let <name> = <query>                      a named query, evaluated against the document
//! rule <name> [when <conjunction>] { ... }   a named rule, with an optional guard condition
//! <query> { <conjunction> }                  a block: the conjunction holds for each match
//! <query> <test>                             a clause about every value the query resolves to
//! <clause> or <clause>                       a disjunction; a line break alone is a conjunction
//! not <unit>, ( <conjunction> )              negation and grouping
//! ```
//!
//! A query walks the document: `Resources.*` is every value of a map or list,
//! `Properties.KmsMasterKeyId` a path, `[ <conjunction> ]` a filter keeping the values the
//! conjunction holds for, `[ <index> ]` one element of a list, and `%name` the values a `let`
//! bound. A test is `exists`, `not exists`, `empty`, `!empty`, a comparison (`==`, `!=`, `>`,
//! `>=`, `<`, `<=`) against a literal or another variable, `in [ ... ]`, or nothing at all —
//! which asks for the value itself to be present and true.
//!
//! A rule whose `when` condition does not hold is SKIPPED, and so is a block whose query matches
//! nothing: neither says anything about the document. A rule set whose rules all pass or skip
//! leaves nothing to report, which is the target ADMITTED; one with a rule that fails reports
//! that rule, which is the target REFUSED.
//!
//! ## What a template may spell
//!
//! A CloudFormation template may spell a scalar as TEXT — `"true"` for a boolean, `"30"` for a
//! number — so a comparison holds when the two sides are the same value however it is spelled
//! ([`same_scalar`]). That is a property of the documents these rules are written about, not a
//! looseness in the language.

use std::collections::BTreeMap;

use serde_json::Value;

/// How many TOKENS one rule set may be read as.
///
/// The rule set is text a client staged, so the reader is bounded before it allocates anything
/// per token: a document past this is one this evaluation did not read, reported as a rule set
/// that could not be evaluated. A bound on this reader rather than a documented quota.
pub(super) const MAX_TOKENS: usize = 20_000;

/// How deeply a rule set may NEST — blocks, filters, groups and negations.
///
/// The reader is recursive over the GRAMMAR, so the depth a client's text can drive is bounded
/// here, well below any stack this process has: a rule set nested past this is one it did not
/// read.
pub(super) const MAX_NESTING: usize = 16;

/// How much WORK one evaluation may cost, counted in steps: one per node evaluated, and one
/// per value a query step reads and one per value it produces.
///
/// What a rule set makes an evaluation cost is the CLIENT's choice — a filter over every value
/// of a large document, applied by every rule — so the evaluation is bounded by a budget rather
/// than by the clock: an evaluation that spends it is abandoned and reported as one that could
/// not be carried out. A budget is a bound this code can enforce itself, which a wall-clock
/// deadline around work nothing can interrupt is not.
///
/// A step costs a bounded amount of MEMORY as well as a bounded amount of time, which is what
/// makes counting steps a bound on the work: a resolved value is a REFERENCE into the document
/// the evaluation was handed ([`Run::resolve`] copies no part of it), so the whole evaluation
/// holds at most one pointer per resolved value beside the document itself.
pub(super) const MAX_STEPS: u64 = 200_000;

/// How many values one query step may resolve to, so one step cannot hold references to an
/// unbounded part of the document.
pub(super) const MAX_RESOLVED: usize = 10_000;

/// How many values ALL the `let` bindings of one rule set may hold between them.
///
/// A binding outlives the statement that made it, so the bindings are the one thing an
/// evaluation retains: this bounds that retention in aggregate, beside [`MAX_RESOLVED`], which
/// bounds one step of one of them.
pub(super) const MAX_BOUND_VALUES: usize = 50_000;

/// How many statements one rule set may state, so the reader cannot be made to hold an
/// unbounded number of them (its tokens bound this too; the count is stated in its own right).
pub(super) const MAX_STATEMENTS: usize = 1_000;

/// How many values one `in` list may state.
///
/// A membership test costs one comparison per value resolved per literal stated, so the list is
/// bounded in its own right beside [`MAX_RESOLVED`] — and the product of the two is charged to
/// the budget ([`Run::tested`]), so neither factor can make a test cost more than it is charged
/// for.
pub(super) const MAX_LITERALS: usize = 256;

/// What one evaluation of a rule set found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Report {
    /// The names of the rules the document did NOT satisfy, in the order the rule set states
    /// them.
    pub(super) failed: Vec<String>,
    /// How many rules were evaluated at all — a rule whose `when` condition did not hold is not
    /// one of them.
    pub(super) evaluated: usize,
}

/// Evaluate `rule_set` over `data`, or answer the diagnostic of a rule set this could not
/// evaluate.
///
/// `Err` is "no verdict": the text could not be read as a rule set, or the evaluation spent its
/// budget. Its caller reports that as the Hook's own failure rather than as anything about the
/// target.
pub(super) fn evaluate(rule_set: &str, data: &Value) -> Result<Report, String> {
    let statements = parse(&tokens_of(rule_set)?)?;
    let mut run = Run {
        vars: BTreeMap::new(),
        steps: 0,
        bound: 0,
    };
    let mut report = Report::default();
    for statement in &statements {
        match statement {
            Statement::Let { name, query } => {
                let resolved = run.resolve(query, data)?;
                // A binding outlives the statement that made it, so what every binding holds
                // between them is bounded in aggregate as well as per step.
                run.bound = run.bound.saturating_add(resolved.len());
                if run.bound > MAX_BOUND_VALUES {
                    return Err(format!(
                        "the rule set binds more than {MAX_BOUND_VALUES} values"
                    ));
                }
                run.vars.insert(name.clone(), resolved);
            }
            Statement::Rule { name, when, body } => {
                if let Some(condition) = when {
                    // "when <condition>": a rule whose condition does not hold is SKIPPED, and
                    // says nothing about the document.
                    if run.check(condition, data)? != Status::Pass {
                        continue;
                    }
                }
                report.evaluated += 1;
                if run.check(body, data)? == Status::Fail {
                    report.failed.push(name.clone());
                }
            }
        }
    }
    Ok(report)
}

/// What a rule set says: the named queries it binds, and the rules it states.
#[derive(Debug, Clone, PartialEq)]
enum Statement {
    Let { name: String, query: Query },
    Rule {
        name: String,
        when: Option<Node>,
        body: Node,
    },
}

/// One node of a rule's body: a clause about a query, a block scoping one, or the two ways
/// clauses combine.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Clause { query: Query, test: Test },
    Block { query: Query, body: Box<Node> },
    /// A conjunction: every node holds.
    All(Vec<Node>),
    /// A disjunction (`or`): one of them holds.
    Any(Vec<Node>),
    Not(Box<Node>),
}

/// A query: where it starts, and the steps that walk the document from there.
#[derive(Debug, Clone, PartialEq)]
struct Query {
    root: Root,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
enum Root {
    /// The value in SCOPE: the document itself at the top level, and the block's own value
    /// inside a block.
    Scope,
    /// The values a `let` bound.
    Var(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Key(String),
    /// `*`: every value of a map, every element of a list.
    Wildcard,
    Index(usize),
    /// `[ <conjunction> ]`: keep the values the conjunction holds for.
    Filter(Box<Node>),
}

/// What a clause asks of the values its query resolved to.
#[derive(Debug, Clone, PartialEq)]
enum Test {
    Exists,
    NotExists,
    Empty,
    NotEmpty,
    Compare(Comparison, Literal),
    In(Vec<Literal>),
    /// No test at all: the value itself has to be there and be true.
    Present,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Debug, Clone, PartialEq)]
enum Literal {
    Text(String),
    Number(f64),
    Bool(bool),
    Null,
    Var(String),
}

/// What evaluating a node said about the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Pass,
    Fail,
    /// Nothing to say: a block whose query matched nothing.
    Skip,
}

// ---------------------------------------------------------------------------------------------
// Reading the text
// ---------------------------------------------------------------------------------------------

/// One token of a rule set. A LINE BREAK is one: a break between clauses is a conjunction, which
/// is what makes the language's blocks read as they do.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Name(String),
    Var(String),
    Text(String),
    Number(f64),
    Eq,
    Ne,
    Ge,
    Le,
    Gt,
    Lt,
    Assign,
    Bang,
    Dot,
    Star,
    Comma,
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    OpenParen,
    CloseParen,
    Break,
}

/// The tokens `rule_set` is written in, or the diagnostic of text this reader cannot read.
///
/// Bounded by [`MAX_TOKENS`], and iterative over the characters: nothing here recurses on
/// anything a client wrote.
fn tokens_of(rule_set: &str) -> Result<Vec<Token>, String> {
    let mut tokens: Vec<Token> = Vec::new();
    let characters: Vec<char> = rule_set.chars().collect();
    let mut at = 0;
    while at < characters.len() {
        if tokens.len() >= MAX_TOKENS {
            return Err(format!("the rule set states more than {MAX_TOKENS} tokens"));
        }
        let character = characters[at];
        match character {
            // A comment runs to the end of its line.
            '#' => {
                while at < characters.len() && characters[at] != '\n' {
                    at += 1;
                }
            }
            '\n' => {
                // Consecutive breaks state one conjunction, not several.
                if tokens.last() != Some(&Token::Break) {
                    tokens.push(Token::Break);
                }
                at += 1;
            }
            ' ' | '\t' | '\r' => at += 1,
            '\'' | '"' => {
                let (text, next) = quoted(&characters, at)?;
                tokens.push(Token::Text(text));
                at = next;
            }
            '%' => {
                let (name, next) = name_at(&characters, at + 1);
                if name.is_empty() {
                    return Err("a % names no variable".to_string());
                }
                tokens.push(Token::Var(name));
                at = next;
            }
            '=' if characters.get(at + 1) == Some(&'=') => {
                tokens.push(Token::Eq);
                at += 2;
            }
            '=' => {
                tokens.push(Token::Assign);
                at += 1;
            }
            '!' if characters.get(at + 1) == Some(&'=') => {
                tokens.push(Token::Ne);
                at += 2;
            }
            '!' => {
                tokens.push(Token::Bang);
                at += 1;
            }
            '>' if characters.get(at + 1) == Some(&'=') => {
                tokens.push(Token::Ge);
                at += 2;
            }
            '>' => {
                tokens.push(Token::Gt);
                at += 1;
            }
            '<' if characters.get(at + 1) == Some(&'=') => {
                tokens.push(Token::Le);
                at += 2;
            }
            '<' => {
                tokens.push(Token::Lt);
                at += 1;
            }
            '.' => {
                tokens.push(Token::Dot);
                at += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                at += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                at += 1;
            }
            '{' => {
                tokens.push(Token::OpenBrace);
                at += 1;
            }
            '}' => {
                tokens.push(Token::CloseBrace);
                at += 1;
            }
            '[' => {
                tokens.push(Token::OpenBracket);
                at += 1;
            }
            ']' => {
                tokens.push(Token::CloseBracket);
                at += 1;
            }
            '(' => {
                tokens.push(Token::OpenParen);
                at += 1;
            }
            ')' => {
                tokens.push(Token::CloseParen);
                at += 1;
            }
            _ if character.is_ascii_digit() || character == '-' => {
                let (number, next) = number_at(&characters, at)?;
                tokens.push(Token::Number(number));
                at = next;
            }
            _ if is_name_character(character) => {
                let (name, next) = name_at(&characters, at);
                tokens.push(Token::Name(name));
                at = next;
            }
            other => return Err(format!("the rule set states {other:?}, which is no token")),
        }
    }
    Ok(tokens)
}

/// Whether `character` may be part of a name.
fn is_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_' || character == '-'
}

/// The name at `at`, and where it ends.
fn name_at(characters: &[char], at: usize) -> (String, usize) {
    let mut name = String::new();
    let mut next = at;
    while next < characters.len() && is_name_character(characters[next]) {
        name.push(characters[next]);
        next += 1;
    }
    (name, next)
}

/// The quoted text at `at`, and where it ends. Text that never closes is text this reader cannot
/// read.
fn quoted(characters: &[char], at: usize) -> Result<(String, usize), String> {
    let quote = characters[at];
    let mut text = String::new();
    let mut next = at + 1;
    while next < characters.len() {
        match characters[next] {
            // An escape carries the character after it, whatever it is.
            '\\' if next + 1 < characters.len() => {
                text.push(characters[next + 1]);
                next += 2;
            }
            closing if closing == quote => return Ok((text, next + 1)),
            other => {
                text.push(other);
                next += 1;
            }
        }
    }
    Err("the rule set states text that is never closed".to_string())
}

/// The number at `at`, and where it ends.
fn number_at(characters: &[char], at: usize) -> Result<(f64, usize), String> {
    let mut spelled = String::new();
    let mut next = at;
    if characters[next] == '-' {
        spelled.push('-');
        next += 1;
    }
    while next < characters.len() && (characters[next].is_ascii_digit() || characters[next] == '.')
    {
        spelled.push(characters[next]);
        next += 1;
    }
    match spelled.parse::<f64>() {
        Ok(number) => Ok((number, next)),
        Err(_) => Err(format!("{spelled:?} is no number")),
    }
}

// ---------------------------------------------------------------------------------------------
// Reading the grammar
// ---------------------------------------------------------------------------------------------

/// The reader's own position in the token stream, with the nesting it has entered.
struct Reader<'a> {
    tokens: &'a [Token],
    at: usize,
    depth: usize,
}

/// The statements `tokens` state, or the diagnostic of a rule set this reader cannot read.
fn parse(tokens: &[Token]) -> Result<Vec<Statement>, String> {
    let mut reader = Reader {
        tokens,
        at: 0,
        depth: 0,
    };
    let mut statements: Vec<Statement> = Vec::new();
    loop {
        reader.skip_breaks();
        let Some(token) = reader.peek().cloned() else {
            return Ok(statements);
        };
        if statements.len() >= MAX_STATEMENTS {
            return Err(format!(
                "the rule set states more than {MAX_STATEMENTS} statements"
            ));
        }
        match token {
            Token::Name(name) if name == "let" => {
                reader.at += 1;
                statements.push(reader.assignment()?);
            }
            Token::Name(name) if name == "rule" => {
                reader.at += 1;
                statements.push(reader.rule()?);
            }
            other => {
                return Err(format!(
                    "the rule set states {other:?} where a let or a rule belongs"
                ))
            }
        }
    }
}

impl Reader<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn skip_breaks(&mut self) {
        while self.peek() == Some(&Token::Break) {
            self.at += 1;
        }
    }

    /// The token after the breaks that follow the position, without moving.
    fn peek_past_breaks(&self) -> Option<&Token> {
        let mut at = self.at;
        while self.tokens.get(at) == Some(&Token::Break) {
            at += 1;
        }
        self.tokens.get(at)
    }

    fn take(&mut self, token: &Token) -> bool {
        if self.peek() == Some(token) {
            self.at += 1;
            return true;
        }
        false
    }

    fn expect(&mut self, token: &Token) -> Result<(), String> {
        if self.take(token) {
            return Ok(());
        }
        Err(format!(
            "the rule set states {:?} where {token:?} belongs",
            self.peek()
        ))
    }

    fn name(&mut self) -> Result<String, String> {
        match self.peek().cloned() {
            Some(Token::Name(name)) => {
                self.at += 1;
                Ok(name)
            }
            other => Err(format!("the rule set states {other:?} where a name belongs")),
        }
    }

    /// Enter one level of nesting, or refuse a rule set nested past [`MAX_NESTING`].
    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        match self.depth > MAX_NESTING {
            true => Err(format!("the rule set nests deeper than {MAX_NESTING}")),
            false => Ok(()),
        }
    }

    /// `let <name> = <query>`.
    fn assignment(&mut self) -> Result<Statement, String> {
        let name = self.name()?;
        self.expect(&Token::Assign)?;
        let query = self.query()?;
        Ok(Statement::Let { name, query })
    }

    /// `rule <name> [when <conjunction>] { <conjunction> }`.
    fn rule(&mut self) -> Result<Statement, String> {
        let name = self.name()?;
        let when = match self.peek() {
            Some(Token::Name(keyword)) if keyword == "when" => {
                self.at += 1;
                // The condition ends at the rule's own body, so a `{` closes it rather than
                // opening a block: a condition states clauses about the document.
                Some(self.conjunction(true)?)
            }
            _ => None,
        };
        self.expect(&Token::OpenBrace)?;
        let body = self.conjunction(false)?;
        self.expect(&Token::CloseBrace)?;
        Ok(Statement::Rule { name, when, body })
    }

    /// A conjunction: the disjunctions a line break separates. `stops_at_brace` is a conjunction
    /// read as a rule's `when` condition.
    fn conjunction(&mut self, stops_at_brace: bool) -> Result<Node, String> {
        self.deeper()?;
        let mut nodes: Vec<Node> = Vec::new();
        loop {
            self.skip_breaks();
            match self.peek() {
                None | Some(Token::CloseBrace) | Some(Token::CloseBracket)
                | Some(Token::CloseParen) => break,
                Some(Token::OpenBrace) if stops_at_brace => break,
                _ => {}
            }
            nodes.push(self.disjunction(stops_at_brace)?);
            if stops_at_brace && self.peek() == Some(&Token::OpenBrace) {
                break;
            }
        }
        self.depth -= 1;
        match nodes.len() {
            0 => Err("the rule set states a body with no clause in it".to_string()),
            1 => Ok(nodes.remove(0)),
            _ => Ok(Node::All(nodes)),
        }
    }

    /// A disjunction: the units `or` separates. A line break after `or` continues the
    /// disjunction, which is how a rule set spells one over several lines.
    fn disjunction(&mut self, stops_at_brace: bool) -> Result<Node, String> {
        self.deeper()?;
        let mut nodes = vec![self.unit(stops_at_brace)?];
        loop {
            let continues = matches!(
                self.peek_past_breaks(),
                Some(Token::Name(keyword)) if keyword == "or" || keyword == "OR"
            );
            if !continues {
                break;
            }
            self.skip_breaks();
            self.at += 1;
            self.skip_breaks();
            nodes.push(self.unit(stops_at_brace)?);
        }
        self.depth -= 1;
        match nodes.len() {
            1 => Ok(nodes.remove(0)),
            _ => Ok(Node::Any(nodes)),
        }
    }

    /// One unit: a group, a negation, a block, or a clause.
    fn unit(&mut self, stops_at_brace: bool) -> Result<Node, String> {
        self.deeper()?;
        let node = match self.peek().cloned() {
            Some(Token::OpenParen) => {
                self.at += 1;
                let node = self.conjunction(false)?;
                self.expect(&Token::CloseParen)?;
                node
            }
            Some(Token::Name(keyword)) if keyword == "not" || keyword == "NOT" => {
                // `not exists` is a TEST of the clause that follows, not a negation of it.
                match self.tokens.get(self.at + 1) {
                    Some(Token::Name(following)) if following == "exists" || following == "empty" => {
                        self.clause()?
                    }
                    _ => {
                        self.at += 1;
                        Node::Not(Box::new(self.unit(stops_at_brace)?))
                    }
                }
            }
            _ => {
                let query = self.query()?;
                match self.peek() {
                    Some(Token::OpenBrace) if !stops_at_brace => {
                        self.at += 1;
                        let body = self.conjunction(false)?;
                        self.expect(&Token::CloseBrace)?;
                        Node::Block {
                            query,
                            body: Box::new(body),
                        }
                    }
                    _ => Node::Clause {
                        test: self.test()?,
                        query,
                    },
                }
            }
        };
        self.depth -= 1;
        Ok(node)
    }

    /// A clause whose query starts with a `not` test — read by [`Self::unit`], which has already
    /// decided that is what it is.
    fn clause(&mut self) -> Result<Node, String> {
        let query = self.query()?;
        Ok(Node::Clause {
            test: self.test()?,
            query,
        })
    }

    /// A query: where it starts, and the steps that walk the document from there.
    fn query(&mut self) -> Result<Query, String> {
        self.deeper()?;
        let (root, mut steps) = match self.peek().cloned() {
            Some(Token::Var(name)) => {
                self.at += 1;
                (Root::Var(name), Vec::new())
            }
            Some(Token::Name(name)) => {
                self.at += 1;
                (Root::Scope, vec![Step::Key(name)])
            }
            Some(Token::Star) => {
                self.at += 1;
                (Root::Scope, vec![Step::Wildcard])
            }
            other => {
                self.depth -= 1;
                return Err(format!(
                    "the rule set states {other:?} where a query belongs"
                ));
            }
        };
        loop {
            if self.take(&Token::Dot) {
                match self.peek().cloned() {
                    Some(Token::Name(name)) => {
                        self.at += 1;
                        steps.push(Step::Key(name));
                    }
                    Some(Token::Star) => {
                        self.at += 1;
                        steps.push(Step::Wildcard);
                    }
                    Some(Token::Number(index)) => {
                        self.at += 1;
                        steps.push(Step::Index(index.max(0.0) as usize));
                    }
                    other => {
                        self.depth -= 1;
                        return Err(format!(
                            "the rule set states {other:?} after a . in a query"
                        ));
                    }
                }
                continue;
            }
            if self.take(&Token::OpenBracket) {
                match self.peek().cloned() {
                    Some(Token::Star) => {
                        self.at += 1;
                        steps.push(Step::Wildcard);
                    }
                    Some(Token::Number(index)) => {
                        self.at += 1;
                        steps.push(Step::Index(index.max(0.0) as usize));
                    }
                    _ => steps.push(Step::Filter(Box::new(self.conjunction(false)?))),
                }
                self.expect(&Token::CloseBracket)?;
                continue;
            }
            break;
        }
        self.depth -= 1;
        Ok(Query { root, steps })
    }

    /// What a clause asks of what its query resolved to.
    fn test(&mut self) -> Result<Test, String> {
        let test = match self.peek().cloned() {
            Some(Token::Name(keyword)) if keyword == "exists" => {
                self.at += 1;
                Test::Exists
            }
            Some(Token::Name(keyword)) if keyword == "empty" => {
                self.at += 1;
                Test::Empty
            }
            Some(Token::Name(keyword)) if keyword == "not" || keyword == "NOT" => {
                self.at += 1;
                match self.name()?.as_str() {
                    "exists" => Test::NotExists,
                    "empty" => Test::NotEmpty,
                    other => {
                        return Err(format!(
                            "the rule set states not {other:?}, which is no test"
                        ))
                    }
                }
            }
            Some(Token::Name(keyword)) if keyword == "in" => {
                self.at += 1;
                self.expect(&Token::OpenBracket)?;
                let mut values = Vec::new();
                loop {
                    self.skip_breaks();
                    if self.take(&Token::CloseBracket) {
                        break;
                    }
                    if values.len() >= MAX_LITERALS {
                        return Err(format!(
                            "the rule set states an in list of more than {MAX_LITERALS} values"
                        ));
                    }
                    values.push(self.literal()?);
                    self.skip_breaks();
                    if self.take(&Token::Comma) {
                        continue;
                    }
                    self.skip_breaks();
                    self.expect(&Token::CloseBracket)?;
                    break;
                }
                Test::In(values)
            }
            Some(Token::Bang) => {
                self.at += 1;
                match self.name()?.as_str() {
                    "exists" => Test::NotExists,
                    "empty" => Test::NotEmpty,
                    other => {
                        return Err(format!("the rule set states !{other:?}, which is no test"))
                    }
                }
            }
            Some(Token::Eq) => {
                self.at += 1;
                Test::Compare(Comparison::Eq, self.literal()?)
            }
            Some(Token::Ne) => {
                self.at += 1;
                Test::Compare(Comparison::Ne, self.literal()?)
            }
            Some(Token::Ge) => {
                self.at += 1;
                Test::Compare(Comparison::Ge, self.literal()?)
            }
            Some(Token::Le) => {
                self.at += 1;
                Test::Compare(Comparison::Le, self.literal()?)
            }
            Some(Token::Gt) => {
                self.at += 1;
                Test::Compare(Comparison::Gt, self.literal()?)
            }
            Some(Token::Lt) => {
                self.at += 1;
                Test::Compare(Comparison::Lt, self.literal()?)
            }
            // A clause stating no test at all asks for the value itself.
            _ => Test::Present,
        };
        Ok(test)
    }

    /// One literal a comparison names.
    fn literal(&mut self) -> Result<Literal, String> {
        match self.peek().cloned() {
            Some(Token::Text(text)) => {
                self.at += 1;
                Ok(Literal::Text(text))
            }
            Some(Token::Number(number)) => {
                self.at += 1;
                Ok(Literal::Number(number))
            }
            Some(Token::Var(name)) => {
                self.at += 1;
                Ok(Literal::Var(name))
            }
            Some(Token::Name(name)) => {
                self.at += 1;
                match name.as_str() {
                    "true" => Ok(Literal::Bool(true)),
                    "false" => Ok(Literal::Bool(false)),
                    "null" => Ok(Literal::Null),
                    // A bare word is the text it spells, which is how a rule set names an
                    // unquoted value.
                    _ => Ok(Literal::Text(name)),
                }
            }
            other => Err(format!(
                "the rule set states {other:?} where a value belongs"
            )),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Evaluating it
// ---------------------------------------------------------------------------------------------

/// One evaluation: the queries a `let` bound, what the evaluation has spent so far, and how
/// many values its bindings hold between them.
///
/// Every value it holds is a REFERENCE into the document the evaluation was handed: a query
/// resolves what the document already holds rather than a copy of it, so the memory one
/// evaluation costs is one pointer per resolved value — bounded per step by [`MAX_RESOLVED`],
/// in aggregate across the bindings by [`MAX_BOUND_VALUES`], and over the whole evaluation by
/// [`MAX_STEPS`], which charges for every value read and every value produced.
struct Run<'a> {
    vars: BTreeMap<String, Vec<&'a Value>>,
    steps: u64,
    bound: usize,
}

impl<'a> Run<'a> {
    /// Spend `steps` of the budget, or answer the diagnostic of an evaluation that has spent it.
    fn spend(&mut self, steps: u64) -> Result<(), String> {
        self.steps = self.steps.saturating_add(steps);
        match self.steps > MAX_STEPS {
            true => Err(format!(
                "the rule set did not finish evaluating within {MAX_STEPS} steps"
            )),
            false => Ok(()),
        }
    }

    /// The values `query` resolves to, walking the document from `scope`.
    fn resolve(&mut self, query: &Query, scope: &'a Value) -> Result<Vec<&'a Value>, String> {
        let mut found: Vec<&'a Value> = match &query.root {
            Root::Scope => vec![scope],
            // The pointers a binding holds, copied; the values themselves are the document's.
            Root::Var(name) => match self.vars.get(name) {
                Some(values) => values.clone(),
                None => return Err(format!("the rule set reads %{name}, which nothing binds")),
            },
        };
        // A query that walks nowhere still costs what it resolved: the budget charges for every
        // value an evaluation holds, however few steps produced them.
        self.spend(found.len() as u64 + 1)?;
        for step in &query.steps {
            let mut next: Vec<&'a Value> = Vec::new();
            for value in &found {
                match step {
                    Step::Key(key) => {
                        if let Some(found) = value.get(key) {
                            next.push(found);
                        }
                    }
                    Step::Index(index) => {
                        if let Some(found) = value.get(index) {
                            next.push(found);
                        }
                    }
                    Step::Wildcard => match value {
                        Value::Object(members) => next.extend(members.values()),
                        Value::Array(entries) => next.extend(entries.iter()),
                        _ => {}
                    },
                    Step::Filter(filter) => {
                        if self.check(filter, value)? == Status::Pass {
                            next.push(value);
                        }
                    }
                }
                if next.len() > MAX_RESOLVED {
                    return Err(format!(
                        "one step of the rule set resolves more than {MAX_RESOLVED} values"
                    ));
                }
            }
            // ...charged for what it read AND for what it produced, so no step can cost the
            // evaluation more than it is charged for.
            self.spend(found.len() as u64 + next.len() as u64 + 1)?;
            found = next;
        }
        Ok(found)
    }

    /// What `node` says about the document, evaluated against `scope`.
    fn check(&mut self, node: &Node, scope: &'a Value) -> Result<Status, String> {
        self.spend(1)?;
        match node {
            Node::Clause { query, test } => {
                let found = self.resolve(query, scope)?;
                self.tested(test, &found)
            }
            Node::Block { query, body } => {
                let found = self.resolve(query, scope)?;
                // A block whose query matches nothing says nothing about the document.
                if found.is_empty() {
                    return Ok(Status::Skip);
                }
                let mut status = Status::Skip;
                for value in found {
                    status = both(status, self.check(body, value)?);
                }
                Ok(status)
            }
            Node::All(nodes) => {
                let mut status = Status::Skip;
                for node in nodes {
                    status = both(status, self.check(node, scope)?);
                }
                Ok(status)
            }
            Node::Any(nodes) => {
                let mut status = Status::Skip;
                for node in nodes {
                    status = either(status, self.check(node, scope)?);
                }
                Ok(status)
            }
            Node::Not(node) => Ok(match self.check(node, scope)? {
                Status::Pass => Status::Fail,
                Status::Fail => Status::Pass,
                Status::Skip => Status::Skip,
            }),
        }
    }

    /// Whether the values a query resolved to satisfy `test`.
    ///
    /// Charged to the same budget as everything else the evaluation does: one unit per value the
    /// test reads, and one per comparison a `in` list makes — so a test cannot cost the
    /// evaluation more than it is charged for, whichever of its two factors a rule set chose.
    fn tested(&mut self, test: &Test, found: &[&Value]) -> Result<Status, String> {
        self.spend(found.len() as u64 + 1)?;
        if let Test::In(literals) = test {
            self.spend((found.len() as u64).saturating_mul(literals.len() as u64))?;
        }
        let present = found.iter().any(|value| !value.is_null());
        let holds = match test {
            Test::Exists => present,
            Test::NotExists => !present,
            Test::Empty => found.iter().all(|value| is_empty(value)) || found.is_empty(),
            Test::NotEmpty => present && !found.iter().any(|value| is_empty(value)),
            Test::Present => present && found.iter().all(|value| is_true(value)),
            // A comparison with nothing to compare does not hold: the member the rule reads is
            // not there.
            Test::Compare(comparison, literal) => {
                present
                    && found
                        .iter()
                        .all(|value| self.compares(*comparison, value, literal))
            }
            Test::In(literals) => {
                present
                    && found.iter().all(|value| {
                        literals
                            .iter()
                            .any(|literal| self.compares(Comparison::Eq, value, literal))
                    })
            }
        };
        Ok(match holds {
            true => Status::Pass,
            false => Status::Fail,
        })
    }

    /// Whether one value compares to one literal the way `comparison` asks.
    ///
    /// Nothing is copied to make the comparison: a literal is compared against the value where
    /// it stands, and a variable by the ONE value it bound ([`compared_scalars`] is that
    /// comparison), so one comparison costs the length of the two scalars it reads rather than
    /// the size of anything it holds.
    fn compares(&self, comparison: Comparison, value: &Value, literal: &Literal) -> bool {
        match literal {
            // A variable compares by the ONE value it bound; one that bound several states no
            // single value to compare against.
            Literal::Var(name) => match self.vars.get(name).map(Vec::as_slice) {
                Some([only]) => compared_scalars(comparison, value, as_text(only), as_number(only)),
                _ => false,
            },
            Literal::Text(text) => compared_scalars(
                comparison,
                value,
                Some(text.as_str()),
                text.parse::<f64>().ok(),
            ),
            Literal::Bool(state) => compared_scalars(
                comparison,
                value,
                Some(match state {
                    true => "true",
                    false => "false",
                }),
                None,
            ),
            Literal::Number(number) => {
                compared_scalars(comparison, value, None, Some(*number))
            }
            // Nothing compares equal to nothing stated but a value that is not there either.
            Literal::Null => match comparison {
                Comparison::Eq => value.is_null(),
                Comparison::Ne => !value.is_null(),
                _ => false,
            },
        }
    }
}

/// Whether `value` compares to the scalar a literal or a bound value states, as `comparison`
/// asks: its text spelling where it has one, and its number where it states one.
///
/// A CloudFormation template may spell a scalar as TEXT, so the two compare equal when their
/// text spellings agree; an ordering compares the numbers, which text that spells one has too.
/// A value that is no scalar compares to nothing: a comparison is about a value, not about a
/// document.
fn compared_scalars(
    comparison: Comparison,
    value: &Value,
    text: Option<&str>,
    number: Option<f64>,
) -> bool {
    match comparison {
        Comparison::Eq | Comparison::Ne => {
            let same = match (as_text(value), text) {
                (Some(value), Some(stated)) => value == stated,
                // Two numbers, where one of them spells no text (a number a rule states).
                _ => match (as_number(value), number) {
                    (Some(value), Some(stated)) => value == stated,
                    _ => false,
                },
            };
            match comparison {
                Comparison::Eq => same,
                _ => !same,
            }
        }
        Comparison::Gt | Comparison::Ge | Comparison::Lt | Comparison::Le => {
            match (as_number(value), number) {
                (Some(value), Some(stated)) => match comparison {
                    Comparison::Gt => value > stated,
                    Comparison::Ge => value >= stated,
                    Comparison::Lt => value < stated,
                    _ => value <= stated,
                },
                _ => false,
            }
        }
    }
}

/// Both of two statuses: a conjunction fails where either fails, and says nothing only where
/// both say nothing.
fn both(left: Status, right: Status) -> Status {
    match (left, right) {
        (Status::Fail, _) | (_, Status::Fail) => Status::Fail,
        (Status::Skip, Status::Skip) => Status::Skip,
        _ => Status::Pass,
    }
}

/// Either of two statuses: a disjunction holds where either holds.
fn either(left: Status, right: Status) -> Status {
    match (left, right) {
        (Status::Pass, _) | (_, Status::Pass) => Status::Pass,
        (Status::Fail, _) | (_, Status::Fail) => Status::Fail,
        _ => Status::Skip,
    }
}

/// Whether a value is EMPTY: no members, no entries, no characters — and a value that is not
/// there at all.
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(members) => members.is_empty(),
        Value::Array(entries) => entries.is_empty(),
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

/// Whether a value is TRUE: the boolean, or anything that is there and not empty.
fn is_true(value: &Value) -> bool {
    match value {
        Value::Bool(state) => *state,
        other => !is_empty(other),
    }
}

/// The text a scalar spells, for a scalar that spells one — borrowed where the value already
/// holds it, so a comparison copies nothing.
fn as_text(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text.as_str()),
        Value::Bool(true) => Some("true"),
        Value::Bool(false) => Some("false"),
        _ => None,
    }
}

/// The number a value states, for a value that states one — including a template that spells it
/// as text.
fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse::<f64>().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
