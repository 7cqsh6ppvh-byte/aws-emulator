// SPDX-License-Identifier: CC0-1.0

//! The SCALAR FUNCTIONS an expression calls, each computed over the ONE record it is
//! evaluated against — as opposed to an aggregate, which is computed over a whole group of
//! records ([`super::AggregateFunction`]).
//!
//! [`SCALAR_FUNCTIONS`] is the catalogue, and every name in it is EVALUATED here: the query
//! languages define a function so that a query can compute with it, so a call this service
//! accepts computes the value that function is defined to compute rather than nothing.
//! The groups are the ones the query-syntax documentation groups them in — the general
//! functions, the string functions, the arithmetic functions, the datetime functions and the
//! IP-address functions — and the comments below state, for each, the rule it computes by.
//!
//! WHAT BOUNDS IT: a call is one node of an expression tree that is itself bounded in depth
//! and in node count ([`crate::state::insights::MAX_EXPRESSION_DEPTH`],
//! [`crate::state::insights::MAX_EXPRESSION_NODES`]), every argument's evaluation spends a
//! step of the run's budget, and what a call computes is a value of the record in hand —
//! stored, when a stage defines a field from it, through that same budget.

use std::net::IpAddr;

use super::{Budget, Expr, Record, Value, JSON_PARSE};
use crate::state::insights::{format_timestamp, parse_timestamp};

/// The scalar functions an expression may call, lowercased the way a call's name is matched.
///
/// Source: the operations-and-functions list of the CloudWatch Logs Insights query syntax
/// `StartQuery` refers to ("For more information, see CloudWatch Logs Insights Query Syntax"),
/// whose groups the entries below follow. The query language's catalogue is the one the
/// compiler judges a call's NAME against
/// ([`crate::state::query_compile`]); this list is what the execution can actually compute,
/// and the compiler admits every name in it.
pub const SCALAR_FUNCTIONS: [&str; 35] = [
    // General.
    "ispresent",
    "coalesce",
    JSON_PARSE,
    "unmask",
    // Strings.
    "isempty",
    "isblank",
    "strlen",
    "strcontains",
    "lower",
    "tolower",
    "upper",
    "toupper",
    "concat",
    "replace",
    "substr",
    "trim",
    "ltrim",
    "rtrim",
    // Arithmetic.
    "abs",
    "ceil",
    "floor",
    "sqrt",
    "log",
    "greatest",
    "least",
    // Datetime.
    "datefloor",
    "dateceil",
    "frommillis",
    "tomillis",
    // IP addresses.
    "isvalidip",
    "isvalidipv4",
    "isvalidipv6",
    "isipinsubnet",
    "isipv4insubnet",
    "isipv6insubnet",
];

