// SPDX-License-Identifier: CC0-1.0

//! X-Ray's filter-expression language, as `crate::state`'s own module docs for
//! this module describe it: the grammar, the keyword catalog, the bounds on an
//! expression and the wording of every refusal that follows from them.

/// The longest expression this parser accepts, in CHARACTERS — the unit the
/// tokenizer walks, so the bound and the parsed unit agree whatever the
/// encoding. `FilterExpression` carries no modelled length bound, so this is
/// the emulator's own: it keeps one request from driving unbounded parsing.
pub const MAX_LENGTH: usize = 4_096;

/// The deepest nesting of `(…)` / `{…}` this parser accepts, for the same
/// reason — a bound on caller-driven work, not a published limit.
pub const MAX_DEPTH: usize = 32;

/// The fields a filter expression may address, from AWS's X-Ray "Using
/// filter expressions" keyword reference: the boolean request keywords
/// (`ok`, `error`, `fault`, `throttle`, `partial`), the numeric ones
/// (`duration`, `responsetime`, `http.status`, `coverage`), the string ones
/// (the rest of `http.*`, `user`, `resource.arn`, `trace_id`), the complex
/// keywords that take arguments (`service`, `edge`, `id`, `group`) and the
/// members addressable inside one of their blocks (`name`, `type`,
/// `message`, `account.id`, `service.*`, `edge.*`).
///
/// A field NOT reachable from this catalog is not indexed by X-Ray, and an
/// expression addressing one is refused — `metadata.<key>` is the ordinary
/// case: a segment's metadata is stored but never indexed, so no filter can
/// select on it.
const KEYWORDS: &[&str] = &[
    "account.id",
    "coverage",
    "duration",
    "edge",
    "edge.destination",
    "edge.source",
    "error",
    "fault",
    "group",
    "http.clientip",
    "http.method",
    "http.status",
    "http.url",
    "http.useragent",
    "id",
    "message",
    "name",
    "ok",
    "partial",
    "resource.arn",
    "responsetime",
    "service",
    "service.account.id",
    "service.name",
    "service.type",
    "throttle",
    "trace_id",
    "type",
    "user",
];

/// Keyword roots that take a caller-chosen suffix: an annotation key
/// (`annotation.<key>`) and a root-cause path (`rootcause.<…>`).
const KEYWORD_PREFIXES: &[&str] = &["annotation.", "rootcause."];

/// The keyword whose caller-chosen key may also be written as a SUBSCRIPT —
/// `annotation[<key>]` for `annotation.<key>` — which is the form AWS's
/// filter-expression reference writes an annotation predicate in.
const SUBSCRIPTED_KEYWORD: &str = "annotation";

/// The comparison operators written as words, from the same reference's
/// string operators. They sit beside `=`, `!=`, `<`, `<=`, `>` and `>=`.
const WORD_COMPARISONS: &[(&str, Operator)] = &[
    ("contains", Operator::Contains),
    ("beginswith", Operator::BeginsWith),
    ("startswith", Operator::BeginsWith),
    ("endswith", Operator::EndsWith),
];

/// The operator `word` names, when it names one of the word comparisons.
fn word_comparison(word: &str) -> Option<Operator> {
    WORD_COMPARISONS
        .iter()
        .find(|(name, _)| word.eq_ignore_ascii_case(name))
        .map(|(_, operator)| *operator)
}

/// Whether `path` names a field a filter expression may address.
#[must_use]
pub fn is_indexed_field(path: &str) -> bool {
    KEYWORDS.contains(&path)
        || KEYWORD_PREFIXES
            .iter()
            .any(|prefix| path.len() > prefix.len() && path.starts_with(prefix))
}

/// Why a `FilterExpression` was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The expression was absent, empty or only whitespace. X-Ray treats an
    /// omitted `FilterExpression` and an empty one identically.
    Empty,
    /// The expression holds input this language does not admit, at the place
    /// the parse gave up: the line and the one-based column of that place,
    /// and the input read there.
    InvalidSymbol {
        /// The one-based line the parse gave up on.
        line: usize,
        /// The one-based column within that line.
        position: usize,
        /// The input read at that place and not admitted.
        symbol: String,
    },
    /// The expression broke a bound this emulator declares on how much
    /// parsing one request may drive ([`MAX_LENGTH`], [`MAX_DEPTH`]) —
    /// which is this emulator's limit rather than a refusal of the
    /// language, so it states the limit instead of a location in the input.
    Bound(String),
}

