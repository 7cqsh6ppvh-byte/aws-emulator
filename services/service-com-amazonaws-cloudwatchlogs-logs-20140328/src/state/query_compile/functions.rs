// SPDX-License-Identifier: CC0-1.0

//! The functions a CloudWatch Logs Insights QL query may CALL, and finding a call the query
//! language does not accept.
//!
//! A call to a name the language defines no function for is a query that cannot be compiled —
//! there is nothing to compute — so it is a `MalformedQueryException` at `StartQuery` rather
//! than a query that runs and produces nothing. The fault is SEMANTIC: `stats bogusfn(ms) as
//! z` parses as a `stats` command over one call, and only the function's name is wrong. A call
//! to a function the language DOES define, handing it a number of arguments that function does
//! not take, is wrong in the same way ([`FUNCTION_ARGUMENT_COUNTS`]) — and so is a call
//! standing where a command's grammar admits none ([`index_filter_call`]).
//!
//! [`NAMED_FUNCTIONS`] is the closed catalogue, read off the operations-and-functions list of
//! the CloudWatch Logs Insights query syntax `StartQuery` refers to ("For more information,
//! see CloudWatch Logs Insights Query Syntax"), which groups them as the comments below do.
//! A function the language adds later is refused here until it is added to that one list —
//! the same deliberate trade the command vocabulary ([`super::COMMANDS`]) makes.
//!
//! Beside the catalogue, every function this emulator can actually EVALUATE is admitted
//! (`insights::expression`), so the compiler never refuses a call the execution would have
//! computed; the unit test at the foot of this module pins that.
//!
//! WHAT BOUNDS IT: one left-to-right pass over a command's arguments, which are part of a
//! query string the model constrains to `@length(0..10000)`.

use super::QueryCompileFailure;
use crate::state::insights::expression::{
    AggregateFunction, GROUPING_FUNCTIONS, SCALAR_FUNCTIONS,
};

/// The functions the query language defines, lowercased, as the query-syntax documentation
/// lists them:
///
/// * aggregation functions a `stats` command computes over a group — with the spellings that
///   documentation gives as synonyms (`avg`/`average`/`mean`,
///   `count_distinct`/`countDistinct`/`dc`);
/// * the non-aggregation `stats` functions, which pick a value out of a group;
/// * arithmetic functions;
/// * string functions;
/// * datetime functions, including the `bin` a `by` clause buckets time with;
/// * IP-address functions;
/// * the general functions `ispresent`, `coalesce`, `jsonParse` and `unmask`.
const NAMED_FUNCTIONS: [&str; 54] = [
    // Aggregation.
    "avg",
    "average",
    "count",
    "count_distinct",
    "countdistinct",
    "distinct_count",
    "dc",
    "max",
    "mean",
    "min",
    "pct",
    "percentile",
    "stddev",
    "sum",
    // Non-aggregation `stats` functions.
    "earliest",
    "latest",
    "sortsfirst",
    "sortslast",
    // Arithmetic.
    "abs",
    "ceil",
    "floor",
    "greatest",
    "least",
    "log",
    "sqrt",
    // Strings.
    "concat",
    "isblank",
    "isempty",
    "ltrim",
    "lower",
    "replace",
    "rtrim",
    "strcontains",
    "strlen",
    "substr",
    "tolower",
    "toupper",
    "trim",
    "upper",
    // Datetime.
    "bin",
    "dateceil",
    "datefloor",
    "frommillis",
    "tomillis",
    // IP addresses.
    "isipinsubnet",
    "isipv4insubnet",
    "isipv6insubnet",
    "isvalidip",
    "isvalidipv4",
    "isvalidipv6",
    // General.
    "coalesce",
    "ispresent",
    JSON_PARSE,
    "unmask",
];