/// Evaluate one scalar function call against `record`.
///
/// An aggregate function (`count`, `sum`, `earliest`, …) is NOT evaluated here: it is computed
/// by the `stats` stage over a whole group of records, so a call to one outside that stage has
/// nothing to aggregate and answers nothing.
///
/// A function reads its arguments as the values they evaluate to, so an argument that is itself
/// a call is computed first; an argument the record carries no value for evaluates to nothing,
/// which is the empty text a string function reads and no number an arithmetic one does.
pub(super) fn call(
    name: &str,
    args: &[Expr],
    wildcard: bool,
    record: &Record,
    budget: &Budget,
) -> Value {
    // One argument's value, evaluated against the record in hand — nothing for an argument the
    // call was not given, so a function reading an argument that is not there reads no value
    // rather than a value of its own making.
    let value = |index: usize| -> Value {
        args.get(index)
            .map_or(Value::Null, |expr| super::evaluate(expr, record, budget))
    };
    let text = |index: usize| value(index).rendered();
    let number = |index: usize| value(index).number();
    match name {
        // ---- General ----
        // "isPresent — Returns true if the field exists." The FIELD's presence is the
        // question, so a field the record carries empty text for is present.
        "ispresent" => Value::Bool(match args.first() {
            Some(Expr::Field(field)) => record.get(field).is_some(),
            Some(other) => !matches!(super::evaluate(other, record, budget), Value::Null),
            None => false,
        }),
        // "coalesce — Returns the first non-null value from the list."
        "coalesce" => args
            .iter()
            .map(|expr| super::evaluate(expr, record, budget))
            .find(|value| !matches!(value, Value::Null))
            .unwrap_or(Value::Null),
        // "parses a JSON string into an addressable structure": the structure is the value,
        // written back as the JSON it is, and text that is no JSON parses to nothing. The
        // members inside it are reached by the paths the defining stage puts on the record,
        // which is where a structure becomes addressable.
        JSON_PARSE => {
            super::parsed_structure(&text(0)).map_or(Value::Null, |structure| {
                Value::Text(crate::state::insights::discovery::rendered_json(&structure))
            })
        }
        // "unmask — Displays all the content of a log event that has masked data": a data
        // protection policy's masking is what a query reads by default
        // (`crate::state::insights::record_of`), and this is the expression that lifts it —
        // "users with the logs:Unmask [permission] can also view unmasked data … by running a
        // CloudWatch Logs Insights query with the unmask query command"
        // (`PutDataProtectionPolicy`). A field nothing was masked in is the value it already
        // is, and an argument that is no field of the record is the value it computes.
        "unmask" => match args.first() {
            Some(Expr::Field(field)) => record
                .original(field)
                .map_or(Value::Null, |original| Value::Text(original.to_string())),
            _ => value(0),
        },
        // ---- Strings ----
        // "isEmpty — Returns true if the field is missing or is an empty string." A field the
        // record does not carry evaluates to nothing, which renders as that empty text.
        "isempty" => Value::Bool(text(0).is_empty()),
        // "isBlank — Returns true if the field is missing, is an empty string, or contains only
        // white space" — the one difference between it and `isEmpty`.
        "isblank" => Value::Bool(text(0).trim().is_empty()),
        // "strlen — Returns the length of the string in Unicode code points", which is what a
        // character of the text is.
        "strlen" => Value::Number(text(0).chars().count() as f64),
        "strcontains" => Value::Bool(text(0).contains(text(1).as_str())),
        "lower" | "tolower" => Value::Text(text(0).to_lowercase()),
        "upper" | "toupper" => Value::Text(text(0).to_uppercase()),
        // "concat — Concatenates the strings", in the order the call names them. The
        // concatenation is built ONE operand at a time, and stops where a value this long may
        // not go ([`within_value_ceiling`]): a call that would join more text than a computed
        // value may carry computes nothing rather than allocating it first.
        "concat" => {
            let mut joined = String::new();
            for expr in args {
                let piece = super::evaluate(expr, record, budget).rendered();
                if !within_value_ceiling(joined.len().saturating_add(piece.len())) {
                    return Value::Null;
                }
                joined.push_str(&piece);
            }
            Value::Text(joined)
        }
        // "replace — Replaces all instances of the second string in the first string with the
        // third string": every occurrence, matched as the LITERAL text it is rather than as a
        // pattern. Text that occurs nowhere substitutes nothing, and so does the empty string:
        // it stands between every pair of characters, so replacing it would substitute where
        // nothing occurs.
        //
        // How long the result would be is computed from the operands' own lengths BEFORE it is
        // built — the substitution is as many copies of the replacement as there are
        // occurrences, so its length is a product of two values the request chooses — and a
        // result longer than a computed value may be computes nothing
        // ([`within_value_ceiling`]).
        "replace" => {
            let (subject, looked_for) = (text(0), text(1));
            if looked_for.is_empty() {
                return Value::Text(subject);
            }
            let replacement = text(2);
            let occurrences = subject.matches(looked_for.as_str()).count();
            let grows_by = replacement.len().saturating_sub(looked_for.len());
            let projected = subject
                .len()
                .saturating_add(occurrences.saturating_mul(grows_by));
            if !within_value_ceiling(projected) {
                return Value::Null;
            }
            Value::Text(subject.replace(looked_for.as_str(), &replacement))
        }
        // "substr — Returns a substring from the index specified by the number argument to the
        // end of the string. If the optional length is given, returns that many characters."
        "substr" => substring(&text(0), number(1), (args.len() > 2).then(|| number(2))),
        // "trim / ltrim / rtrim — Removes white space from the string. If a second string is
        // given, the characters in it are removed instead." Which END the characters come off
        // is the difference between the three spellings.
        "trim" | "ltrim" | "rtrim" => {
            let ends = match name {
                "ltrim" => Ends::Front,
                "rtrim" => Ends::Back,
                _ => Ends::Both,
            };
            // The characters the call's SECOND argument names, for the two-argument form; the
            // one-argument form removes white space.
            let characters = text(1);
            let characters = (args.len() > 1).then_some(characters.as_str());
            Value::Text(trimmed(&text(0), ends, characters))
        }
        // ---- Arithmetic ----
        "abs" => number(0).map_or(Value::Null, |number| Value::Number(number.abs())),
        // "ceil — Rounds the value up to the nearest integer"; `floor` rounds it down.
        "ceil" => number(0).map_or(Value::Null, |number| Value::Number(number.ceil())),
        "floor" => number(0).map_or(Value::Null, |number| Value::Number(number.floor())),
        // A square root is defined for no negative number and a logarithm for no number at or
        // below zero, so such an operand computes nothing rather than a value that is none.
        "sqrt" => number(0)
            .filter(|number| *number >= 0.0)
            .map_or(Value::Null, |number| Value::Number(number.sqrt())),
        "log" => number(0)
            .filter(|number| *number > 0.0)
            .map_or(Value::Null, |number| Value::Number(number.ln())),
        // "greatest / least — Returns the greatest (least) value among the operands": the ROW's
        // extreme over the numbers the call's operands evaluate to, which is what makes it a
        // scalar function rather than an aggregate. An operand that is no number contributes
        // none, and a call no operand of which is a number computes nothing.
        "greatest" => operand_numbers(args, record, budget)
            .into_iter()
            .reduce(f64::max)
            .map_or(Value::Null, Value::Number),
        "least" => operand_numbers(args, record, budget)
            .into_iter()
            .reduce(f64::min)
            .map_or(Value::Null, Value::Number),
        // ---- Datetime ----
        // "datefloor — Truncates the timestamp to the given period": the whole multiple of the
        // period the instant falls in, which is the same reading of a period a `bin` grouping
        // buckets time by ([`super::duration_ms`]).
        "datefloor" => truncated(&value(0), &value(1), Rounding::Down),
        // "dateceil — Rounds the timestamp up to the given period and then truncates": the
        // whole multiple at or after the instant, so an instant already standing on one is
        // answered as it is.
        "dateceil" => truncated(&value(0), &value(1), Rounding::Up),
        // "fromMillis — Interprets the input field as the number of milliseconds since the Unix
        // epoch and converts it to a timestamp", which is the rendering every timestamp of a
        // result carries ([`format_timestamp`]).
        "frommillis" => number(0)
            .and_then(epoch_millis)
            .map(format_timestamp)
            .filter(|rendered| !rendered.is_empty())
            .map_or(Value::Null, Value::Text),
        // "toMillis — Converts the timestamp found in the named field into a number
        // representing the milliseconds since the Unix epoch" — the reading
        // [`format_timestamp`] is undone by, so the number is the event's own instant to the
        // millisecond.
        "tomillis" => instant_of(&value(0))
            .map_or(Value::Null, |millis| Value::Number(millis as f64)),
        // ---- IP addresses ----
        // "isValidIp — Returns true if the field is a valid IPv4 or IPv6 address", and the two
        // version-specific spellings ask the same question of one version.
        "isvalidip" => Value::Bool(address_of(&text(0)).is_some()),
        "isvalidipv4" => Value::Bool(matches!(address_of(&text(0)), Some(IpAddr::V4(_)))),
        "isvalidipv6" => Value::Bool(matches!(address_of(&text(0)), Some(IpAddr::V6(_)))),
        // "isIpInSubnet — Returns true if the field is a valid IP address within the specified
        // subnet", the subnet being written in CIDR notation; the version-specific spellings
        // additionally require the address to be of that version.
        "isipinsubnet" => Value::Bool(in_subnet(&text(0), &text(1), None)),
        "isipv4insubnet" => Value::Bool(in_subnet(&text(0), &text(1), Some(Version::V4))),
        "isipv6insubnet" => Value::Bool(in_subnet(&text(0), &text(1), Some(Version::V6))),
        // A call this grammar does not define never reaches here: the parse refuses one
        // ([`super::is_known_function`]). An aggregate reaches here only outside a `stats`
        // stage, where there is no group to compute it over.
        _ => {
            let _ = wildcard;
            Value::Null
        }
    }
}