impl Error {
    /// What to tell the caller.
    ///
    /// A parse failure carries X-Ray's own template: the location the parse
    /// gave up at and the input symbol it could not read there, which is
    /// the actionable part of the refusal — it points at the characters that
    /// broke the expression. The empty case carries X-Ray's fixed wording,
    /// and a bound this emulator adds states that bound.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::Empty => "Filter Expression is empty".to_string(),
            Self::InvalidSymbol {
                line,
                position,
                symbol,
            } => format!(
                "Error Location: line {line}, position {position} : Invalid input symbol: '{symbol}'"
            ),
            Self::Bound(detail) => format!("Invalid filter expression: {detail}"),
        }
    }
}

/// The refusal for input at character offset `at` of `expression` that this
/// language does not admit: where that offset falls, and the `symbol` read
/// there.
fn invalid_symbol(expression: &[char], at: usize, symbol: String) -> Error {
    let before = expression.get(..at.min(expression.len())).unwrap_or_default();
    Error::InvalidSymbol {
        line: 1 + before.iter().filter(|character| **character == '\n').count(),
        position: before
            .iter()
            .rev()
            .take_while(|character| **character != '\n')
            .count()
            + 1,
        symbol,
    }
}

/// The punctuation a token may begin with, beside the two string quotes —
/// the lexemes [`could_begin_a_token`] judges a run of input against.
const PUNCTUATION: &[&str] = &[
    "\"", "'", "(", ")", "{", "}", "[", "]", ",", ":", "=", "!", "!=", "<", "<=", ">",
    ">=",
];

/// The words that are not keyword paths: the boolean operators, the boolean
/// literals, and the word comparisons [`WORD_COMPARISONS`] names.
const WORD_TOKENS: &[&str] = &[
    "and", "or", "not", "true", "false", "contains", "beginswith", "startswith", "endswith",
];

/// Whether `text` could still grow into a token of this language: some
/// keyword, word token or punctuation mark begins with it, or it is a
/// keyword root followed by a caller-chosen suffix (`annotation.<key>`).
///
/// This is what decides how much input a refusal reports: a tokenizer reads
/// as far as a token could still reach and names what it had read when the
/// next character could no longer belong to one.
fn could_begin_a_token(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let lowered = text.to_ascii_lowercase();
    KEYWORDS.iter().any(|keyword| keyword.starts_with(&lowered))
        || WORD_TOKENS.iter().any(|word| word.starts_with(&lowered))
        || KEYWORD_PREFIXES
            .iter()
            .any(|prefix| prefix.starts_with(&lowered) || lowered.starts_with(prefix))
        || PUNCTUATION.iter().any(|mark| mark.starts_with(text))
}

/// The input a tokenizer reports when it cannot read a token at `rest`: the
/// longest run there that could still have become one
/// ([`could_begin_a_token`]), plus the character that could not belong to
/// it — which is what X-Ray reports for a word that begins a keyword and
/// then leaves it (`met` for an expression addressing `metadata.<key>`, `si`
/// for one beginning a word `si…`).
///
/// A word that begins NO keyword of the language has no such run, and is
/// reported by its first [`MAX_REPORTED_WORD_CHARACTERS`] characters, or by
/// the whole word when it is shorter (`lat` for a word beginning `lat`),
/// rather than by its first character alone. A character no token can begin
/// with is reported on its own.
fn unreadable_symbol(rest: &[char]) -> String {
    let mut read = 0;
    for take in 1..=rest.len() {
        let candidate: String = rest[..take].iter().collect();
        if !could_begin_a_token(&candidate) {
            break;
        }
        read = take;
    }
    if read == 0 {
        let word = rest
            .iter()
            .take_while(|character| is_word_character(**character))
            .count();
        if word > 0 {
            return rest[..word.min(MAX_REPORTED_WORD_CHARACTERS)]
                .iter()
                .collect();
        }
    }
    rest[..(read + 1).min(rest.len())].iter().collect()
}

/// How many characters of a word that begins no keyword a refusal reports.
const MAX_REPORTED_WORD_CHARACTERS: usize = 3;

/// The characters a keyword path is written with, which is also what decides
/// where a word a refusal reports ends.
fn is_word_character(character: char) -> bool {
    character.is_alphanumeric() || "_.-".contains(character)
}