/// Whether `name` names a function of the query language — one of [`NAMED_FUNCTIONS`], or one
/// this emulator evaluates, which it must admit whatever that catalogue says.
fn is_named_function(name: &str) -> bool {
    let lowercased = name.to_lowercase();
    NAMED_FUNCTIONS.contains(&lowercased.as_str())
        || SCALAR_FUNCTIONS.contains(&lowercased.as_str())
        || GROUPING_FUNCTIONS.contains(&lowercased.as_str())
        || AggregateFunction::parse(&lowercased).is_some()
}

/// The first call in `arguments` the query language does not accept, as the failure the query
/// is refused with — `None` for a stage whose calls are all calls of the language, which is
/// every stage that calls none.
///
/// Two faults are found here, both SEMANTIC — the text parses as the call it is written as,
/// and what is wrong is what the language defines for that name: a call to a name the language
/// defines no function for, and a call to one of its functions with a number of arguments that
/// function does not take ([`FUNCTION_ARGUMENT_COUNTS`]).
///
/// `command` says which command's arguments these are, because that decides what text inside
/// them is a LITERAL rather than something to read as a call: the pattern a `parse` or
/// `filter` command matches with is the caller's own text and names no function
/// ([`masked_literals`]). `clause` is the span of the whole command, which is what a failure
/// about the CALL'S PLACE in it — rather than about its name — points at.
pub(super) fn function_call_failure(
    command: &str,
    arguments: &str,
    arguments_offset: usize,
    clause: (usize, usize),
) -> Option<QueryCompileFailure> {
    let characters: Vec<char> = masked_literals(command, arguments).chars().collect();
    for call in calls(&characters) {
        if !is_named_function(&call.name) {
            // The offending clause is the whole CALL — the name, its brackets and the
            // arguments between them — so the span covers it from the first character of
            // the name to the bracket that closes it, which is what points a caller (or a
            // console underlining the span) at the text that is wrong rather than at a
            // truncated part of it.
            let (start_char_offset, end_char_offset) =
                (arguments_offset + call.at, arguments_offset + call.end);
            return Some(QueryCompileFailure {
                message: format!("The function {} is not a valid query function.", call.name),
                // The sentence states the rule the query broke and where in the query
                // string the call stands: the name parses fine, so a diagnostic naming a
                // symbol the compiler stopped on would misreport a query that is wrong
                // about what the language defines. The pair it states is the clause's
                // FIRST and LAST character, while the modelled location carries one PAST
                // the last, the way every compile failure of this service reports one.
                refusal: Some(format!(
                    "{UNKNOWN_FUNCTION_PREFIX}{} ([{start_char_offset},{}])",
                    call.name,
                    end_char_offset.saturating_sub(1)
                )),
                start_char_offset,
                end_char_offset,
            });
        }
        // A function computes over the arguments it is DEFINED to take, so a call handing it
        // another number of them computes nothing. What is wrong is not the name but the CALL,
        // so the text at fault is the whole command that writes it — the command word through
        // the last character of what it acts on — which is the clause this service points such
        // a failure at ([`super::already_defined_failure`] states one the same way).
        if let Some(expected) = expected_argument_count(&call.name) {
            let given = argument_count(&characters, &call);
            if given != expected {
                let (start_char_offset, end_char_offset) = clause;
                // WHICH WAY the call is wrong is what the refusal states: too few arguments
                // for the function, or too many of them.
                let label = if given < expected {
                    TOO_FEW_ARGUMENTS_LABEL
                } else {
                    TOO_MANY_ARGUMENTS_LABEL
                };
                return Some(QueryCompileFailure {
                    message: format!("The function {} takes {expected} argument(s).", call.name),
                    refusal: Some(format!(
                        "{label} ([{start_char_offset},{}])",
                        end_char_offset.saturating_sub(1)
                    )),
                    start_char_offset,
                    end_char_offset,
                });
            }
        }
    }
    None
}