/// Whether a value this many bytes long is one a run may compute at all: the ceiling every
/// computed value of a query is held to ([`crate::state::insights::MAX_VALUE_BYTES`], which is
/// what a stage spends the run's budget against for the value it stores).
///
/// A string function computes how long its result WOULD be from the lengths of the values it
/// was handed, and asks this before building it — so a call whose result could not be stored
/// never allocates it. A result's length is otherwise a product of two things the request
/// chooses (how long a field is, and how many times a substitution is made), which the number
/// of evaluations a run may make does not bound.
fn within_value_ceiling(projected: usize) -> bool {
    projected <= crate::state::insights::MAX_VALUE_BYTES
}

/// The numbers the operands of a row-wise extreme evaluate to, in the order the call names
/// them. An operand that is no number contributes none.
fn operand_numbers(args: &[Expr], record: &Record, budget: &Budget) -> Vec<f64> {
    args.iter()
        .filter_map(|expr| super::evaluate(expr, record, budget).number())
        .collect()
}

/// Which end (or ends) of a string a trim takes characters off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// The front, which is what `ltrim` trims.
    Front,
    /// The back, which is what `rtrim` trims.
    Back,
    /// Both, which is what `trim` trims.
    Both,
}

/// `subject` with `characters` — or white space, for a call that named none — taken off `ends`.
fn trimmed(subject: &str, ends: Ends, characters: Option<&str>) -> String {
    let removed = |character: char| match characters {
        Some(characters) => characters.contains(character),
        None => character.is_whitespace(),
    };
    match ends {
        Ends::Front => subject.trim_start_matches(removed).to_string(),
        Ends::Back => subject.trim_end_matches(removed).to_string(),
        Ends::Both => subject.trim_matches(removed).to_string(),
    }
}

