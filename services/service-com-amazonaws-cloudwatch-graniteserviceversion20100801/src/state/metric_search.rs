// SPDX-License-Identifier: CC0-1.0

//! The SEARCH expression a `SEARCH('<query>', '<stat>', <period>)` call carries: the query's
//! own grammar, and what makes one series of the store a match for it.
//!
//! "`SEARCH('{Namespace, DimensionName1, DimensionName2} MetricName=\"name\"', 'Stat',
//! period)`" (Metric Math Syntax and Functions) — the optional `{…}` schema fixes the
//! namespace and the EXACT set of dimension names a matching series carries, and the rest of
//! the query is a BOOLEAN expression over search terms: "You can use AND, OR and NOT", and a
//! parenthesised group is one operand of the expression it sits in, however deeply the groups
//! nest. `OR` binds loosest, `AND` — written out, or implied by two terms standing side by
//! side — binds tighter, and `NOT` binds tightest, so `a OR b AND c` is `a OR (b AND c)` while
//! a group says what nothing else can: `(a OR b) AND c`.
//!
//! A term is matched against TOKENS rather than against text. Every name of a series — its
//! metric name, its namespace and each of its dimension names and values — is split into
//! tokens on its own non-alphanumeric and case boundaries, and the names of its consecutive
//! tokens joined back together are tokens of it too; a term is split by the SAME rule before
//! the two are compared, without regard to case. So every delimiter form of one composite
//! name names the same tokens and matches it, while a term whose own split falls INSIDE a
//! token names a token the name does not carry and matches nothing. A quoted term is the one
//! exception: it names a value exactly, which is what makes `MetricName="Errors"` select that
//! metric and no other.
//!
//! The language is CloudWatch's own and no grammar for it is published outside the service, so
//! it is read here with a lexer and a recursive-descent reader rather than through a parser
//! crate — there is no crate that implements this dialect, as there is none for the metric math
//! that calls it ([`super::metric_math`]). Because the text is a caller's, the read is bounded
//! in three ways instead: the query's own length ([`MAX_QUERY_CHARS`]), how deeply its groups
//! may nest and how many negations may stand in front of one operand
//! ([`MAX_GROUP_NESTING`], which every recursive step is charged against), and a term match
//! that walks a name's parts once.

use std::collections::BTreeMap;

use super::metric_math::MathError;

/// A search query as the store matches series against it.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    /// The namespace a matching series is published under, when the query's schema fixes one.
    namespace: Option<String>,
    /// The exact set of dimension names a matching series carries, when the query gives a
    /// schema.
    dimension_names: Option<Vec<String>>,
    /// The boolean filter the query spells out, or `None` when it spells out no term at all —
    /// a query naming only a schema matches every series of that schema.
    filter: Option<Filter>,
}

impl SearchQuery {
    /// Whether the series this names is one the query matches.
    ///
    /// A schema fixes the namespace and the exact set of dimension NAMES; the filter narrows
    /// the match without fixing the rest of the series' identity, which is what makes a query
    /// naming one dimension match a series carrying more.
    pub fn matches(
        &self,
        namespace: &str,
        metric_name: &str,
        dimensions: &BTreeMap<String, String>,
    ) -> bool {
        if self
            .namespace
            .as_ref()
            .is_some_and(|wanted| wanted != namespace)
        {
            return false;
        }
        if let Some(names) = self.dimension_names.as_ref() {
            if dimensions.len() != names.len()
                || !names.iter().all(|name| dimensions.contains_key(name))
            {
                return false;
            }
        }
        self.filter
            .as_ref()
            .is_none_or(|filter| filter.holds(namespace, metric_name, dimensions))
    }
}

/// The boolean filter of a query: the operand tree its `AND`, `OR`, `NOT` and parenthesised
/// groups spell out.
#[derive(Debug, Clone)]
enum Filter {
    /// Every operand holds — what `AND`, and two terms standing side by side, mean.
    All(Vec<Filter>),
    /// At least one operand holds — what `OR` means.
    Any(Vec<Filter>),
    /// The operand does NOT hold.
    Not(Box<Filter>),
    /// One search term holds for the series.
    Term(SearchTerm),
}