/// Refuse a `filterIndex` command whose operand CALLS a function.
///
/// That command compares a field with a value or with a list of values, and the comparison is
/// answered from the index the log group keeps over that field; a call computes a value per
/// record, which no index holds, so a call is no operand of this command. Such a query PARSES
/// — the text is the call it is written as — and the rule it broke is one CloudWatch Logs
/// states no sentence of its own for: the refusal is the fixed text a compile failure the
/// service does not diagnose carries ([`super::QUERY_NOT_COMPILED_MESSAGE`]), so the message
/// explains no rule this emulator would be alone in wording. The location is the clause at
/// fault, the whole call, and the modelled detail beside it carries the compiler's own account
/// of what it is.
///
/// Whether the field the command names is one the group INDEXES is a question about the
/// account's index policies rather than about the query string, so it is not asked here.
pub(super) fn index_filter_call(
    arguments: &str,
    arguments_offset: usize,
) -> Result<(), QueryCompileFailure> {
    let masked: Vec<char> = masked_literals(super::FILTER_INDEX, arguments)
        .chars()
        .collect();
    let Some(call) = calls(&masked).into_iter().next() else {
        return Ok(());
    };
    Err(QueryCompileFailure {
        message: INDEX_FILTER_FIELD_MESSAGE.to_string(),
        refusal: Some(super::QUERY_NOT_COMPILED_MESSAGE.to_string()),
        start_char_offset: arguments_offset + call.at,
        end_char_offset: arguments_offset + call.end,
    })
}

/// The compiler's own account of a `filterIndex` command whose operand is a CALL, which the
/// modelled `QueryCompileError` detail carries: the rule the command broke, which is about its
/// operand. Fixed text, naming nothing of the query.
const INDEX_FILTER_FIELD_MESSAGE: &str =
    "FilterIndex compilation Failed : FilterIndex operation does not support a function \
     expression as an operand";

/// One function CALL inside a command's arguments: a name the arguments it is given open right
/// after, which is how every one of the language's functions is written.
struct Call {
    /// The name the call used, as the query string wrote it.
    name: String,
    /// The character offset of the first character of that name.
    at: usize,
    /// The offset of the first character INSIDE the call's brackets.
    arguments_at: usize,
    /// One past the bracket that closes the call.
    end: usize,
}

/// Every call in `characters`, in the order a left-to-right read finds them — so a call
/// another call's arguments carry is found as well, after the call that carries it.
fn calls(characters: &[char]) -> Vec<Call> {
    let mut found: Vec<Call> = Vec::new();
    let mut index = 0usize;
    while index < characters.len() {
        if !is_name_start(characters[index]) {
            index += 1;
            continue;
        }
        let mut end = index;
        while end < characters.len() && is_name_character(characters[end]) {
            end += 1;
        }
        // A name is a function CALL only where the arguments it is given open right after it,
        // which is how every one of the language's functions is written.
        if characters.get(end) == Some(&'(') {
            found.push(Call {
                name: characters[index..end].iter().collect(),
                at: index,
                arguments_at: end + 1,
                end: call_end(characters, end),
            });
        }
        index = end.max(index + 1);
    }
    found
}

/// How many arguments `call` was given: its argument text split on the commas that separate
/// one argument from the next, which are the commas standing at the call's OWN bracket depth —
/// a comma inside a nested call separates that call's arguments instead. A call whose brackets
/// hold nothing but blank space was given none.
fn argument_count(characters: &[char], call: &Call) -> usize {
    let inside = call.arguments_at..call.end.saturating_sub(1).max(call.arguments_at);
    let text: String = characters[inside.start.min(characters.len())..inside.end.min(characters.len())]
        .iter()
        .collect();
    if text.trim().is_empty() {
        return 0;
    }
    let mut depth = 0usize;
    let mut separators = 0usize;
    for character in text.chars() {
        match character {
            '(' | '[' => depth = depth.saturating_add(1),
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => separators += 1,
            _ => {}
        }
    }
    separators + 1
}