/// The substring of `subject` that opens at `start` and runs to its end, or holds `length`
/// characters when the call named one.
///
/// The indices are CHARACTER positions, which is what the length of a string is counted in
/// ([`call`]'s `strlen`); a start past the end of the string names no characters, and a call
/// that names no start — or a length that is no number — computes nothing.
///
/// The substring is a SLICE of the subject, so what it costs is the piece it answers and never
/// a copy of the whole text in another form.
fn substring(subject: &str, start: Option<f64>, length: Option<Option<f64>>) -> Value {
    let Some(start) = start else {
        return Value::Null;
    };
    // The byte the `from`-th character of the subject stands at — the end of the subject for a
    // start past its last character, which names no characters at all.
    let opened = character_offset(subject, whole_count(start));
    let tail = &subject[opened..];
    let taken = match length {
        None => tail,
        Some(None) => return Value::Null,
        Some(Some(length)) => &tail[..character_offset(tail, whole_count(length))],
    };
    Value::Text(taken.to_string())
}

/// The byte `text`'s character number `count` stands at, counted from zero — the length of the
/// text when it holds no such character, which is where a substring of it ends.
fn character_offset(text: &str, count: usize) -> usize {
    text.char_indices()
        .nth(count)
        .map_or(text.len(), |(at, _)| at)
}

