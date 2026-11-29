// SPDX-License-Identifier: CC0-1.0

//! The CLUSTER QUERY LANGUAGE: the expression a `memberOf` placement constraint names the
//! container instances it accepts with.
//!
//! # The rule this module implements
//!
//! `PlacementConstraintType`: "Use `memberOf` to restrict the selection to a group of valid
//! candidates", and `PlacementConstraint$expression` is "a cluster query language expression
//! to apply to the constraint". So such a constraint is a PREDICATE over the cluster's
//! container instances, and a placement held to it may be made only on an instance the
//! expression holds of — which is what the Amazon ECS developer guide's "Cluster query
//! language" publishes: an expression names a SUBJECT of the instance (`attribute:<name>` for
//! one of its attributes, `agentConnected`, `agentVersion`, `ec2InstanceId`, and `task:group`
//! for the groups of the tasks it already runs), a test on that subject (`==`, `!=`, `>`,
//! `>=`, `<`, `<=`, `exists`, `not_exists`, `in`, `not_in`, and the pattern tests `=~` and
//! `!~`), and joins those with `and`/`&&`, `or`/`||`, `not`/`!` and parentheses.
//!
//! The language is Amazon ECS's own, so it is read here rather than with a crate: nothing on
//! crates.io implements this grammar. The READING is all that is here — the expressions a
//! placement states are PREPARED once ([`MemberOfQuery::prepare`]: parsed into trees, with
//! every pattern test compiled there and then) and the candidate walk only EVALUATES them
//! against the facts one candidate answers ([`CandidateInstanceFacts`]) — so which instances a
//! placement may use is decided in one place, whoever makes the placement, and no caller's
//! text is parsed or compiled per candidate.
//!
//! What a caller's text may cost is bounded on every axis: how many expressions one placement
//! may state ([`MAX_MEMBER_OF_EXPRESSIONS`]), how long one may be
//! ([`MAX_EXPRESSION_LENGTH`]), how deeply it may nest ([`MAX_EXPRESSION_DEPTH`], counted
//! rather than followed), how many pattern tests it may carry ([`MAX_PATTERN_TESTS`]) and how
//! large one compiled pattern may be ([`MAX_PATTERN_PROGRAM_BYTES`]) — and the patterns
//! themselves are compiled with the linear-time regular-expression crate, which has no
//! backtracking to drive. Text past any of those bounds is no expression this service reads.
//!
//! A subject the candidate answers nothing for fails every test except `not_exists`: an
//! instance that does not carry the attribute an expression asks about is not one the
//! expression selected. Text this grammar cannot read selects NOTHING, which is the
//! fail-closed side: a placement is made only where the constraint it states was understood
//! and held.

/// How many `memberOf` expressions one placement may state.
///
/// `RunTask$placementConstraints` is "an array of placement constraint objects to use for the
/// task. You can specify up to 10 constraints for each task (including constraints in the task
/// definition and those specified at runtime)" — so the maximum is over the constraints a
/// placement is held to ALTOGETHER, the request's own and its revision's, which is exactly the
/// list prepared here. Text stating more than that states no constraint set this service
/// reads.
pub const MAX_MEMBER_OF_EXPRESSIONS: usize = 10;

/// How many PATTERN tests (`=~`, `!~`) one expression may carry.
///
/// EMULATOR-CHOSEN: each one is a regular expression to compile, so the count is what bounds
/// the compilation one expression can ask for. Far above anything a placement is written with,
/// and the reason an expression of the documented length cannot ask for a hundred of them.
pub const MAX_PATTERN_TESTS: usize = 8;

/// How large ONE compiled pattern may be.
///
/// EMULATOR-CHOSEN, and well under the crate's own default: a pattern is the caller's text, so
/// what compiling it may cost is stated here rather than left to the default
/// (`RegexBuilder::size_limit`, `dfa_size_limit`). A pattern that does not fit is no pattern
/// this service reads.
pub const MAX_PATTERN_PROGRAM_BYTES: usize = 64 * 1024;

/// The subject prefix that names ONE attribute of the candidate: "`attribute:<name>`", the
/// form `ListAttributes` and `PutAttributes` write and read.
const SUBJECT_ATTRIBUTE_PREFIX: &str = "attribute:";

/// The subject that names the groups of the tasks the candidate already runs
/// (`RunTask$group`), which is what a task-affinity expression is written over.
const SUBJECT_TASK_GROUP: &str = "task:group";