impl Filter {
    /// Whether this filter holds for the series it names.
    fn holds(
        &self,
        namespace: &str,
        metric_name: &str,
        dimensions: &BTreeMap<String, String>,
    ) -> bool {
        match self {
            Self::All(operands) => operands
                .iter()
                .all(|operand| operand.holds(namespace, metric_name, dimensions)),
            Self::Any(operands) => operands
                .iter()
                .any(|operand| operand.holds(namespace, metric_name, dimensions)),
            Self::Not(operand) => !operand.holds(namespace, metric_name, dimensions),
            Self::Term(term) => term.holds(namespace, metric_name, dimensions),
        }
    }
}

/// One term of a search query: what part of a series' identity it is matched against.
#[derive(Debug, Clone)]
struct SearchTerm {
    /// What the term matches against.
    matcher: Matcher,
}

impl SearchTerm {
    /// Whether this term holds for the series it names.
    fn holds(
        &self,
        namespace: &str,
        metric_name: &str,
        dimensions: &BTreeMap<String, String>,
    ) -> bool {
        match &self.matcher {
            Matcher::MetricName(term) => term.matches(metric_name),
            Matcher::Namespace(term) => term.matches(namespace),
            Matcher::Dimension(name, term) => dimensions
                .get(name)
                .is_some_and(|value| term.matches(value)),
            Matcher::Anywhere(term) => {
                term.matches(metric_name)
                    || term.matches(namespace)
                    || dimensions
                        .iter()
                        .any(|(name, value)| term.matches(name) || term.matches(value))
            }
        }
    }
}

/// What one search term matches against.
#[derive(Debug, Clone)]
enum Matcher {
    /// The series' metric name.
    MetricName(Term),
    /// The series' namespace.
    Namespace(Term),
    /// The value of one of the series' dimensions, by the dimension's name.
    Dimension(String, Term),
    /// Anywhere in the series' identity: its metric name, its namespace, or one of its
    /// dimension names or values.
    Anywhere(Term),
}

/// One term's text: a quoted term names a value exactly, an unquoted one names TOKENS and
/// matches any name that carries them, in the term's own order and side by side.
#[derive(Debug, Clone)]
struct Term {
    /// The text the term carries.
    text: String,
    /// Whether the term was quoted, and so names a value exactly.
    exact: bool,
    /// The term's own tokens ([`tokens`]), which an unquoted term is matched by.
    tokens: Vec<String>,
}

impl Term {
    /// Whether `candidate` matches this term.
    ///
    /// A quoted term is the value itself. An unquoted one matches when the candidate's tokens
    /// CARRY the term's tokens: each of them is a token of the candidate — one of its split
    /// parts, or the parts of a run of them joined back together — and they follow one another
    /// without a gap ([`carries`]). A term whose own split falls inside one of the candidate's
    /// tokens therefore matches nothing, and every delimiter form of one composite matches it.
    fn matches(&self, candidate: &str) -> bool {
        if self.exact {
            return candidate == self.text;
        }
        if self.tokens.is_empty() {
            return false;
        }
        carries(&tokens(candidate), &self.tokens)
    }
}

/// Whether the tokens of one name carry `wanted`, the tokens of a term.
///
/// A term's token is a token of the name when it is one of the name's own split parts or the
/// joining of a RUN of consecutive parts — which is what makes the composite a token of the
/// name too — and the term's tokens have to follow one another through the name without a
/// gap, so a term naming the name's tokens out of order or with something between them is no
/// match.
fn carries(name: &[String], wanted: &[String]) -> bool {
    (0..name.len()).any(|start| covered_from(name, start, wanted))
}

/// Whether `wanted` is carried by `name` starting exactly at `start`.
fn covered_from(name: &[String], start: usize, wanted: &[String]) -> bool {
    let mut at = start;
    let mut remaining = wanted;
    while let Some((first, rest)) = remaining.split_first() {
        // The run starting here that joins to `first`: a part is never empty, so the joining
        // grows with every part and at most one run of them can equal it — which is what
        // keeps this walk linear in the name's parts.
        let mut joined = String::new();
        let mut after = None;
        for (index, part) in name.iter().enumerate().skip(at) {
            joined.push_str(part);
            if joined.len() > first.len() {
                break;
            }
            if joined == *first {
                after = Some(index + 1);
                break;
            }
        }
        let Some(after) = after else {
            return false;
        };
        at = after;
        remaining = rest;
    }
    true
}