/// A count of characters a number stands for: its whole part, with a negative number standing
/// for none — the string has no character before its first one.
fn whole_count(number: f64) -> usize {
    if !number.is_finite() || number < 1.0 {
        return 0;
    }
    let truncated = number.trunc();
    if truncated >= usize::MAX as f64 {
        usize::MAX
    } else {
        truncated as usize
    }
}

/// Which way a period truncation rounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rounding {
    /// Down to the multiple the instant falls in, which is what `datefloor` answers.
    Down,
    /// Up to the multiple at or after it, which is what `dateceil` answers.
    Up,
}

/// The instant `timestamp` stands at, truncated to the period `period` names, rendered the way
/// every timestamp of a result is.
///
/// A value that is no instant, and a period that is no span of time, truncate to nothing: there
/// is no instant to answer, and a call carrying one of those computes nothing rather than an
/// instant of this service's choosing.
fn truncated(timestamp: &Value, period: &Value, rounding: Rounding) -> Value {
    let Some(instant) = instant_of(timestamp) else {
        return Value::Null;
    };
    // A period is a POSITIVE span of time: the multiple of it an instant falls in is read by
    // dividing by it, so a span of none is no period to truncate to.
    let Some(period) = super::duration_ms(&period.rendered()).filter(|period| *period > 0) else {
        return Value::Null;
    };
    let Some(past) = instant.checked_rem_euclid(period) else {
        return Value::Null;
    };
    let floor = instant.checked_sub(past);
    let at = match rounding {
        Rounding::Down => floor,
        // An instant standing ON a multiple is already at the one at or after it.
        Rounding::Up if past == 0 => floor,
        Rounding::Up => floor.and_then(|floor| floor.checked_add(period)),
    };
    at.map(format_timestamp)
        .filter(|rendered| !rendered.is_empty())
        .map_or(Value::Null, Value::Text)
}

/// The instant `value` stands at, in epoch milliseconds: the instant its text is the rendering
/// of ([`parse_timestamp`]) — which is the form a result carries `@timestamp` in — or the
/// epoch milliseconds it is written as, for a field holding an instant as a number.
fn instant_of(value: &Value) -> Option<i64> {
    if matches!(value, Value::Null) {
        return None;
    }
    parse_timestamp(&value.rendered()).or_else(|| value.number().and_then(epoch_millis))
}

/// The epoch milliseconds `number` names, when it names an instant at all: a number that is no
/// whole count of milliseconds inside the range one is counted in names none, rather than
/// SATURATING into an instant a converting cast would make up.
fn epoch_millis(number: f64) -> Option<i64> {
    (number.is_finite() && number >= i64::MIN as f64 && number <= i64::MAX as f64)
        .then(|| number.trunc() as i64)
}

/// Which version of the protocol an address test is about, for the two version-specific
/// spellings of a subnet test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    /// IPv4.
    V4,
    /// IPv6.
    V6,
}

/// The IP address `text` is written as, read by the standard library's own parser — so what
/// counts as well formed is what the address formats admit and nothing else.
fn address_of(text: &str) -> Option<IpAddr> {
    text.trim().parse::<IpAddr>().ok()
}

/// Whether `address` is an address of `version` — of either version, for a test that names
/// none — inside the subnet `subnet` names in CIDR notation.
///
/// The subnet is read, and the containment answered, by the `ipnet` crate: a CIDR block's
/// notation and its membership test are that crate's, not this service's reading of them.
fn in_subnet(address: &str, subnet: &str, version: Option<Version>) -> bool {
    let Some(address) = address_of(address) else {
        return false;
    };
    let of_version = match version {
        None => true,
        Some(Version::V4) => address.is_ipv4(),
        Some(Version::V6) => address.is_ipv6(),
    };
    if !of_version {
        return false;
    }
    subnet
        .trim()
        .parse::<::ipnet::IpNet>()
        .is_ok_and(|block| block.contains(&address))
}