/// The subject that names whether the candidate's agent is reporting in
/// (`ContainerInstance$agentConnected`), answered as `true`/`false`.
const SUBJECT_AGENT_CONNECTED: &str = "agentConnected";

/// The subject that names the version of the candidate's container agent
/// (`VersionInfo$agentVersion`).
const SUBJECT_AGENT_VERSION: &str = "agentVersion";

/// The subject that names the machine under the candidate
/// (`ContainerInstance$ec2InstanceId`).
const SUBJECT_EC2_INSTANCE_ID: &str = "ec2InstanceId";

/// How the candidate answers `agentConnected`.
const AGENT_CONNECTED_TRUE: &str = "true";
/// See [`AGENT_CONNECTED_TRUE`].
const AGENT_CONNECTED_FALSE: &str = "false";

/// What ONE candidate container instance answers the subjects of an expression with: the
/// facts of the instance the language asks about, read off the stored registration (and, for
/// `task:group`, off the tasks placed on it) by whoever is choosing a host.
#[derive(Debug, Clone, Default)]
pub struct CandidateInstanceFacts {
    /// The attributes the instance carries, name and value — the agent's own and the custom
    /// ones a `PutAttributes` applied. An attribute with no value answers the empty text,
    /// which is a value it HAS ("a null or empty value" is a valid `Attribute$value`).
    pub attributes: Vec<(String, String)>,
    /// `ContainerInstance$agentConnected`.
    pub agent_connected: bool,
    /// `VersionInfo$agentVersion`, and `None` for an instance that reported none.
    pub agent_version: Option<String>,
    /// `ContainerInstance$ec2InstanceId`.
    pub ec2_instance_id: String,
    /// The `group` of each task the instance still runs — several, because a host can carry
    /// tasks of several groups.
    pub task_groups: Vec<String>,
}

impl CandidateInstanceFacts {
    /// What this candidate answers `subject` with: no value at all for a subject it does not
    /// carry, one for each of the single-valued subjects, and one per group for
    /// [`SUBJECT_TASK_GROUP`].
    fn values(&self, subject: &str) -> Vec<&str> {
        if let Some(name) = subject.strip_prefix(SUBJECT_ATTRIBUTE_PREFIX) {
            return self
                .attributes
                .iter()
                .filter(|(held, _)| held == name)
                .map(|(_, value)| value.as_str())
                .collect();
        }
        match subject {
            SUBJECT_TASK_GROUP => self.task_groups.iter().map(String::as_str).collect(),
            SUBJECT_AGENT_CONNECTED => vec![if self.agent_connected {
                AGENT_CONNECTED_TRUE
            } else {
                AGENT_CONNECTED_FALSE
            }],
            SUBJECT_AGENT_VERSION => self
                .agent_version
                .as_deref()
                .map(|version| vec![version])
                .unwrap_or_default(),
            SUBJECT_EC2_INSTANCE_ID => vec![self.ec2_instance_id.as_str()],
            _ => Vec::new(),
        }
    }
}

/// The longest expression this reader accepts: `PlacementConstraint$expression` is "a cluster
/// query language expression to apply to the constraint. The expression can have a maximum
/// length of 2000 characters", so text longer than that is no expression of this language and
/// is not read at all.
pub const MAX_EXPRESSION_LENGTH: usize = 2000;

/// How deeply an expression may be NESTED in parentheses and negations.
///
/// EMULATOR-CHOSEN, and the bound that keeps this reader's recursion finite: the depth is the
/// caller's own text, so it is counted and refused rather than followed — an expression nested
/// deeper than this is no expression this reader accepts. Far above anything the language is
/// written with in practice, and far below any depth that could exhaust a stack.
const MAX_EXPRESSION_DEPTH: usize = 32;

/// Whether `expression` SELECTS a candidate answering `facts`.
///
/// The one entry point of this module: text that is no expression of this grammar — malformed,
/// truncated, longer than [`MAX_EXPRESSION_LENGTH`] or nested past [`MAX_EXPRESSION_DEPTH`] —
/// selects nothing, so a placement under a constraint stating it is made nowhere.
///
/// The `memberOf` expressions of ONE placement, PREPARED: parsed, with every pattern test
/// compiled, so the walk over a cluster's candidates evaluates and never reads text again.
///
/// Three states, and the difference between the last two is what keeps the fail-closed side
/// honest: a placement stating no expression is narrowed by nothing, one whose expressions all
/// read is narrowed by them, and one stating text this service cannot read within the bounds
/// above is narrowed to NOTHING rather than to everything.
#[derive(Debug, Default)]
pub struct MemberOfQuery {
    /// The prepared expressions, every one of which has to hold of a candidate — a constraint
    /// list is a conjunction. Empty where the placement states none.
    expressions: Vec<Expression>,
    /// Whether the placement states something this service could not prepare: no candidate is
    /// selected then, whatever the expressions that did read say.
    unreadable: bool,
}