/// The tokens one name of a series is split into, in order and in lower case.
///
/// A name is split on every non-alphanumeric character, and inside a run of alphanumerics on
/// the boundaries its own spelling draws: where a lower-case character is followed by an
/// upper-case one, where an acronym runs into a capitalised word, and where letters meet
/// digits. So `Network-Errors_2` and `NetworkErrors2` are split into the same three parts, and
/// a term carrying any delimiter form of a composite names the parts it joins.
fn tokens(name: &str) -> Vec<String> {
    let characters: Vec<char> = name.chars().collect();
    let mut found: Vec<String> = Vec::new();
    let mut current = String::new();
    for (index, character) in characters.iter().enumerate() {
        if !character.is_alphanumeric() {
            if !current.is_empty() {
                found.push(std::mem::take(&mut current));
            }
            continue;
        }
        let previous = index
            .checked_sub(1)
            .filter(|_| !current.is_empty())
            .and_then(|before| characters.get(before));
        if let Some(previous) = previous {
            let runs_into_a_word = previous.is_uppercase()
                && character.is_uppercase()
                && characters
                    .get(index + 1)
                    .is_some_and(|next| next.is_lowercase());
            let boundary = (previous.is_lowercase() && character.is_uppercase())
                || (previous.is_numeric() != character.is_numeric())
                || runs_into_a_word;
            if boundary {
                found.push(std::mem::take(&mut current));
            }
        }
        current.extend(character.to_lowercase());
    }
    if !current.is_empty() {
        found.push(current);
    }
    found
}

/// How deeply a query's parenthesised groups may nest, and how many `NOT`s may stand in front
/// of one operand. A query is caller-supplied text, so the read of it is bounded rather than
/// left to the stack.
const MAX_GROUP_NESTING: usize = 32;

/// The most characters one search query may carry.
///
/// A query reaches this module as a quoted argument of an expression, which is itself bounded
/// ([`super::metric_math::parse`] refuses a longer one), so this states the bound on the text
/// THIS grammar reads rather than relying on the caller's: everything below walks the query,
/// and the walk's own depth is charged against [`MAX_GROUP_NESTING`], so neither grows with a
/// longer request.
const MAX_QUERY_CHARS: usize = 2048;

/// Parse a `SEARCH` query, or say why it is not one.
pub fn parse_search_query(query: &str) -> Result<SearchQuery, MathError> {
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(MathError::new(format!(
            "a search expression is at most {MAX_QUERY_CHARS} characters long"
        )));
    }
    let mut parsed = SearchQuery::default();
    let rest = match query.trim().strip_prefix('{') {
        None => query.trim(),
        Some(schema) => {
            let Some((schema, rest)) = schema.split_once('}') else {
                return Err(MathError::new(
                    "the search expression's schema is not closed",
                ));
            };
            let mut parts = schema.split(',').map(str::trim).filter(|part| !part.is_empty());
            let Some(namespace) = parts.next() else {
                return Err(MathError::new(
                    "the search expression's schema names a namespace",
                ));
            };
            parsed.namespace = Some(unquote(namespace).text);
            parsed.dimension_names =
                Some(parts.map(|name| unquote(name).text).collect::<Vec<String>>());
            rest.trim()
        }
    };

    let lexemes = lex(rest);
    let mut reader = Reader {
        lexemes: &lexemes,
        index: 0,
        depth: 0,
    };
    parsed.filter = reader.filter()?;
    if reader.index < lexemes.len() {
        return Err(MathError::new(
            "the search expression closes a group it did not open",
        ));
    }
    Ok(parsed)
}

/// One lexeme of a query's filter: a group's two brackets, and the words between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lexeme<'query> {
    /// `(` — a group opens.
    Open,
    /// `)` — a group closes.
    Close,
    /// One word: a term, or one of the boolean operators spelled out.
    Word(&'query str),
}

