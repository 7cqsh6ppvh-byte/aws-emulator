// SPDX-License-Identifier: CC0-1.0

//! The language's own reading of a CALL against the signature of the function it calls.
//!
//! Every function of the JSONata library declares a SIGNATURE — the kinds of value each
//! of its parameters takes, which of them a call may leave out, and which take a value
//! the language reads as an array — and a call whose arguments the signature does not
//! admit is refused rather than computed over. The refusal is the language's `T0410`,
//! and it names ONE argument: the position at which the reading of the call against the
//! signature stopped.
//!
//! That position is what this module computes, because it is not simply "the first
//! argument of the wrong kind". The signature is read as a whole: each parameter is
//! matched in turn against what is left of the call, a parameter a call may leave out
//! matches nothing at all, and the position reported is how far the signature got
//! before one of its parameters could match nothing further. So a call whose FIRST
//! argument is of the wrong kind for a parameter that may be left out is read as
//! leaving that parameter out, which carries the mismatch onto the parameters after it
//! and reports one of THOSE positions — `$substring(<a number>, 0, <a string>)` is read
//! as a call whose string parameter was left out and whose third argument is then one
//! the signature has no parameter left for.
//!
//! The same reading is what names the position of an argument the signature declares no
//! parameter for at all: a call handing one more argument than the parameters can read
//! is refused at the position after the last one they reached.
//!
//! A parameter the reading matched with NOTHING is where the language's two kinds of
//! optional parameter differ: one the signature merely declares optional is no value at
//! all, and one the signature says may be taken from the expression's CONTEXT ITEM is
//! that item — the value the call is written against — so `$uppercase()` written inside a
//! step over a string raises that string.
//!
//! RECORDED: a context item of a kind that parameter does NOT take is no value for it
//! either, so the parameter is matched with nothing and the function answers for a
//! subject it was handed none of, which for every function of the library that reads one
//! is no value at all. The call is not refused: a field whose expression is such a call
//! is reported as one that returned nothing rather than as one that threw.

use ::jsonata_rs::{Error, FunctionContext, Result, Value};

/// ONE parameter of a function's signature.
#[derive(Debug, Clone, Copy)]
pub(super) struct Param {
    /// The value kinds this parameter takes, as the symbols [`symbol`] answers.
    accepts: &'static str,
    /// Whether the reading may match this parameter with nothing at all: a parameter the
    /// signature declares optional, and one whose value the language takes from the
    /// expression's context item instead of from the call.
    optional: bool,
    /// Whether a parameter the reading matched with nothing takes its value from the
    /// expression's CONTEXT ITEM — the value the call is written against — which is what
    /// the language's `-` declares of a parameter.
    from_context: bool,
}

impl Param {
    /// A parameter every call must match.
    pub(super) const fn required(accepts: &'static str) -> Self {
        Self {
            accepts,
            optional: false,
            from_context: false,
        }
    }

    /// A parameter a call may leave unmatched, which is then no value at all.
    pub(super) const fn optional(accepts: &'static str) -> Self {
        Self {
            accepts,
            optional: true,
            from_context: false,
        }
    }

    /// A parameter a call may leave unmatched, whose value the expression's context item
    /// then supplies.
    pub(super) const fn from_context(accepts: &'static str) -> Self {
        Self {
            accepts,
            optional: true,
            from_context: true,
        }
    }
}

/// The kinds each declared parameter type takes, as the symbols [`symbol`] answers.
///
/// A value the data does not hold matches every parameter that takes a single value:
/// the language's own functions answer nothing for an argument that is not there rather
/// than refusing the call, so the reading admits it and the function answers for it.
pub(super) const STRING: &str = "sm";
pub(super) const NUMBER: &str = "nm";
pub(super) const BOOLEAN: &str = "bm";
pub(super) const FUNCTION: &str = "f";
pub(super) const ARRAY: &str = "asnblfom";
pub(super) const JSON: &str = "asnblom";
pub(super) const ANY: &str = "asnblfom";
/// What `$number` casts from: a number, a string spelling one, or a boolean.
pub(super) const NUMBER_STRING_OR_BOOLEAN: &str = "nsbm";
/// What a pattern or a replacement is: a string, or a function the language applies.
pub(super) const STRING_OR_FUNCTION: &str = "sfm";