/// One lexical item.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// A bare word: a keyword path, or a label inside a keyword's arguments.
    Field(String),
    /// A quoted string literal.
    Text(String),
    /// A numeric literal.
    Number(f64),
    /// `true` / `false`.
    Boolean(bool),
    And,
    Or,
    Not,
    /// One of `=`, `!=`, `<`, `<=`, `>`, `>=`, or one of the string
    /// operators the same reference lists (`CONTAINS`, `BEGINSWITH`,
    /// `STARTSWITH`, `ENDSWITH`). WHICH comparison it is does not change
    /// whether the expression parses, but it does change what the
    /// expression MEANS, so the operator travels on the token for whoever
    /// evaluates the parsed tree.
    Comparison(Operator),
    OpenParen,
    CloseParen,
    OpenBrace,
    CloseBrace,
    /// `[`, which opens a subscripted keyword's key.
    OpenBracket,
    /// `]`, which closes one.
    CloseBracket,
    Comma,
    Colon,
}

/// Which comparison a predicate makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    /// `=`
    Equal,
    /// `!=`
    NotEqual,
    /// `<`
    Less,
    /// `<=`
    LessOrEqual,
    /// `>`
    Greater,
    /// `>=`
    GreaterOrEqual,
    /// `CONTAINS`
    Contains,
    /// `BEGINSWITH` / `STARTSWITH` — the same operator under two names.
    BeginsWith,
    /// `ENDSWITH`
    EndsWith,
}

/// One value a comparison or an argument carries.
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// A quoted string.
    Text(String),
    /// A number.
    Number(f64),
    /// `true` / `false`.
    Boolean(bool),
    /// Another indexed field, as `id(name: …)`'s arguments may name.
    Field(String),
    /// An `id(…)` function naming ONE entity, which is the other way the
    /// complex keywords name theirs: AWS's filter-expression reference writes
    /// a service scope as `service("name")` and as
    /// `service(id(name: "name", type: "type"))`, and an edge scope as
    /// `edge("source", "destination")` and as `edge(id(…), id(…))`, so the
    /// two spellings of one scope parse to one argument list.
    Entity(EntityId),
}

/// One argument of a complex keyword, labelled as in `id(name: "svc")` or
/// positional as in `service("svc", "AWS::EC2::Instance")`.
#[derive(Debug, Clone, PartialEq)]
pub struct Argument {
    /// The member the argument names, when it was labelled.
    pub label: Option<String>,
    /// The value it carries.
    pub value: Operand,
}

/// A parsed expression.
///
/// This is the ONE tree the crate parses this language into: `validate`
/// answers from it, and `crate::state::filter` evaluates it. `AND` binds
/// tighter than `OR`, and each associates left to right.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// `left AND right`.
    And(Box<Node>, Box<Node>),
    /// `left OR right`.
    Or(Box<Node>, Box<Node>),
    /// `NOT inner`, written either as the word or as `!`.
    Not(Box<Node>),
    /// `annotation[<key>]`: whether the field the subscript names is SET at
    /// all, whatever value it holds — the unary predicate form, which makes
    /// no comparison.
    Exists {
        /// The field's path, as the dotted form writes it.
        path: String,
    },
    /// `keyword [ ( arguments ) ] [ { block } | comparison operand ]`.
    Predicate {
        /// The keyword's path, which [`is_indexed_field`] accepted.
        path: String,
        /// Its arguments, when it is a complex keyword.
        arguments: Vec<Argument>,
        /// The expression its `{ … }` block scopes, when it carries one.
        block: Option<Box<Node>>,
        /// The comparison it makes, when it makes one.
        comparison: Option<(Operator, Operand)>,
    },
}

/// One lexical item and the span of the expression it occupies, in
/// characters — which is what lets a refusal name the place the parse gave
/// up and the input it had read there.
#[derive(Debug, Clone, PartialEq)]
struct Spanned {
    /// The item.
    token: Token,
    /// The character offset the item starts at.
    start: usize,
    /// The character offset just past the item.
    end: usize,
}