impl MemberOfQuery {
    /// Prepare the `memberOf` expressions `expressions` states: parse each one and compile its
    /// pattern tests, ONCE, before any candidate is weighed against them.
    pub fn prepare<'a>(expressions: impl IntoIterator<Item = &'a str>) -> Self {
        let stated: Vec<&str> = expressions.into_iter().collect();
        if stated.len() > MAX_MEMBER_OF_EXPRESSIONS {
            return Self {
                expressions: Vec::new(),
                unreadable: true,
            };
        }
        let mut prepared = Vec::with_capacity(stated.len());
        for expression in stated {
            match parse(expression) {
                Some(tree) => prepared.push(tree),
                None => {
                    return Self {
                        expressions: Vec::new(),
                        unreadable: true,
                    }
                }
            }
        }
        Self {
            expressions: prepared,
            unreadable: false,
        }
    }

    /// Whether a candidate answering `facts` is one these expressions SELECT.
    pub fn selects(&self, facts: &CandidateInstanceFacts) -> bool {
        !self.unreadable
            && self
                .expressions
                .iter()
                .all(|expression| expression.holds(facts))
    }

    /// Whether these expressions narrow the candidates at all: a placement that states none is
    /// held to nothing, so the facts of a candidate need not even be read for it.
    pub fn narrows(&self) -> bool {
        self.unreadable || !self.expressions.is_empty()
    }
}

/// One node of a parsed expression.
#[derive(Debug)]
enum Expression {
    /// `or` / `||`: holds when any branch does.
    Any(Vec<Expression>),
    /// `and` / `&&`: holds when every branch does.
    All(Vec<Expression>),
    /// `not` / `!`.
    Not(Box<Expression>),
    /// One test on one subject.
    Test {
        subject: String,
        test: Test,
    },
}

/// The test one node makes on its subject.
#[derive(Debug)]
enum Test {
    /// `exists` / `not_exists`: whether the candidate answers the subject at all.
    Exists { negated: bool },
    /// `==`, `!=`, `>`, `>=`, `<`, `<=`.
    Compare { operator: Comparison, value: String },
    /// `in [a, b]` / `not_in [a, b]`.
    OneOf { values: Vec<String>, negated: bool },
    /// `=~` / `!~`, with the pattern already compiled.
    Matches {
        pattern: ::regex::Regex,
        negated: bool,
    },
}

/// The comparisons the language spells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Comparison {
    /// The comparison `operator` spells, or `None` for text that is none of them. `=` is
    /// `==`: the guide writes the equality test both ways.
    fn of(operator: &str) -> Option<Self> {
        match operator {
            "==" | "=" => Some(Self::Equal),
            "!=" => Some(Self::NotEqual),
            ">" => Some(Self::Greater),
            ">=" => Some(Self::GreaterOrEqual),
            "<" => Some(Self::Less),
            "<=" => Some(Self::LessOrEqual),
            _ => None,
        }
    }

    /// Whether `held` stands in this relation to `wanted`.
    ///
    /// Numbers are compared as numbers where both sides spell one — an expression over
    /// `attribute:ecs.cpu-architecture` is text and one over a numeric attribute is a number,
    /// and the same operator serves both — and as text otherwise.
    fn holds(self, held: &str, wanted: &str) -> bool {
        let ordering = match (held.parse::<f64>(), wanted.parse::<f64>()) {
            (Ok(left), Ok(right)) => left.partial_cmp(&right),
            _ => Some(held.cmp(wanted)),
        };
        let Some(ordering) = ordering else {
            return false;
        };
        match self {
            Self::Equal => ordering == ::std::cmp::Ordering::Equal,
            Self::NotEqual => ordering != ::std::cmp::Ordering::Equal,
            Self::Greater => ordering == ::std::cmp::Ordering::Greater,
            Self::GreaterOrEqual => ordering != ::std::cmp::Ordering::Less,
            Self::Less => ordering == ::std::cmp::Ordering::Less,
            Self::LessOrEqual => ordering != ::std::cmp::Ordering::Greater,
        }
    }

    /// Whether this comparison is the NEGATIVE one, which a subject answering several values
    /// has to satisfy for ALL of them rather than for any.
    fn is_negative(self) -> bool {
        matches!(self, Self::NotEqual)
    }
}