/// The symbol an ARRAY is read under.
const ARRAY_SYMBOL: char = 'a';

/// The arguments of this call, ONE PER PARAMETER of the signature — `None` for a call
/// that has no value at all, or the language's refusal of a call the signature does not
/// admit, naming the position the reading of it stopped at.
///
/// The result is aligned with `params` rather than with the call, because the two differ:
/// a parameter the reading matched with nothing shifts every argument after it onto a
/// later parameter, and the function reads its arguments by the PARAMETER they are for.
/// A parameter matched with nothing is the expression's context item where the signature
/// says so, and no value at all otherwise.
///
/// `None` is the call the CONTEXT ITEM is no value for: a parameter the signature takes
/// from that item, where the item is of a kind the parameter does not take, is matched
/// with nothing, and a function reading its subject through such a parameter answers
/// nothing for a subject it was handed none of (see the module docs).
///
/// `name` is the function's name in the LANGUAGE, which is what the refusal names: the
/// name a replacement is bound under inside this crate is this emulator's own and says
/// nothing to the caller whose expression made the call.
pub(super) fn validated<'a>(
    name: &str,
    params: &[Param],
    context: &FunctionContext<'a, '_>,
    args: &[&'a Value<'a>],
) -> Result<Option<Vec<&'a Value<'a>>>> {
    let symbols: Vec<char> = args.iter().map(|value| symbol(value)).collect();
    let refused = |position: usize| {
        Error::T0410ArgumentNotValid(context.char_index, position, name.to_string())
    };
    let Some(assignment) = assigned(params, &symbols, 0) else {
        return Err(refused(stopped_at(params, &symbols)));
    };
    let mut handed: Vec<&'a Value<'a>> = Vec::with_capacity(params.len());
    for (param, matched) in params.iter().zip(assignment) {
        let value = match matched {
            Some(index) => args.get(index).copied().unwrap_or_else(Value::undefined),
            None if param.from_context => {
                let item = context.input;
                // The context item is the value the call is written against, so a call
                // the signature admits only by taking it is a call on THAT value — and
                // one whose context item is of a kind the parameter does not take is a
                // call on no value at all.
                if !param.accepts.contains(symbol(item)) {
                    return Ok(None);
                }
                item
            }
            None => Value::undefined(),
        };
        handed.push(value);
    }
    Ok(Some(handed))
}

/// The symbol `value`'s kind is read under.
fn symbol(value: &Value<'_>) -> char {
    if value.is_undefined() {
        'm'
    } else if value.is_function() {
        'f'
    } else if value.is_null() {
        'l'
    } else if value.is_bool() {
        'b'
    } else if value.is_number() {
        'n'
    } else if value.is_string() {
        's'
    } else if value.is_array() {
        ARRAY_SYMBOL
    } else {
        'o'
    }
}

/// WHICH argument of `symbols` each parameter of `params` is matched by, or `None` for a
/// call the signature does not read at all.
///
/// Every parameter is matched, and no argument is left over for a parameter the signature
/// does not declare: the reading is of the WHOLE call. It is GREEDY — a parameter matches
/// the argument in front of it where it takes that kind — and falls back to matching
/// nothing where it may, which is the reading the language's own regular expression over
/// the kinds makes. The recursion is one frame per PARAMETER, and a signature declares a
/// fixed few.
fn assigned(params: &[Param], symbols: &[char], at: usize) -> Option<Vec<Option<usize>>> {
    let Some((param, rest)) = params.split_first() else {
        return (at == symbols.len()).then(Vec::new);
    };
    if symbols
        .get(at)
        .is_some_and(|kind| param.accepts.contains(*kind))
    {
        if let Some(rest) = assigned(rest, symbols, at + 1) {
            let mut read = vec![Some(at)];
            read.extend(rest);
            return Some(read);
        }
    }
    if param.optional {
        if let Some(rest) = assigned(rest, symbols, at) {
            let mut read = vec![None];
            read.extend(rest);
            return Some(read);
        }
    }
    None
}

/// Whether `params` reads the WHOLE of `symbols`.
#[cfg(test)]
fn admits(params: &[Param], symbols: &[char]) -> bool {
    assigned(params, symbols, 0).is_some()
}