/// Split a query's filter into its lexemes: whitespace and the group brackets separate words,
/// except inside a quoted value, which carries whatever characters it carries.
///
/// One pass over the query's characters, so reading a long query costs its length rather than
/// its square.
fn lex(query: &str) -> Vec<Lexeme<'_>> {
    let mut lexemes: Vec<Lexeme<'_>> = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    for (offset, current) in query.char_indices() {
        match quote {
            Some(open) if current == open => quote = None,
            Some(_) => {}
            None if current == '\'' || current == '"' => quote = Some(current),
            None if current == '(' || current == ')' || current.is_whitespace() => {
                if let Some(word) = word_between(query, start, offset) {
                    lexemes.push(word);
                }
                if current == '(' {
                    lexemes.push(Lexeme::Open);
                } else if current == ')' {
                    lexemes.push(Lexeme::Close);
                }
                start = offset + current.len_utf8();
            }
            None => {}
        }
    }
    if let Some(word) = word_between(query, start, query.len()) {
        lexemes.push(word);
    }
    lexemes
}

/// The word `query` spells between the two offsets, when it holds any characters at all.
fn word_between(query: &str, start: usize, end: usize) -> Option<Lexeme<'_>> {
    let text = query.get(start..end).unwrap_or_default().trim();
    (!text.is_empty()).then_some(Lexeme::Word(text))
}

/// The words that are OPERATORS of the filter rather than terms of it.
const AND: &str = "AND";
const OR: &str = "OR";
const NOT: &str = "NOT";

/// Whether `word` is the operator `operator`, which a query may spell in any case.
fn is_operator(word: &str, operator: &str) -> bool {
    word.eq_ignore_ascii_case(operator)
}

/// A reader over a filter's lexemes: the recursive descent that reads the boolean expression,
/// loosest operator first.
struct Reader<'query, 'lexemes> {
    /// The lexemes of the filter, in the order the query spells them.
    lexemes: &'lexemes [Lexeme<'query>],
    /// How far the read has got.
    index: usize,
    /// How many groups the read is inside, charged against [`MAX_GROUP_NESTING`].
    depth: usize,
}

impl<'query> Reader<'query, '_> {
    /// The whole filter, or `None` when there is no term at all to read.
    fn filter(&mut self) -> Result<Option<Filter>, MathError> {
        if self.peek().is_none() {
            return Ok(None);
        }
        self.any().map(Some)
    }

    /// `OR` binds loosest: the operands it joins are everything that binds tighter.
    fn any(&mut self) -> Result<Filter, MathError> {
        let mut operands = vec![self.all()?];
        while matches!(self.peek(), Some(Lexeme::Word(word)) if is_operator(word, OR)) {
            self.index += 1;
            operands.push(self.all()?);
        }
        Ok(one_of(operands, Filter::Any))
    }

    /// `AND` binds tighter than `OR`, and two operands standing side by side are joined by it
    /// whether or not the query spells it out.
    fn all(&mut self) -> Result<Filter, MathError> {
        let mut operands = vec![self.negated()?];
        loop {
            match self.peek() {
                None | Some(Lexeme::Close) => break,
                Some(Lexeme::Word(word)) if is_operator(word, OR) => break,
                Some(Lexeme::Word(word)) if is_operator(word, AND) => {
                    self.index += 1;
                    operands.push(self.negated()?);
                }
                Some(_) => operands.push(self.negated()?),
            }
        }
        Ok(one_of(operands, Filter::All))
    }

    /// `NOT` binds tightest, and negates the one operand after it.
    ///
    /// The `NOT`s in front of an operand are counted rather than recursed through, so a query
    /// stating a great many of them costs its own length and no stack: how many may stand
    /// there is bounded exactly as the nesting of groups is.
    fn negated(&mut self) -> Result<Filter, MathError> {
        let mut negations = 0usize;
        while matches!(self.peek(), Some(Lexeme::Word(word)) if is_operator(word, NOT)) {
            self.index += 1;
            negations += 1;
            if negations > MAX_GROUP_NESTING {
                return Err(MathError::new(format!(
                    "a search term carries at most {MAX_GROUP_NESTING} negations"
                )));
            }
        }
        let mut filter = self.operand()?;
        for _ in 0..negations {
            filter = Filter::Not(Box::new(filter));
        }
        Ok(filter)
    }

    /// One operand: a parenthesised group, or one term.
    fn operand(&mut self) -> Result<Filter, MathError> {
        match self.peek() {
            None => Err(MathError::new(
                "the search expression ends where a term was expected",
            )),
            Some(Lexeme::Close) => Err(MathError::new("the search expression has an empty group")),
            Some(Lexeme::Open) => {
                if self.depth >= MAX_GROUP_NESTING {
                    return Err(MathError::new(format!(
                        "the search expression nests groups more than {MAX_GROUP_NESTING} deep"
                    )));
                }
                self.index += 1;
                self.depth += 1;
                let inside = self.any()?;
                self.depth -= 1;
                if self.peek() != Some(Lexeme::Close) {
                    return Err(MathError::new(
                        "the search expression does not close a group it opened",
                    ));
                }
                self.index += 1;
                Ok(inside)
            }
            Some(Lexeme::Word(word)) => {
                self.index += 1;
                Ok(Filter::Term(term(word)?))
            }
        }
    }

    /// The next lexeme, without consuming it.
    fn peek(&self) -> Option<Lexeme<'query>> {
        self.lexemes.get(self.index).copied()
    }
}