/// How many arguments the function `name` takes, or `None` for one whose argument count this
/// compiler does not judge.
///
/// Source for each entry: the operations-and-functions list of the CloudWatch Logs Insights
/// query syntax `StartQuery` refers to, which writes `jsonParse(logField)` — one field, whose
/// JSON text the call parses into an addressable structure.
const FUNCTION_ARGUMENT_COUNTS: [(&str, usize); 1] = [(JSON_PARSE, 1)];

/// The function that parses a field's JSON text into an addressable structure, lowercased the
/// way a call's name is matched.
pub const JSON_PARSE: &str = "jsonparse";

/// The entry [`FUNCTION_ARGUMENT_COUNTS`] holds for `name`, matched however the call cased it.
fn expected_argument_count(name: &str) -> Option<usize> {
    let lowercased = name.to_lowercase();
    FUNCTION_ARGUMENT_COUNTS
        .iter()
        .find(|(function, _)| *function == lowercased)
        .map(|(_, count)| *count)
}

/// One PAST the last character of the function call whose opening bracket stands at `open` in
/// `characters` — the bracket that closes it, counting the brackets nested inside the
/// arguments so a call taking another call is one clause.
///
/// A call the query never closed runs to the end of the text in hand, which is all there is of
/// it to point at.
fn call_end(characters: &[char], open: usize) -> usize {
    let mut depth = 0usize;
    for (offset, character) in characters.iter().enumerate().skip(open) {
        match character {
            '(' => depth = depth.saturating_add(1),
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return offset + 1;
                }
            }
            _ => {}
        }
    }
    characters.len()
}

/// The fixed text such a refusal opens with, the name the call used following it.
const UNKNOWN_FUNCTION_PREFIX: &str = "Unrecognized function name: ";

/// The fixed text a call given FEWER arguments than its function takes is refused with, the
/// span of the offending command following it. It states which way the call is wrong and
/// nothing else: neither the name the call used nor how many arguments either side counted.
const TOO_FEW_ARGUMENTS_LABEL: &str = "Too Few Arguments";

/// The same for a call given MORE of them than its function takes.
const TOO_MANY_ARGUMENTS_LABEL: &str = "Too Many Arguments";

/// `arguments` with every LITERAL in it blanked out, so a scan over the result reads only
/// text the query means as an expression.
///
/// Two kinds of literal carry text of the caller's own: a quoted string — the glob a `parse`
/// command extracts with, a value a `filter` compares against — and the regular expression a
/// `parse` or `filter` command matches with, which is read where that command's own check
/// reads it ([`super::regex_literal`]). Blanking keeps every offset, so a failure found after
/// one still points at the query's own characters.
fn masked_literals(command: &str, arguments: &str) -> String {
    let mut masked: Vec<char> = arguments.chars().collect();
    let mut index = 0usize;
    while index < masked.len() {
        let quote = masked[index];
        if quote != '\'' && quote != '"' {
            index += 1;
            continue;
        }
        masked[index] = ' ';
        let mut at = index + 1;
        while at < masked.len() {
            let inside = masked[at];
            masked[at] = ' ';
            at += 1;
            // A quote the string escapes is part of it rather than its end.
            if inside == '\\' {
                if at < masked.len() {
                    masked[at] = ' ';
                    at += 1;
                }
                continue;
            }
            if inside == quote {
                break;
            }
        }
        index = at;
    }
    if command == super::PARSE || command == super::FILTER {
        let text: String = masked.iter().collect();
        for literal in super::command_regex_literals(command, &text, 0) {
            let slashes = if literal.closed { 2 } else { 1 };
            let end = literal
                .offset
                .saturating_add(literal.pattern.chars().count() + slashes)
                .min(masked.len());
            for blanked in masked.iter_mut().take(end).skip(literal.offset) {
                *blanked = ' ';
            }
        }
    }
    masked.iter().collect()
}

/// Whether `character` can open the name of a function.
fn is_name_start(character: char) -> bool {
    character.is_alphabetic() || character == '_'
}

/// Whether `character` can stand inside one.
fn is_name_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