impl Expression {
    /// Whether this node holds of a candidate answering `facts`.
    fn holds(&self, facts: &CandidateInstanceFacts) -> bool {
        match self {
            Self::Any(branches) => branches.iter().any(|branch| branch.holds(facts)),
            Self::All(branches) => branches.iter().all(|branch| branch.holds(facts)),
            Self::Not(inner) => !inner.holds(facts),
            Self::Test { subject, test } => test.holds(&facts.values(subject)),
        }
    }
}

impl Test {
    /// Whether this test holds of the values a candidate answered its subject with.
    ///
    /// A subject answered with NOTHING holds only `not_exists`: an instance that does not
    /// carry the attribute an expression asks about is not an instance the expression
    /// selected, whichever way the test is worded. A subject answered with several values
    /// (the groups of the tasks a host runs) holds a POSITIVE test when any of them does and
    /// a NEGATIVE one only when all of them do, so `task:group != x` selects a host running
    /// no task of that group.
    fn holds(&self, values: &[&str]) -> bool {
        if let Self::Exists { negated } = self {
            return values.is_empty() == *negated;
        }
        if values.is_empty() {
            return false;
        }
        match self {
            // The `Exists` arm answered above.
            Self::Exists { .. } => false,
            Self::Compare { operator, value } => {
                if operator.is_negative() {
                    values.iter().all(|held| operator.holds(held, value))
                } else {
                    values.iter().any(|held| operator.holds(held, value))
                }
            }
            Self::OneOf {
                values: wanted,
                negated,
            } => {
                let listed = |held: &str| wanted.iter().any(|value| value == held);
                if *negated {
                    values.iter().all(|held| !listed(held))
                } else {
                    values.iter().any(|held| listed(held))
                }
            }
            Self::Matches { pattern, negated } => {
                if *negated {
                    values.iter().all(|held| !pattern.is_match(held))
                } else {
                    values.iter().any(|held| pattern.is_match(held))
                }
            }
        }
    }
}

/// The PATTERN of a `=~` test, compiled.
///
/// The guide writes those patterns as regular expressions ("`attribute:ecs.instance-type =~
/// t2.*`"), so they are read with the maintained linear-time regular-expression crate — it has
/// no backtracking for a crafted pattern to drive — and anchored: a pattern names the whole
/// value, not a part of it. Compiled with [`MAX_PATTERN_PROGRAM_BYTES`] stated rather than
/// left to the crate's default, and `None` for text that is no regular expression or whose
/// program does not fit, which makes the expression carrying it unreadable.
fn compile_pattern(pattern: &str) -> Option<::regex::Regex> {
    ::regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
        .size_limit(MAX_PATTERN_PROGRAM_BYTES)
        .dfa_size_limit(MAX_PATTERN_PROGRAM_BYTES)
        .build()
        .ok()
}

/// One lexical item of an expression.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A subject, a keyword or a value — quoted text arrives as one of these with its quotes
    /// taken off.
    Word(String),
    /// `(` and `)`, which group a sub-expression and also delimit an `in` list.
    Open,
    Close,
    /// `[` and `]`, the other spelling of an `in` list.
    OpenList,
    CloseList,
    Comma,
    /// An operator, in the spelling the text used.
    Operator(&'static str),
}

/// The characters that end a bare word: whitespace, the delimiters and the operator
/// characters.
const WORD_BOUNDARY: [char; 11] = ['(', ')', '[', ']', ',', '=', '!', '<', '>', '&', '|'];

/// The operators this grammar spells, longest first so `>=` is never read as `>`.
const OPERATORS: [&str; 11] = [
    "==", "!=", ">=", "<=", "=~", "!~", "&&", "||", "=", ">", "<",
];