/// Split `expression` into tokens, refusing anything that is not one at the
/// place it was read.
fn tokenize(characters: &[char]) -> Result<Vec<Spanned>, Error> {
    let mut tokens: Vec<Spanned> = Vec::new();
    let mut at = 0;
    // Push one token, remembering the span it occupies. Called once the
    // walk has stepped past the item, so `at` is its end.
    macro_rules! push {
        ($start:expr, $token:expr) => {
            tokens.push(Spanned {
                token: $token,
                start: $start,
                end: at,
            })
        };
    }
    while at < characters.len() {
        let character = characters[at];
        let start = at;
        match character {
            whitespace if whitespace.is_whitespace() => at += 1,
            '"' | '\'' => {
                at += 1;
                let mut text = String::new();
                loop {
                    match characters.get(at) {
                        // A string the expression never closes runs to the
                        // end of the input, so that whole run is the input
                        // read and not admitted.
                        None => {
                            return Err(invalid_symbol(
                                characters,
                                start,
                                characters[start..].iter().collect(),
                            ))
                        }
                        Some('\\') => {
                            let Some(escaped) = characters.get(at + 1) else {
                                return Err(invalid_symbol(
                                    characters,
                                    start,
                                    characters[start..].iter().collect(),
                                ));
                            };
                            text.push(*escaped);
                            at += 2;
                        }
                        Some(&closing) if closing == character => {
                            at += 1;
                            break;
                        }
                        Some(&other) => {
                            text.push(other);
                            at += 1;
                        }
                    }
                }
                push!(start, Token::Text(text));
            }
            '(' => {
                at += 1;
                push!(start, Token::OpenParen);
            }
            ')' => {
                at += 1;
                push!(start, Token::CloseParen);
            }
            '{' => {
                at += 1;
                push!(start, Token::OpenBrace);
            }
            '}' => {
                at += 1;
                push!(start, Token::CloseBrace);
            }
            '[' => {
                at += 1;
                push!(start, Token::OpenBracket);
            }
            ']' => {
                at += 1;
                push!(start, Token::CloseBracket);
            }
            ',' => {
                at += 1;
                push!(start, Token::Comma);
            }
            ':' => {
                at += 1;
                push!(start, Token::Colon);
            }
            '=' => {
                at += 1;
                push!(start, Token::Comparison(Operator::Equal));
            }
            // The boolean operators, written as the DOUBLED symbols: a
            // filter expression may join its terms with `&&` and `||`
            // exactly as with `AND` and `OR`, so an expression written that
            // way is read rather than refused. A single `&` or `|` joins
            // nothing and is not of the language.
            conjunction @ ('&' | '|') => {
                if characters.get(at + 1) != Some(&conjunction) {
                    return Err(invalid_symbol(
                        characters,
                        start,
                        unreadable_symbol(&characters[start..]),
                    ));
                }
                at += 2;
                push!(
                    start,
                    if conjunction == '&' {
                        Token::And
                    } else {
                        Token::Or
                    }
                );
            }
            '<' | '>' => {
                let inclusive = characters.get(at + 1) == Some(&'=');
                at += usize::from(inclusive) + 1;
                push!(
                    start,
                    Token::Comparison(match (character, inclusive) {
                        ('<', false) => Operator::Less,
                        ('<', true) => Operator::LessOrEqual,
                        (_, false) => Operator::Greater,
                        (_, true) => Operator::GreaterOrEqual,
                    })
                );
            }
            // `!` is the language's NEGATION operator, the symbol spelling
            // of `NOT`, and `!=` is the inequality comparison: which of the
            // two was written is decided by the character after it, so the
            // longer lexeme wins and a bare `!` is read as the operator
            // rather than refused.
            '!' => {
                if characters.get(at + 1) == Some(&'=') {
                    at += 2;
                    push!(start, Token::Comparison(Operator::NotEqual));
                } else {
                    at += 1;
                    push!(start, Token::Not);
                }
            }
            digit
                if digit.is_ascii_digit()
                    || (digit == '-'
                        && characters.get(at + 1).is_some_and(char::is_ascii_digit)) =>
            {
                at += 1;
                while characters
                    .get(at)
                    .is_some_and(|next| next.is_ascii_digit() || *next == '.')
                {
                    at += 1;
                }
                let literal: String = characters[start..at].iter().collect();
                let Ok(number) = literal.parse::<f64>() else {
                    return Err(invalid_symbol(characters, start, literal));
                };
                push!(start, Token::Number(number));
            }
            word if word.is_alphabetic() || word == '_' => {
                while characters
                    .get(at)
                    .is_some_and(|next| next.is_alphanumeric() || "_.-".contains(*next))
                {
                    at += 1;
                }
                let word: String = characters[start..at].iter().collect();
                let token = if word.eq_ignore_ascii_case("and") {
                    Token::And
                } else if word.eq_ignore_ascii_case("or") {
                    Token::Or
                } else if word.eq_ignore_ascii_case("not") {
                    Token::Not
                } else if word.eq_ignore_ascii_case("true") {
                    Token::Boolean(true)
                } else if word.eq_ignore_ascii_case("false") {
                    Token::Boolean(false)
                } else if let Some(operator) = word_comparison(&word) {
                    Token::Comparison(operator)
                } else {
                    Token::Field(word)
                };
                push!(start, token);
            }
            _ => {
                return Err(invalid_symbol(
                    characters,
                    start,
                    unreadable_symbol(&characters[start..]),
                ));
            }
        }
    }
    Ok(tokens)
}