/// `operands` as one filter: the operand itself when it is the only one, and `combine` of them
/// otherwise — so a filter's tree carries no node for an operator the query did not use.
fn one_of(mut operands: Vec<Filter>, combine: fn(Vec<Filter>) -> Filter) -> Filter {
    if operands.len() == 1 {
        return operands.remove(0);
    }
    combine(operands)
}

/// The term one word of a query states: `Key=Value` names the part of a series' identity it
/// matches against, and a bare word matches anywhere in that identity.
fn term(word: &str) -> Result<SearchTerm, MathError> {
    let matcher = match word.split_once('=') {
        Some((key, value)) => {
            let value = unquote(value.trim());
            match key.trim() {
                "MetricName" => Matcher::MetricName(value),
                "Namespace" => Matcher::Namespace(value),
                "" => return Err(MathError::new("a search term names what it matches")),
                dimension => Matcher::Dimension(dimension.to_string(), value),
            }
        }
        None => Matcher::Anywhere(unquote(word.trim())),
    };
    Ok(SearchTerm { matcher })
}

/// One term's text, whether it was quoted, and the tokens an unquoted one names.
fn unquote(text: &str) -> Term {
    for quote in ['\'', '"'] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return Term {
                text: inner.to_string(),
                exact: true,
                tokens: Vec::new(),
            };
        }
    }
    Term {
        text: text.to_string(),
        exact: false,
        tokens: tokens(text),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_search_query, tokens};
    use std::collections::BTreeMap;

    /// The dimension set of a series, from its `(name, value)` pairs.
    fn dimensions(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect()
    }

    /// RULE: a name is split on its own non-alphanumeric and case boundaries, so every
    /// delimiter form of one composite is split into the same parts.
    #[test]
    fn a_name_is_split_on_its_own_boundaries() {
        // (the name, the parts it is split into)
        let rows: [(&str, &[&str]); 8] = [
            ("Network-Errors_2", &["network", "errors", "2"]),
            ("network/errors", &["network", "errors"]),
            ("Network+Errors", &["network", "errors"]),
            ("NetworkErrors2", &["network", "errors", "2"]),
            ("CustomCount1", &["custom", "count", "1"]),
            ("couNT", &["cou", "nt"]),
            ("CPUUtilization", &["cpu", "utilization"]),
            ("DiskReads", &["disk", "reads"]),
        ];
        for (name, expected) in rows {
            let actual = tokens(name);
            assert_eq!(
                actual, expected,
                "case {name:?}: expected parts {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a term matches a name when the name carries the term's tokens — its own parts, or
    /// a run of them joined back together — one after another, so any delimiter form of a
    /// composite matches it and a term split inside a part matches nothing.
    #[test]
    fn a_term_matches_the_tokens_a_name_carries() {
        // (the term, the metric name, whether it matches)
        let rows: [(&str, &str, bool); 17] = [
            ("network-errors", "Network-Errors_2", true),
            ("network/errors", "Network-Errors_2", true),
            ("network+errors", "Network-Errors_2", true),
            ("Network_Errors", "Network-Errors_2", true),
            ("networkerrors", "Network-Errors_2", true),
            ("errors", "Network-Errors_2", true),
            ("network-errors", "DiskReads", false),
            // The term's tokens have to follow one another in the name's own order.
            ("errors-network", "Network-Errors_2", false),
            ("count", "CustomCount1", true),
            ("COUNT", "CustomCount1", true),
            ("CustomCount", "CustomCount1", true),
            ("Count1", "CustomCount1", true),
            ("customcount", "CustomCount1", true),
            ("count1", "CustomCount1", true),
            ("couNT", "CustomCount1", false),
            // Part of a token is no token of the name.
            ("cust", "CustomCount1", false),
            ("ustomCount", "CustomCount1", false),
        ];
        for (term, metric_name, expected) in rows {
            let query = parse_search_query(term).expect("the term is a search query");
            let actual = query.matches("Custom/Search", metric_name, &dimensions(&[]));
            assert_eq!(
                actual, expected,
                "case term {term:?} over {metric_name:?}: expected {expected}, got {actual}"
            );
        }
    }

    /// RULE: the filter is a boolean expression — `OR` loosest, `AND` (written or implied)
    /// tighter, `NOT` tightest — and a parenthesised group is one operand of the expression
    /// around it, however deeply the groups nest.
    #[test]
    fn a_group_is_one_operand_of_the_expression_around_it() {
        // (the series: its metric name, and the value of its FunctionName dimension)
        let series: [(&str, &str); 3] = [
            ("Errors", "ProjectB-api"),
            ("Invocations", "ProjectA-api"),
            ("Invocations", "Other-api"),
        ];
        // (the query, which of the series above it selects)
        let rows: [(&str, [bool; 3]); 7] = [
            ("(Errors OR Invocations)", [true, true, true]),
            (
                "MetricName=\"Errors\" OR (MetricName=\"Invocations\" AND (ProjectA OR ProjectB))",
                [true, true, false],
            ),
            // Without the group, `AND` binds tighter than `OR`.
            (
                "MetricName=\"Errors\" OR MetricName=\"Invocations\" AND ProjectA",
                [true, true, false],
            ),
            // The group makes the `OR` the left operand of the `AND`.
            (
                "(MetricName=\"Errors\" OR MetricName=\"Invocations\") AND ProjectA",
                [false, true, false],
            ),
            ("NOT (Errors OR ProjectA)", [false, false, true]),
            ("Invocations NOT ProjectA", [false, false, true]),
            ("((((Errors))))", [true, false, false]),
        ];
        for (query, expected) in rows {
            let parsed = parse_search_query(query).expect("the query parses");
            for (index, (metric_name, function)) in series.iter().enumerate() {
                let actual = parsed.matches(
                    "Custom/Search",
                    metric_name,
                    &dimensions(&[("FunctionName", function)]),
                );
                assert_eq!(
                    actual, expected[index],
                    "case {query:?} over {metric_name:?}/{function:?}: expected {}, got {actual}",
                    expected[index]
                );
            }
        }
    }

    /// RULE: a query whose groups do not balance, which states no term where one belongs, or
    /// which is longer or deeper than this grammar reads, is not a search expression — a
    /// malformed, truncated or oversized query is refused rather than read.
    #[test]
    fn an_unreadable_filter_is_refused() {
        let deep = format!("{}Errors{}", "(".repeat(64), ")".repeat(64));
        let negated = format!("{}Errors", "NOT ".repeat(64));
        let long = "Errors ".repeat(1024);
        // (the case, the query)
        let rows: [(&str, &str); 8] = [
            ("a group that is not closed", "(Errors"),
            ("a group that was never opened", "Errors)"),
            ("a group with no term in it", "()"),
            ("a negation with nothing to negate", "NOT"),
            ("a term naming no member", "=Errors"),
            ("groups nested past the bound", deep.as_str()),
            ("negations past the bound", negated.as_str()),
            ("a query longer than the bound", long.as_str()),
        ];
        for (case, query) in rows {
            let parsed = parse_search_query(query);
            assert!(
                parsed.is_err(),
                "case {case}: expected a refusal, got {:?}",
                parsed.map(|_| "a query")
            );
        }
    }
}