/// The tokens of `text`, or `None` for text this grammar cannot read at all (an unterminated
/// quotation, a character that starts no token).
fn tokenize(text: &str) -> Option<Vec<Token>> {
    let characters: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut position = 0;
    while position < characters.len() {
        let character = characters[position];
        if character.is_whitespace() {
            position += 1;
            continue;
        }
        match character {
            '(' => {
                tokens.push(Token::Open);
                position += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                position += 1;
            }
            '[' => {
                tokens.push(Token::OpenList);
                position += 1;
            }
            ']' => {
                tokens.push(Token::CloseList);
                position += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                position += 1;
            }
            '\'' | '"' => {
                let end = characters[position + 1..]
                    .iter()
                    .position(|held| *held == character)?;
                let value: String = characters[position + 1..position + 1 + end].iter().collect();
                tokens.push(Token::Word(value));
                position += end + 2;
            }
            '!' | '=' | '<' | '>' | '&' | '|' => {
                let rest: String = characters[position..].iter().collect();
                match OPERATORS
                    .into_iter()
                    .find(|operator| rest.starts_with(operator))
                {
                    Some(operator) => {
                        tokens.push(Token::Operator(operator));
                        position += operator.chars().count();
                    }
                    // A lone `!` is the negation the grammar writes `not` with.
                    None if character == '!' => {
                        tokens.push(Token::Operator("!"));
                        position += 1;
                    }
                    None => return None,
                }
            }
            _ => {
                let end = characters[position..]
                    .iter()
                    .position(|held| held.is_whitespace() || WORD_BOUNDARY.contains(held))
                    .unwrap_or(characters.len() - position);
                let word: String = characters[position..position + end].iter().collect();
                tokens.push(Token::Word(word));
                position += end;
            }
        }
    }
    Some(tokens)
}

/// The keyword a word token spells, as the grammar writes them.
const KEYWORD_AND: &str = "and";
/// See [`KEYWORD_AND`].
const KEYWORD_OR: &str = "or";
/// See [`KEYWORD_AND`].
const KEYWORD_NOT: &str = "not";
/// See [`KEYWORD_AND`].
const KEYWORD_IN: &str = "in";
/// See [`KEYWORD_AND`].
const KEYWORD_NOT_IN: &str = "not_in";
/// See [`KEYWORD_AND`].
const KEYWORD_EXISTS: &str = "exists";
/// See [`KEYWORD_AND`].
const KEYWORD_NOT_EXISTS: &str = "not_exists";

/// The words that are KEYWORDS rather than subjects, so a test cannot be read off one.
const KEYWORDS: [&str; 7] = [
    KEYWORD_AND,
    KEYWORD_OR,
    KEYWORD_NOT,
    KEYWORD_IN,
    KEYWORD_NOT_IN,
    KEYWORD_EXISTS,
    KEYWORD_NOT_EXISTS,
];

/// The expression `text` spells, or `None` when it spells none.
fn parse(text: &str) -> Option<Expression> {
    if text.chars().count() > MAX_EXPRESSION_LENGTH {
        return None;
    }
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return None;
    }
    let mut reader = Reader {
        tokens: &tokens,
        position: 0,
        depth: 0,
        patterns: 0,
    };
    let expression = reader.expression()?;
    // Text with something LEFT OVER spells no expression: the whole constraint has to read.
    reader.finished().then_some(expression)
}

/// A walk over the tokens of one expression.
struct Reader<'a> {
    tokens: &'a [Token],
    position: usize,
    /// How many nested groups and negations the walk is inside, bounded by
    /// [`MAX_EXPRESSION_DEPTH`].
    depth: usize,
    /// How many pattern tests have been compiled for this expression, bounded by
    /// [`MAX_PATTERN_TESTS`].
    patterns: usize,
}