/// The recursive-descent walk over the tokens.
///
/// ```text
/// expression := term (("AND" | "OR") term)*
/// term       := ("NOT" | "!") term | "(" expression ")" | predicate | existence
/// predicate  := keyword ["(" arguments ")"] ["{" expression "}" | comparison operand]
/// existence  := "annotation" "[" key "]"
/// arguments  := argument ("," argument)*
/// argument   := [label ":"] operand | id
/// operand    := text | number | boolean | keyword
/// ```
struct Parser<'a> {
    /// The expression's characters, so a refusal can name where in the
    /// input the walk gave up and what it was reading there.
    source: &'a [char],
    tokens: Vec<Spanned>,
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|spanned| &spanned.token)
    }

    /// Where the item the walk is looking at begins — the end of the input
    /// when there is none left.
    fn peek_start(&self) -> usize {
        self.tokens
            .get(self.at)
            .map_or(self.source.len(), |spanned| spanned.start)
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.peek() == Some(token) {
            self.at += 1;
            return true;
        }
        false
    }

    /// The refusal for the item the walk cannot read: located where that
    /// item begins, and naming the item itself — the input symbol that
    /// could not stand there. When the expression ran OUT before the grammar
    /// did there is no symbol to name, so the refusal is located at the end
    /// of the input and names the whole expression.
    fn invalid(&self) -> Error {
        match self.tokens.get(self.at) {
            Some(spanned) => invalid_symbol(
                self.source,
                spanned.start,
                self.source
                    .get(spanned.start..spanned.end)
                    .unwrap_or_default()
                    .iter()
                    .collect(),
            ),
            None => invalid_symbol(
                self.source,
                self.source.len(),
                self.source.iter().collect(),
            ),
        }
    }

    /// The refusal for input at `start` that is not a token of this
    /// language at all, as the tokenizer states one: the run it could read
    /// there and the character that broke it.
    fn unreadable_at(&self, start: usize) -> Error {
        invalid_symbol(
            self.source,
            start,
            unreadable_symbol(self.source.get(start..).unwrap_or_default()),
        )
    }

    fn expect(&mut self, token: &Token) -> Result<(), Error> {
        if self.eat(token) {
            return Ok(());
        }
        Err(self.invalid())
    }

    /// ```text
    /// selector := "service" "(" entity ["," text] ")"
    ///           | "edge" "(" entity "," entity ")"
    ///           | entity
    /// ```
    ///
    /// Each entity is named in either spelling this language names one in
    /// ([`Self::entity_id`]), so a selector reads exactly the text the
    /// boolean expression above reads for the same functions.
    fn entity_selector(&mut self) -> Result<EntitySelector, Error> {
        let start = self.peek_start();
        let Some(Token::Field(function)) = self.peek().cloned() else {
            return Err(self.invalid());
        };
        match function.as_str() {
            ENTITY_ID_FUNCTION => Ok(EntitySelector::Service(self.entity_id()?)),
            "service" => {
                self.at += 1;
                self.expect(&Token::OpenParen)?;
                let mut entity = self.entity_id()?;
                // The second argument the named spelling takes —
                // `service("name", "type")` — narrows the entity to one
                // type, which is what the `type` member of an `id(…)` does
                // and what the same function's second argument does in the
                // boolean expression above.
                if self.eat(&Token::Comma) {
                    let at = self.peek_start();
                    let Operand::Text(kind) = self.operand()? else {
                        return Err(self.unreadable_at(at));
                    };
                    entity.r#type = Some(kind);
                }
                self.expect(&Token::CloseParen)?;
                Ok(EntitySelector::Service(entity))
            }
            "edge" => {
                self.at += 1;
                self.expect(&Token::OpenParen)?;
                let source = self.entity_id()?;
                self.expect(&Token::Comma)?;
                let destination = self.entity_id()?;
                self.expect(&Token::CloseParen)?;
                Ok(EntitySelector::Edge {
                    source,
                    destination,
                })
            }
            _ => Err(self.unreadable_at(start)),
        }
    }

    /// ```text
    /// entity   := "id" "(" argument ("," argument)* ")" | text
    /// argument := label ":" text
    /// ```
    ///
    /// The two spellings ONE entity is named in: the `id(…)` function
    /// labelling the entity's members, and the entity's NAME as a quoted
    /// string — the spelling AWS's filter-expression reference writes
    /// `service("name")` in, and the one the boolean expression above reads
    /// as the argument of those same functions. Both are read here, so a
    /// text this crate accepts as a group's `FilterExpression` is accepted
    /// as an entity selector too.
    fn entity_id(&mut self) -> Result<EntityId, Error> {
        let start = self.peek_start();
        match self.peek() {
            Some(Token::Field(function)) if function == ENTITY_ID_FUNCTION => self.at += 1,
            // A quoted string names the entity by its name alone:
            // `service("name")` names what `service(id(name: "name"))` does.
            Some(Token::Text(_)) => {
                let Operand::Text(name) = self.operand()? else {
                    return Err(self.unreadable_at(start));
                };
                return Ok(EntityId {
                    name: Some(name),
                    ..EntityId::default()
                });
            }
            Some(_) => return Err(self.unreadable_at(start)),
            None => return Err(self.invalid()),
        }
        self.expect(&Token::OpenParen)?;
        let mut entity = EntityId::default();
        loop {
            let label_at = self.peek_start();
            let Some(Token::Field(label)) = self.peek().cloned() else {
                return Err(self.invalid());
            };
            self.at += 1;
            self.expect(&Token::Colon)?;
            let value_at = self.peek_start();
            let Operand::Text(value) = self.operand()? else {
                return Err(self.unreadable_at(value_at));
            };
            match label.as_str() {
                "name" => entity.name = Some(value),
                "type" => entity.r#type = Some(value),
                "account.id" => entity.account_id = Some(value),
                _ => return Err(self.unreadable_at(label_at)),
            }
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::CloseParen)?;
        Ok(entity)
    }

    fn expression(&mut self, depth: usize) -> Result<Node, Error> {
        // The terms and the operators between them, folded below so `AND`
        // binds tighter than `OR` while the WALK stays exactly what it was:
        // which expressions parse does not depend on the fold.
        let mut terms = vec![self.term(depth)?];
        let mut operators: Vec<Token> = Vec::new();
        while let Some(operator @ (Token::And | Token::Or)) = self.peek().cloned() {
            self.at += 1;
            operators.push(operator);
            terms.push(self.term(depth)?);
        }
        Ok(fold(terms, &operators))
    }

    fn term(&mut self, depth: usize) -> Result<Node, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Bound(format!(
                "nested more than {MAX_DEPTH} levels deep"
            )));
        }
        let start = self.peek_start();
        match self.peek().cloned() {
            Some(Token::Not) => {
                self.at += 1;
                Ok(Node::Not(Box::new(self.term(depth + 1)?)))
            }
            Some(Token::OpenParen) => {
                self.at += 1;
                let inner = self.expression(depth + 1)?;
                self.expect(&Token::CloseParen)?;
                Ok(inner)
            }
            Some(Token::Field(path)) => {
                self.at += 1;
                if path == SUBSCRIPTED_KEYWORD && self.peek() == Some(&Token::OpenBracket) {
                    return self.subscripted(path, start, depth);
                }
                self.predicate(path, start, depth)
            }
            _ => Err(self.invalid()),
        }
    }

    /// A keyword whose caller-chosen key is written as a SUBSCRIPT:
    /// `annotation[<key>]` names the same field as `annotation.<key>`, so
    /// the two forms are read as one path and whatever follows reads exactly
    /// as it does after the dotted form. The bare form — a subscript with no
    /// comparison after it — is the unary predicate: the field is SET.
    ///
    /// ```text
    /// existence := "annotation" "[" key "]"
    /// key       := word | text
    /// ```
    ///
    /// The key is the caller's own data rather than a name of this language,
    /// so it is read as whatever was WRITTEN between the brackets: the word
    /// there, whichever lexeme the tokenizer made of it — a key spelling
    /// `true`, `and` or `contains` is still that key — or, quoted, whatever
    /// the quotes hold, which is how a key no bare word can spell is written.
    fn subscripted(&mut self, root: String, start: usize, depth: usize) -> Result<Node, Error> {
        self.expect(&Token::OpenBracket)?;
        let Some(written) = self.tokens.get(self.at).cloned() else {
            return Err(self.invalid());
        };
        let key = match &written.token {
            Token::Text(text) => text.clone(),
            _ => {
                let word: String = self
                    .source
                    .get(written.start..written.end)
                    .unwrap_or_default()
                    .iter()
                    .collect();
                if !word.chars().all(is_word_character) {
                    return Err(self.invalid());
                }
                word
            }
        };
        self.at += 1;
        self.expect(&Token::CloseBracket)?;
        let path = format!("{root}.{key}");
        // A subscript that names NO key — an empty quoted one — addresses no
        // field, so it is refused where the keyword was read, exactly as a
        // word that names no field of the language is.
        if !is_indexed_field(&path) {
            return Err(self.unreadable_at(start));
        }
        if matches!(self.peek(), Some(Token::Comparison(_))) {
            return self.predicate(path, start, depth);
        }
        Ok(Node::Exists { path })
    }

    fn predicate(&mut self, path: String, start: usize, depth: usize) -> Result<Node, Error> {
        // A word that names no field of the language is not a keyword this
        // grammar has a token for at all, so it is reported where it was
        // read rather than as a field that merely is not indexed.
        if !is_indexed_field(&path) {
            return Err(self.unreadable_at(start));
        }
        let arguments = if self.eat(&Token::OpenParen) {
            self.arguments()?
        } else {
            Vec::new()
        };
        if self.eat(&Token::OpenBrace) {
            let block = self.expression(depth + 1)?;
            self.expect(&Token::CloseBrace)?;
            return Ok(Node::Predicate {
                path,
                arguments,
                block: Some(Box::new(block)),
                comparison: None,
            });
        }
        let comparison = match self.peek() {
            Some(Token::Comparison(operator)) => {
                let operator = *operator;
                self.at += 1;
                Some((operator, self.operand()?))
            }
            _ => None,
        };
        Ok(Node::Predicate {
            path,
            arguments,
            block: None,
            comparison,
        })
    }

    fn arguments(&mut self) -> Result<Vec<Argument>, Error> {
        let mut arguments = Vec::new();
        loop {
            // An argument that is itself an `id(…)` function, as in
            // `service(id(name: "svc", type: "AWS::EC2::Instance"))`: the
            // entity it names is read by the one reading of that function
            // ([`Self::entity_id`]), which is what makes the two spellings of
            // one scope the same argument list.
            if self.names_an_entity_id() {
                arguments.push(Argument {
                    label: None,
                    value: Operand::Entity(self.entity_id()?),
                });
                if !self.eat(&Token::Comma) {
                    break;
                }
                continue;
            }
            // A labelled argument, as in `id(name: "svc", type: "AWS::EC2")`.
            // The label is a member of the keyword, not a field of its own,
            // so it is not looked up in the catalog.
            let mut label = None;
            if let (Some(Token::Field(name)), Some(Token::Colon)) = (
                self.peek(),
                self.tokens.get(self.at + 1).map(|spanned| &spanned.token),
            ) {
                label = Some(name.clone());
                self.at += 2;
            }
            arguments.push(Argument {
                label,
                value: self.operand()?,
            });
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::CloseParen)?;
        Ok(arguments)
    }

    /// Whether the walk is looking at an `id(…)` function: that keyword
    /// followed by its own opening parenthesis, which is what tells it apart
    /// from the bare `id` keyword an argument may also name.
    fn names_an_entity_id(&self) -> bool {
        matches!(self.peek(), Some(Token::Field(function)) if function == ENTITY_ID_FUNCTION)
            && self.tokens.get(self.at + 1).map(|spanned| &spanned.token)
                == Some(&Token::OpenParen)
    }

    fn operand(&mut self) -> Result<Operand, Error> {
        let start = self.peek_start();
        let operand = match self.peek().cloned() {
            Some(Token::Text(text)) => Operand::Text(text),
            Some(Token::Number(number)) => Operand::Number(number),
            Some(Token::Boolean(value)) => Operand::Boolean(value),
            Some(Token::Field(path)) => {
                if !is_indexed_field(&path) {
                    return Err(self.unreadable_at(start));
                }
                Operand::Field(path)
            }
            _ => return Err(self.invalid()),
        };
        self.at += 1;
        Ok(operand)
    }
}

