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
        // A function whose signature REQUIRES an argument the call never wrote cannot be
        // computed: the call is a call of the language, and what is wrong is that one of the
        // arguments it is defined over is missing. The rule is stated on its own — the sentence
        // names no function, because the clause it points at is what is wrong — and the text at
        // fault is the whole command that writes the call, the same clause a call given a count
        // its function does not take is pointed at above.
        if let Some(required) = required_argument_count(&call.name) {
            if argument_count(&characters, &call) < required {
                let (start_char_offset, end_char_offset) = clause;
                return Some(QueryCompileFailure {
                    message: format!("The function {} takes {required} argument(s).", call.name),
                    refusal: Some(format!(
                        "{TOO_FEW_ARGUMENTS_LABEL} ([{start_char_offset},{}])",
                        end_char_offset.saturating_sub(1)
                    )),
                    start_char_offset,
                    end_char_offset,
                });
            }
        }
        // A date truncation's PERIOD is the span of time it truncates to, written as a number
        // and a unit (`1m`, `1h`): text that is no span of time is no period, so the call is
        // short of an argument it is defined over, which is the same fault — and the same
        // sentence — as leaving that argument out.
        if let Some(period) = truncation_period(&characters, &call) {
            if crate::state::insights::expression::duration_ms(&period).is_none() {
                let (start_char_offset, end_char_offset) = clause;
                return Some(QueryCompileFailure {
                    message: format!("The function {} takes a period, such as 1m.", call.name),
                    refusal: Some(format!(
                        "{TOO_FEW_ARGUMENTS_LABEL} ([{start_char_offset},{}])",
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
/// one argument from the next ([`top_level_arguments`]).
fn argument_count(characters: &[char], call: &Call) -> usize {
    top_level_arguments(&arguments_text(characters, call)).len()
}

/// The arguments written INSIDE a call's brackets, split on the commas standing at the call's
/// OWN bracket depth — a comma inside a nested call separates that call's arguments instead, so
/// `datefloor(coalesce(a, b), 1m)` is two arguments and not three.
///
/// Empty for a call whose brackets hold nothing but blank space: such a call was given none.
fn top_level_arguments(inside: &str) -> Vec<String> {
    if inside.trim().is_empty() {
        return Vec::new();
    }
    let mut arguments: Vec<String> = vec![String::new()];
    let mut depth = 0usize;
    for character in inside.chars() {
        match character {
            '(' | '[' => depth = depth.saturating_add(1),
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                arguments.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(argument) = arguments.last_mut() {
            argument.push(character);
        }
    }
    arguments
}

/// The text standing INSIDE `call`'s brackets, as the query wrote it (with its literals blanked
/// out, the way the scan reads them).
///
/// Empty for a call whose brackets hold nothing and for one the query never closed, whose
/// opening bracket is the last character there is: the end of the text is then where the
/// arguments would have started, so there is nothing between the two.
fn arguments_text(characters: &[char], call: &Call) -> String {
    let from = call.arguments_at.min(characters.len());
    let until = call.end.saturating_sub(1).min(characters.len()).max(from);
    characters[from..until].iter().collect()
}

/// The EXACT number of arguments the function `name` takes — `None` for a function whose count
/// is judged by the arguments its signature REQUIRES instead
/// ([`FUNCTION_REQUIRED_ARGUMENTS`]), which is what a signature with an optional argument has.
///
/// Where a count is judged is one rule: at COMPILE time, here, for every function either
/// catalogue holds, and a call short of an argument states the same sentence whichever
/// catalogue judged it ([`TOO_FEW_ARGUMENTS_LABEL`]). What the two differ in is the other
/// direction: an exact count also refuses a call given MORE arguments than the function takes
/// ([`TOO_MANY_ARGUMENTS_LABEL`]), which a signature whose last argument is optional cannot.
///
/// Source: the operations-and-functions list of the CloudWatch Logs Insights query syntax
/// `StartQuery` refers to, which writes `jsonParse(logField)` — one field, whose JSON text the
/// call parses into an addressable structure.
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
///
/// It is the sentence for every call short of an argument, whether the function takes an exact
/// number of them ([`FUNCTION_ARGUMENT_COUNTS`]) or requires the ones its signature writes
/// before any optional one ([`FUNCTION_REQUIRED_ARGUMENTS`]).
const TOO_FEW_ARGUMENTS_LABEL: &str = "Too Few Arguments";

/// The same for a call given MORE of them than its function takes.
const TOO_MANY_ARGUMENTS_LABEL: &str = "Too Many Arguments";

/// The PERIOD a date-truncation call was given — its SECOND argument, as the query wrote it —
/// or `None` for a call to any other function and for one that was given no second argument at
/// all (which the argument count above judges).
///
/// The truncations are the functions that take a span of time beside the timestamp they
/// truncate: `datefloor(a, p)` and `dateceil(a, p)`. The argument is the second TOP-LEVEL one
/// ([`top_level_arguments`]), so a truncation whose timestamp is itself a call of several
/// arguments reads its own period and not part of that call's.
fn truncation_period(characters: &[char], call: &Call) -> Option<String> {
    if !TRUNCATION_FUNCTIONS
        .iter()
        .any(|function| call.name.eq_ignore_ascii_case(function))
    {
        return None;
    }
    top_level_arguments(&arguments_text(characters, call))
        .get(1)
        .map(|period| period.trim().to_string())
}

/// The functions that truncate a timestamp to a PERIOD, lowercased the way a call's name is
/// matched.
const TRUNCATION_FUNCTIONS: [&str; 2] = ["datefloor", "dateceil"];

/// How many arguments the function `name` REQUIRES — the ones its signature writes before any
/// optional one — or `None` for a function whose signature requires none.
///
/// Source for each entry: the operations-and-functions list of the CloudWatch Logs Insights
/// query syntax `StartQuery` refers to, which writes every function's signature:
/// `datefloor(a, p)` and `dateceil(a, p)` take the timestamp AND the period,
/// `earliest(fieldName)` and the three selections beside it take the one field they select a
/// value of, `replace(string1, string2, string3)` takes all three, `substr(string1, number1[,
/// number2])` takes the string and the start index and may take a length, and a trim may take
/// the characters to remove beside the string.
///
/// An AGGREGATION function is not here: `count()` counts the records of the group and takes
/// none, and the argument of one may be the `*` that stands for the record itself.
const FUNCTION_REQUIRED_ARGUMENTS: [(&str, usize); 38] = [
    // General.
    ("ispresent", 1),
    ("coalesce", 1),
    ("unmask", 1),
    // Non-aggregation `stats` functions.
    ("earliest", 1),
    ("latest", 1),
    ("sortsfirst", 1),
    ("sortslast", 1),
    // Strings.
    ("isempty", 1),
    ("isblank", 1),
    ("strlen", 1),
    ("strcontains", 2),
    ("lower", 1),
    ("tolower", 1),
    ("upper", 1),
    ("toupper", 1),
    ("concat", 1),
    ("replace", 3),
    ("substr", 2),
    ("trim", 1),
    ("ltrim", 1),
    ("rtrim", 1),
    // Arithmetic.
    ("abs", 1),
    ("ceil", 1),
    ("floor", 1),
    ("sqrt", 1),
    ("log", 1),
    ("greatest", 1),
    ("least", 1),
    // Datetime.
    ("datefloor", 2),
    ("dateceil", 2),
    ("frommillis", 1),
    ("tomillis", 1),
    // IP addresses.
    ("isvalidip", 1),
    ("isvalidipv4", 1),
    ("isvalidipv6", 1),
    ("isipinsubnet", 2),
    ("isipv4insubnet", 2),
    ("isipv6insubnet", 2),
];

/// The entry [`FUNCTION_REQUIRED_ARGUMENTS`] holds for `name`, matched however the call cased
/// it.
fn required_argument_count(name: &str) -> Option<usize> {
    let lowercased = name.to_lowercase();
    FUNCTION_REQUIRED_ARGUMENTS
        .iter()
        .find(|(function, _)| *function == lowercased)
        .map(|(_, count)| *count)
}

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
        let cases: [(&str, &str, &str, bool); 9] = [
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
            // A call of the language short of an argument its signature requires is a failure
            // too, whether the argument was left out or written as something the signature does
            // not admit.
            (
                "a date truncation with no period",
                "fields",
                " datefloor(@timestamp) as floored",
                true,
            ),
            (
                "a date truncation whose period is no span of time",
                "fields",
                " datefloor(@timestamp, 1x) as floored",
                true,
            ),
            (
                "a date truncation with its period",
                "fields",
                " datefloor(@timestamp, 1h) as floored",
                false,
            ),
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