impl Reader<'_> {
    /// Whether every token has been read.
    fn finished(&self) -> bool {
        self.position >= self.tokens.len()
    }

    /// The token at the cursor, without consuming it.
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    /// Consume the token at the cursor when it is `token`.
    fn take(&mut self, token: &Token) -> bool {
        let matched = self.peek() == Some(token);
        if matched {
            self.position += 1;
        }
        matched
    }

    /// Consume the word at the cursor when it is `keyword`.
    fn take_keyword(&mut self, keyword: &str) -> bool {
        let matched = matches!(self.peek(), Some(Token::Word(word)) if word == keyword);
        if matched {
            self.position += 1;
        }
        matched
    }

    /// Consume and answer the word at the cursor, when it is a word that is no keyword.
    fn take_word(&mut self) -> Option<String> {
        let Some(Token::Word(word)) = self.peek() else {
            return None;
        };
        if KEYWORDS.contains(&word.as_str()) {
            return None;
        }
        let word = word.clone();
        self.position += 1;
        Some(word)
    }

    /// A whole expression: branches joined by `or`.
    fn expression(&mut self) -> Option<Expression> {
        let mut branches = vec![self.conjunction()?];
        while self.take_keyword(KEYWORD_OR) || self.take(&Token::Operator("||")) {
            branches.push(self.conjunction()?);
        }
        Some(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Expression::Any(branches)
        })
    }

    /// Branches joined by `and`, which binds tighter than `or`.
    fn conjunction(&mut self) -> Option<Expression> {
        let mut branches = vec![self.unary()?];
        while self.take_keyword(KEYWORD_AND) || self.take(&Token::Operator("&&")) {
            branches.push(self.unary()?);
        }
        Some(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Expression::All(branches)
        })
    }

    /// A negation, a parenthesised expression, or one test.
    ///
    /// The two forms that NEST are counted against [`MAX_EXPRESSION_DEPTH`], so the recursion
    /// here is bounded whatever the caller's text says.
    fn unary(&mut self) -> Option<Expression> {
        if self.take_keyword(KEYWORD_NOT) || self.take(&Token::Operator("!")) {
            return self.nested(|reader| Some(Expression::Not(Box::new(reader.unary()?))));
        }
        if self.take(&Token::Open) {
            return self.nested(|reader| {
                let inner = reader.expression()?;
                reader.take(&Token::Close).then_some(inner)
            });
        }
        self.test()
    }

    /// Read one level DEEPER, and nothing at all once [`MAX_EXPRESSION_DEPTH`] is reached.
    fn nested(
        &mut self,
        read: impl FnOnce(&mut Self) -> Option<Expression>,
    ) -> Option<Expression> {
        if self.depth >= MAX_EXPRESSION_DEPTH {
            return None;
        }
        self.depth += 1;
        let read = read(self);
        self.depth -= 1;
        read
    }

    /// One subject and the test made on it.
    fn test(&mut self) -> Option<Expression> {
        let subject = self.take_word()?;
        let test = if self.take_keyword(KEYWORD_EXISTS) {
            Test::Exists { negated: false }
        } else if self.take_keyword(KEYWORD_NOT_EXISTS) {
            Test::Exists { negated: true }
        } else if self.take_keyword(KEYWORD_IN) {
            Test::OneOf {
                values: self.value_list()?,
                negated: false,
            }
        } else if self.take_keyword(KEYWORD_NOT_IN) {
            Test::OneOf {
                values: self.value_list()?,
                negated: true,
            }
        } else if self.take(&Token::Operator("=~")) {
            self.matches(false)?
        } else if self.take(&Token::Operator("!~")) {
            self.matches(true)?
        } else {
            let Some(Token::Operator(operator)) = self.peek() else {
                return None;
            };
            let comparison = Comparison::of(operator)?;
            self.position += 1;
            Test::Compare {
                operator: comparison,
                value: self.take_word()?,
            }
        };
        Some(Expression::Test { subject, test })
    }

    /// The PATTERN test at the cursor, compiled there and then — and nothing at all once this
    /// expression has asked for [`MAX_PATTERN_TESTS`] of them.
    fn matches(&mut self, negated: bool) -> Option<Test> {
        if self.patterns >= MAX_PATTERN_TESTS {
            return None;
        }
        self.patterns += 1;
        let pattern = compile_pattern(&self.take_word()?)?;
        Some(Test::Matches { pattern, negated })
    }

    /// The values of an `in` list, in either of the delimiters the guide writes it with.
    fn value_list(&mut self) -> Option<Vec<String>> {
        let closing = if self.take(&Token::OpenList) {
            Token::CloseList
        } else if self.take(&Token::Open) {
            Token::Close
        } else {
            return None;
        };
        let mut values = vec![self.take_word()?];
        while self.take(&Token::Comma) {
            values.push(self.take_word()?);
        }
        self.take(&closing).then_some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether ONE expression selects a candidate answering `facts`, prepared the way a
    /// placement's constraints are ([`MemberOfQuery::prepare`]).
    fn selects(expression: &str, facts: &CandidateInstanceFacts) -> bool {
        MemberOfQuery::prepare([expression]).selects(facts)
    }

    /// A candidate carrying `attributes`, running tasks of `groups`, with its agent connected.
    fn candidate(attributes: &[(&str, &str)], groups: &[&str]) -> CandidateInstanceFacts {
        CandidateInstanceFacts {
            attributes: attributes
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
            agent_connected: true,
            agent_version: Some("1.90.0".to_string()),
            ec2_instance_id: "i-0123456789abcdef0".to_string(),
            task_groups: groups.iter().map(|group| (*group).to_string()).collect(),
        }
    }

    /// Every test of the grammar, over a candidate that carries one custom attribute, the
    /// zone attribute the agent reports and one task of one group.
    #[test]
    fn an_expression_selects_the_candidates_it_holds_of() {
        let host = candidate(
            &[
                ("slot", "alpha"),
                ("ecs.availability-zone", "us-west-2a"),
                ("ecs.instance-type", "t3.micro"),
                ("capacity", "4"),
            ],
            &["service:web"],
        );
        let rows: [(&str, bool); 24] = [
            ("attribute:slot == alpha", true),
            ("attribute:slot == beta", false),
            ("attribute:slot != beta", true),
            ("attribute:slot != alpha", false),
            ("attribute:slot exists", true),
            ("attribute:missing exists", false),
            ("attribute:missing not_exists", true),
            ("attribute:slot not_exists", false),
            // A subject the candidate answers nothing for holds no comparison, whichever way
            // it is worded.
            ("attribute:missing == alpha", false),
            ("attribute:missing != alpha", false),
            ("attribute:slot in [alpha, beta]", true),
            ("attribute:slot in [beta, gamma]", false),
            ("attribute:slot not_in [beta, gamma]", true),
            ("attribute:slot not_in [alpha]", false),
            ("attribute:ecs.instance-type =~ t3.*", true),
            ("attribute:ecs.instance-type =~ m5.*", false),
            ("attribute:ecs.instance-type !~ m5.*", true),
            ("attribute:capacity >= 4", true),
            ("attribute:capacity > 4", false),
            ("attribute:capacity < 8", true),
            ("agentConnected == true", true),
            ("ec2InstanceId == i-0123456789abcdef0", true),
            ("task:group == service:web", true),
            ("task:group != service:web", false),
        ];
        for (expression, expected) in rows {
            assert_eq!(
                selects(expression, &host),
                expected,
                "case {expression:?}: expected the expression to select the candidate: \
                 {expected}"
            );
        }
    }

    /// The joins and the groupings, and the text that is no expression at all.
    #[test]
    fn joins_bind_as_the_grammar_states_and_unreadable_text_selects_nothing() {
        let host = candidate(&[("slot", "alpha"), ("tier", "gpu")], &[]);
        let rows: [(&str, bool); 10] = [
            ("attribute:slot == alpha and attribute:tier == gpu", true),
            ("attribute:slot == alpha and attribute:tier == cpu", false),
            ("attribute:slot == beta or attribute:tier == gpu", true),
            ("attribute:slot == beta or attribute:tier == cpu", false),
            ("attribute:slot == alpha && attribute:tier == gpu", true),
            ("attribute:slot == beta || attribute:tier == gpu", true),
            ("not attribute:slot == beta", true),
            ("!(attribute:slot == alpha)", false),
            // `and` binds tighter than `or`, so this holds on the first branch alone.
            (
                "attribute:slot == alpha or attribute:tier == cpu and attribute:slot == beta",
                true,
            ),
            // Text this grammar cannot read selects nothing.
            ("attribute:slot ===", false),
        ];
        for (expression, expected) in rows {
            assert_eq!(
                selects(expression, &host),
                expected,
                "case {expression:?}: expected the expression to select the candidate: \
                 {expected}"
            );
        }
    }

    /// A quoted value carries the spaces and the punctuation a bare word could not.
    #[test]
    fn a_quoted_value_is_one_value() {
        let host = candidate(&[("stack", "blue green")], &[]);
        for expression in [
            "attribute:stack == 'blue green'",
            "attribute:stack == \"blue green\"",
        ] {
            assert!(
                selects(expression, &host),
                "case {expression:?}: expected the quoted value to be read whole"
            );
        }
        assert!(
            !selects("attribute:stack == 'blue", &host),
            "case unterminated: expected an unterminated quotation to select nothing"
        );
    }

    /// A placement stating SEVERAL expressions is held to every one of them, and one stating
    /// more than the documented maximum states no constraint set this service reads.
    #[test]
    fn every_expression_of_a_placement_has_to_hold_and_the_count_is_bounded() {
        let host = candidate(&[("slot", "alpha"), ("tier", "gpu")], &[]);
        let both = ["attribute:slot == alpha", "attribute:tier == gpu"];
        assert!(
            MemberOfQuery::prepare(both).selects(&host),
            "case both hold: expected a candidate holding of both expressions to be selected"
        );
        let one_misses = ["attribute:slot == alpha", "attribute:tier == cpu"];
        assert!(
            !MemberOfQuery::prepare(one_misses).selects(&host),
            "case one misses: expected a conjunction to reject a candidate one expression \
             does not hold of"
        );
        assert!(
            MemberOfQuery::prepare([]).selects(&host),
            "case none stated: expected a placement stating no expression to narrow nothing"
        );
        let within = ["attribute:slot == alpha"; MAX_MEMBER_OF_EXPRESSIONS];
        assert!(
            MemberOfQuery::prepare(within).selects(&host),
            "case at the documented maximum: expected {MAX_MEMBER_OF_EXPRESSIONS} expressions \
             to be read"
        );
        let past = ["attribute:slot == alpha"; MAX_MEMBER_OF_EXPRESSIONS + 1];
        assert!(
            !MemberOfQuery::prepare(past).selects(&host),
            "case past the documented maximum: expected more than \
             {MAX_MEMBER_OF_EXPRESSIONS} expressions to select nothing"
        );
    }

    /// Text that is MALFORMED, TRUNCATED, OVERSIZED or nested too deeply is no expression:
    /// this reader answers it with "selects nothing" rather than reading it, so no caller's
    /// text drives it into unbounded work.
    #[test]
    fn hostile_text_is_no_expression_and_selects_nothing() {
        let host = candidate(&[("slot", "alpha")], &["service:web"]);
        // The longest expression the member documents, spelled as a disjunction of tests
        // that would hold: it is read, and selects the candidate.
        let within = {
            let mut expression = String::from("attribute:slot == alpha");
            while expression.len() + " or attribute:slot == alpha".len() <= MAX_EXPRESSION_LENGTH {
                expression.push_str(" or attribute:slot == alpha");
            }
            expression
        };
        assert!(
            within.chars().count() <= MAX_EXPRESSION_LENGTH,
            "the row within the documented length must be within it, got {}",
            within.chars().count()
        );
        assert!(
            selects(&within, &host),
            "case within the documented length: expected an expression of {} characters to be \
             read",
            within.chars().count()
        );
        // And the same expression once it is one test PAST that length.
        let oversized = format!("{within} or attribute:slot == alpha");
        let nested = format!(
            "{}attribute:slot == alpha{}",
            "(".repeat(MAX_EXPRESSION_DEPTH + 1),
            ")".repeat(MAX_EXPRESSION_DEPTH + 1)
        );
        // One pattern test per disjunct, one past the bound on how many an expression may
        // carry: every one of them is a regular expression to compile.
        let patterns = ["attribute:slot =~ alpha.*"; MAX_PATTERN_TESTS + 1].join(" or ");
        let rows: [(&str, &str); 15] = [
            ("oversized", oversized.as_str()),
            ("nested past the depth bound", nested.as_str()),
            ("past the pattern-test bound", patterns.as_str()),
            ("a pattern that is no regular expression", "attribute:slot =~ a(b"),
            ("empty", ""),
            ("whitespace alone", "   "),
            ("a subject with no test", "attribute:slot"),
            ("a test with no value", "attribute:slot =="),
            ("a truncated negation", "not "),
            ("a truncated group", "(attribute:slot == alpha"),
            ("a group that was never opened", "attribute:slot == alpha)"),
            ("a list that was never closed", "attribute:slot in [alpha"),
            ("a dangling join", "attribute:slot == alpha and"),
            ("a pattern with no pattern", "attribute:slot =~"),
            ("an operator this grammar has no spelling for", "attribute:slot <> alpha"),
        ];
        for (case, expression) in rows {
            assert!(
                !selects(expression, &host),
                "case {case:?}: expected text that is no expression to select nothing, and it \
                 selected the candidate"
            );
        }
        // The same expression with one pattern test FEWER still reads, so the bound refuses
        // the count rather than the test.
        let within_patterns = ["attribute:slot =~ alpha.*"; MAX_PATTERN_TESTS].join(" or ");
        assert!(
            selects(&within_patterns, &host),
            "case within the pattern-test bound: expected {MAX_PATTERN_TESTS} pattern tests to \
             be read"
        );
        // One group inside the bound still reads, so the bound refuses depth rather than
        // parentheses.
        let grouped = format!(
            "{}attribute:slot == alpha{}",
            "(".repeat(MAX_EXPRESSION_DEPTH - 1),
            ")".repeat(MAX_EXPRESSION_DEPTH - 1)
        );
        assert!(
            selects(&grouped, &host),
            "case within the depth bound: expected an expression nested {} deep to be read",
            MAX_EXPRESSION_DEPTH - 1
        );
    }
}