/// Fold a flat `term (AND|OR term)*` sequence into a tree in which `AND`
/// binds tighter than `OR`, each associating left to right.
fn fold(terms: Vec<Node>, operators: &[Token]) -> Node {
    let mut disjuncts: Vec<Node> = Vec::new();
    let mut conjunct: Option<Node> = None;
    for (at, term) in terms.into_iter().enumerate() {
        match at.checked_sub(1).map(|before| &operators[before]) {
            // The first term opens the first conjunction.
            None => conjunct = Some(term),
            Some(Token::And) => {
                conjunct = Some(match conjunct.take() {
                    Some(left) => Node::And(Box::new(left), Box::new(term)),
                    None => term,
                });
            }
            // An `OR` closes the conjunction built so far.
            _ => {
                if let Some(left) = conjunct.take() {
                    disjuncts.push(left);
                }
                conjunct = Some(term);
            }
        }
    }
    if let Some(last) = conjunct {
        disjuncts.push(last);
    }
    let mut walk = disjuncts.into_iter();
    let first = walk
        .next()
        .expect("a parsed expression holds at least one term");
    walk.fold(first, |left, right| {
        Node::Or(Box::new(left), Box::new(right))
    })
}

/// Parse `expression` into the one tree this crate reads it as, answering
/// `Ok` only for an expression X-Ray would accept.
///
/// An ABSENT expression is the same refusal as an empty one — X-Ray treats
/// the two identically — so a handler passes `unwrap_or_default()` here
/// rather than skipping the check when the member is `None`.
pub fn parse(expression: &str) -> Result<Node, Error> {
    if expression.trim().is_empty() {
        return Err(Error::Empty);
    }
    if expression.chars().count() > MAX_LENGTH {
        return Err(Error::Bound(format!(
            "longer than the {MAX_LENGTH} characters this emulator parses"
        )));
    }
    let characters: Vec<char> = expression.chars().collect();
    let mut parser = Parser {
        source: &characters,
        tokens: tokenize(&characters)?,
        at: 0,
    };
    let node = parser.expression(0)?;
    if parser.peek().is_some() {
        return Err(parser.invalid());
    }
    Ok(node)
}