#[cfg(test)]
mod tests {
    use super::{
        argument_count, calls, function_call_failure, is_named_function, masked_literals,
        NAMED_FUNCTIONS,
    };
    use crate::state::insights::expression::{GROUPING_FUNCTIONS, SCALAR_FUNCTIONS};

    /// Every function this emulator EVALUATES compiles: the compiler may not refuse a call the
    /// execution would have computed, whatever the catalogue lists.
    #[test]
    fn every_function_the_execution_evaluates_compiles() {
        let evaluated = SCALAR_FUNCTIONS
            .iter()
            .chain(GROUPING_FUNCTIONS.iter())
            // The aggregate spellings `AggregateFunction::parse` reads.
            .chain(
                [
                    "count",
                    "count_distinct",
                    "distinct_count",
                    "dc",
                    "sum",
                    "avg",
                    "average",
                    "mean",
                    "min",
                    "max",
                ]
                .iter(),
            );
        for name in evaluated {
            assert!(
                is_named_function(name),
                "case {name:?}: a function the execution evaluates must compile"
            );
        }
        for name in NAMED_FUNCTIONS {
            assert_eq!(
                name,
                name.to_lowercase(),
                "case {name:?}: the catalogue is lowercased, so a call is matched case-insensitively"
            );
        }
    }

    /// A call is read out of the expression text alone: a name inside a quoted glob or inside
    /// the regular expression a command matches with is the caller's own text.
    #[test]
    fn a_name_inside_a_literal_is_not_a_call() {
        // (case, command, arguments, whether a call to something unknown is found)
        let cases: [(&str, &str, &str, bool); 6] = [
            ("a glob naming no function", "parse", r#" @message "frobnicate(*)" as x"#, false),
            (
                "a regular expression with a group",
                "parse",
                r" @message /frobnicate(?<x>\d+)/",
                false,
            ),
            (
                "a regular expression in a filter",
                "filter",
                " @message like /frobnicate(a|b)/",
                false,
            ),
            ("a known call beside a literal", "filter", r#" svc = "a(b)" and ispresent(lat)"#, false),
            ("an unknown call", "stats", " bogusfn(ms) as z", true),
            ("a known call", "stats", " count(*) as n by bin(1m)", false),
        ];
        for (case, command, arguments, expected) in cases {
            let found = function_call_failure(command, arguments, 0, (0, arguments.len()));
            assert_eq!(
                found.is_some(),
                expected,
                "case {case:?}: expected unknown-call {expected}, got {found:?}"
            );
        }
        // Blanking keeps the length, so every offset a later failure reports still points at
        // the query's own characters.
        let arguments = r#" @message "svc=*" as svc"#;
        let masked = masked_literals("parse", arguments);
        assert_eq!(
            masked.chars().count(),
            arguments.chars().count(),
            "masking a literal keeps the arguments' length, got {masked:?}"
        );
    }

    /// How many arguments a call was given is read off the commas at the call's OWN bracket
    /// depth, so a nested call's own list is not counted into the call that carries it.
    #[test]
    fn a_calls_arguments_are_counted_at_its_own_bracket_depth() {
        // (case, the arguments text, how many arguments the FIRST call was given)
        let cases: [(&str, &str, usize); 6] = [
            ("no arguments at all", " jsonParse()", 0),
            ("nothing but blank space", " jsonParse(  )", 0),
            ("one field", " jsonParse(@message)", 1),
            ("two fields", " jsonParse(@message, 2)", 2),
            ("one nested call of two arguments", " jsonParse(concat(a, b))", 1),
            ("a nested call beside a field", " jsonParse(concat(a, b), c)", 2),
        ];
        for (case, arguments, expected) in cases {
            let characters: Vec<char> = arguments.chars().collect();
            let found = calls(&characters);
            let call = found
                .first()
                .unwrap_or_else(|| panic!("case {case:?}: the text carries a call"));
            let counted = argument_count(&characters, call);
            assert_eq!(
                counted, expected,
                "case {case:?}: expected {expected} argument(s), got {counted}"
            );
        }
    }
}