/// How far `params` reads into `symbols`, or `None` for a reading that cannot be made
/// at all — the same greedy reading [`assigned`] makes, of a PREFIX of the call rather
/// than the whole of it, which is what [`stopped_at`] counts with.
fn reached(params: &[Param], symbols: &[char], at: usize) -> Option<usize> {
    let Some((param, rest)) = params.split_first() else {
        return Some(at);
    };
    if symbols
        .get(at)
        .is_some_and(|kind| param.accepts.contains(*kind))
    {
        if let Some(read) = reached(rest, symbols, at + 1) {
            return Some(read);
        }
    }
    match param.optional {
        true => reached(rest, symbols, at),
        false => None,
    }
}

/// The argument position the reading of `symbols` against `params` stopped at, counted
/// as the language counts arguments: from one.
///
/// The signature is read one parameter at a time, and the position reported is the
/// argument after the last one a reading of the parameters SO FAR could reach — so a
/// call the whole signature cannot read, but every prefix of it can, is reported at the
/// argument the signature has no parameter left for.
fn stopped_at(params: &[Param], symbols: &[char]) -> usize {
    let mut read = 0;
    for taken in 1..=params.len() {
        match reached(&params[..taken], symbols, 0) {
            None => return read + 1,
            Some(reached) => read = reached,
        }
    }
    read + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signature of `$substring`: a string the call may leave to the context item, a
    /// number, and an optional number.
    const SUBSTRING: &[Param] = &[
        Param::from_context(STRING),
        Param::required(NUMBER),
        Param::optional(NUMBER),
    ];

    /// The signature of `$sort`: an array, and an optional comparator.
    const SORT: &[Param] = &[Param::required(ARRAY), Param::optional(FUNCTION)];

    /// The position a refused call reports is the one the reading of the signature
    /// stopped at, which is not in general the first argument of the wrong kind.
    ///
    /// Rows vary along where the mismatch sits and whether a parameter before it may be
    /// matched with nothing, which is what the position generalises over.
    #[test]
    fn a_refused_call_reports_the_position_the_reading_stopped_at() {
        // (case, the signature, the kinds the call hands it, the position reported)
        let cases: [(&str, &[Param], &str, usize); 6] = [
            (
                "a string parameter left out, carrying the mismatch onto the third argument",
                SUBSTRING,
                "nns",
                3,
            ),
            (
                "a string parameter left out and no parameter left for the third argument",
                SUBSTRING,
                "nnn",
                3,
            ),
            (
                "the second argument of the wrong kind, with the first one read",
                SUBSTRING,
                "ssn",
                2,
            ),
            (
                "a first argument of a kind no parameter of the signature takes",
                SUBSTRING,
                "lnn",
                1,
            ),
            (
                "a comparator that is not a function",
                SORT,
                "as",
                2,
            ),
            (
                "an argument the signature declares no parameter for",
                SORT,
                "aff",
                3,
            ),
        ];
        for (case, params, kinds, expected) in cases {
            let symbols: Vec<char> = kinds.chars().collect();
            assert!(
                !admits(params, &symbols),
                "case {case:?}: expected the call {kinds:?} to be refused"
            );
            let reported = stopped_at(params, &symbols);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected argument {expected}, got {reported}"
            );
        }
    }

    /// And a call the signature admits is read rather than refused.
    ///
    /// Rows vary along how many of the optional parameters the call matches, and along
    /// the kind handed to a parameter that takes several.
    #[test]
    fn a_call_the_signature_admits_is_read() {
        // (case, the signature, the kinds the call hands it)
        let cases: [(&str, &[Param], &str); 5] = [
            ("every parameter matched", SUBSTRING, "snn"),
            ("the optional length left out", SUBSTRING, "sn"),
            ("a length the data does not hold", SUBSTRING, "snm"),
            ("an array with no comparator", SORT, "a"),
            ("an array with a comparator", SORT, "af"),
        ];
        for (case, params, kinds) in cases {
            let symbols: Vec<char> = kinds.chars().collect();
            assert!(
                admits(params, &symbols),
                "case {case:?}: expected the call {kinds:?} to be admitted"
            );
        }
    }
}