/// Whether `expression` is one X-Ray would accept, for a surface that only
/// STORES it: [`parse`] with the tree thrown away.
pub fn validate(expression: &str) -> Result<(), Error> {
    parse(expression).map(drop)
}

/// The keyword that names ONE entity by its labelled members, in both
/// productions of this language: `id(name: "…", type: "…")`.
const ENTITY_ID_FUNCTION: &str = "id";

/// Which entities of the recorded traffic an aggregation covers.
///
/// `GetTimeSeriesServiceStatistics$EntitySelectorExpression` is "a filter
/// expression defining entities that will be aggregated for statistics.
/// Supports ID, service, and edge functions" — a production of its own over
/// the same lexis as the boolean expression above, so it is read here, by the
/// same tokenizer, and refused in the same words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntitySelector {
    /// `id(…)` on its own, or wrapped in `service(…)`: the segments of the
    /// service it names.
    Service(EntityId),
    /// `edge(id(…), id(…))`: the calls that reached the second entity from
    /// the first.
    Edge {
        /// The entity the calls came from.
        source: EntityId,
        /// The entity they reached, whose segments the aggregate counts.
        destination: EntityId,
    },
}

/// What one `id(…)` function names: each member it labels is one the entity
/// has to match, and a member it omits narrows nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EntityId {
    /// `id(name: "…")`: the service's name.
    pub name: Option<String>,
    /// `id(type: "…")`: the service's type.
    pub r#type: Option<String>,
    /// `id(account.id: "…")`: the account the service runs in.
    pub account_id: Option<String>,
}

/// Parse an `EntitySelectorExpression` into the entities it names, answering
/// `Ok` only for a selector X-Ray would accept.
pub fn parse_entity_selector(expression: &str) -> Result<EntitySelector, Error> {
    if expression.trim().is_empty() {
        return Err(Error::Empty);
    }
    if expression.chars().count() > MAX_LENGTH {
        return Err(Error::Bound(format!(
            "longer than the {MAX_LENGTH} characters this emulator parses"
        )));
    }
    let characters: Vec<char> = expression.chars().collect();
    let mut parser = Parser {
        source: &characters,
        tokens: tokenize(&characters)?,
        at: 0,
    };
    let selector = parser.entity_selector()?;
    if parser.peek().is_some() {
        return Err(parser.invalid());
    }
    Ok(selector)
}
