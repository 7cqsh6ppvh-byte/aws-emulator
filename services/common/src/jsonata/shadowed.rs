// SPDX-License-Identifier: CC0-1.0

//! The functions of the language's library whose binding in this engine does not
//! compute what the language defines, SHADOWED by one that does.
//!
//! [`super::library`] supplies the functions this engine does not bind at all. This
//! module is for the other half of the same problem: a function the engine DOES bind
//! and that answers something else — a numeric cast that cannot read a hexadecimal
//! string, a fold whose reducer is handed the wrong position, a string comparison that
//! orders the astral planes differently from the language's own, a substring that ends
//! the evaluation instead of answering the documented edge, a call the language refuses
//! on its signature that is quietly answered with nothing.
//!
//! ## Why they are bound in the LANGUAGE and not on the engine's extension seam
//!
//! For the reason [`super::clock`] binds the clock functions there: the engine binds its
//! own native functions when an evaluation STARTS, after everything a caller registered
//! ([`::jsonata_rs::JsonAta::register_function`]), so a registration under one of its own
//! names is replaced by it and never reached. What IS left is the language's own binding
//! form — a BLOCK binds a name in a frame of its own, and a name bound there shadows the
//! binding around it for the rest of the block — so the expression is evaluated as the
//! body of a block that binds each of these names to the replacement
//! ([`binding_block`]). Nothing of the caller's text is inspected, matched or rewritten:
//! it is the body of the block, evaluated exactly as written, and the expression a
//! diagnosis quotes stays the one the caller wrote.
//!
//! The replacements themselves are registered under names of this crate's own, which the
//! block reads once and then leaves bound to nothing, so the caller's expression sees
//! only the language's names.
//!
//! Each replacement reads its call against the function's SIGNATURE ([`super::signature`])
//! and computes from the arguments it is handed, as the language defines that function.
//! None opens a host surface the engine does not already open, and each walk over a value
//! a caller handed in carries the same explicit budget every walk in this seam does
//! ([`super::library::MAX_WALKED_VALUES`]).

use std::time::SystemTime;

use ::jsonata_rs::{ArrayFlags, Error, FunctionContext, JsonAta, Result, Value};

use super::library::{argument, truthy, walked, MAX_WALKED_VALUES};
use super::signature::{
    validated, Param, ANY, ARRAY, BOOLEAN, FUNCTION, JSON, NUMBER, NUMBER_STRING_OR_BOOLEAN,
    STRING, STRING_OR_FUNCTION,
};

/// Bind every replacement this module supplies on `parsed`, before it is evaluated.
///
/// The names are this crate's own; [`binding_block`] is what puts each replacement under
/// the name the LANGUAGE calls it by.
pub(super) fn bind(parsed: &JsonAta<'_>) {
    parsed.register_function(BOUND_NUMBER, 1, number);
    parsed.register_function(BOUND_ROUND, 2, round);
    parsed.register_function(BOUND_SORT, 2, sort);
    parsed.register_function(BOUND_REDUCE, 3, reduce);
    parsed.register_function(BOUND_UPPERCASE, 1, uppercase);
    parsed.register_function(BOUND_STRING, 2, string_of);
    parsed.register_function(BOUND_SUBSTRING, 3, substring);
    // One MORE argument than the signature declares a parameter for, because the engine
    // refuses a call past the arity a function is registered with before the function
    // itself reads it: a call handing one argument too many is refused HERE, at the
    // position the language's own reading of the signature names ([`validated`]).
    parsed.register_function(BOUND_COUNT, 2, count);
    parsed.register_function(BOUND_EXISTS, 2, exists);
    // The reading of a call in front of a binding this module does not replace, and the
    // call itself: the function's own name, the function, and the arguments the wrapper
    // hands it ([`GUARDED`]).
    parsed.register_function(BOUND_GUARD, 2 + GUARDED_ARITY, guard);
}

/// `text` evaluated with every name below bound to the replacement for it, and — where
/// the calling service supplied the instant its own clock stands at — with the
/// language's two clock functions bound to that instant ([`super::clock`]).
///
/// The body is `text` unchanged, so what the block answers is what the expression
/// answers. Each of this crate's own names is read ONCE, into the language's name for
/// it, and then bound to nothing: a name no binding is reached through is the
/// `undefined` every unbound name is, so the caller's expression reads exactly the
/// language's own library.
pub(super) fn binding_block(text: &str, clock: Option<SystemTime>) -> String {
    let mut block = String::from("(");
    if let Some(clock) = clock {
        block.push_str(&super::clock::bindings(clock));
    }
    for (language, bound) in SHADOWED {
        block.push_str(&format!("${language} := ${bound}; "));
    }
    // A binding this module does not replace, with the READING of the call in front of
    // it: the engine's own function stays, and the reading is what reaches it. Both the
    // function and the reading are handed to the wrapper as ARGUMENTS, so the wrapper's
    // own frame holds them and the names below are left bound to nothing like every
    // other name this block reads. The wrapper itself is ONE call, because the block is
    // parsed and evaluated again for every expression this seam evaluates.
    block.push_str(&format!(
        "${WRAPPER} := function($native, $named, $reading){{ function($a,$b,$c,$d){{ \
         $reading($named,$native,$a,$b,$c,$d) }} }}; "
    ));
    for (language, _) in GUARDED {
        block.push_str(&format!(
            "${language} := ${WRAPPER}(${language}, \"{language}\", ${BOUND_GUARD}); "
        ));
    }
    for (_, bound) in SHADOWED {
        block.push_str(&format!("${bound} := ${UNBOUND}; "));
    }
    block.push_str(&format!("${WRAPPER} := ${UNBOUND}; "));
    block.push_str(&format!("${BOUND_GUARD} := ${UNBOUND}; "));
    block.push_str(text);
    block.push(')');
    block
}

/// Each function this module replaces: the name the LANGUAGE calls it by, and the name
/// this crate binds the replacement under.
const SHADOWED: &[(&str, &str)] = &[
    ("number", BOUND_NUMBER),
    ("round", BOUND_ROUND),
    ("sort", BOUND_SORT),
    ("reduce", BOUND_REDUCE),
    ("uppercase", BOUND_UPPERCASE),
    ("string", BOUND_STRING),
    ("substring", BOUND_SUBSTRING),
    ("count", BOUND_COUNT),
    ("exists", BOUND_EXISTS),
];

/// Each function whose binding in this engine COMPUTES what the language defines and
/// reads the CALL against the signature differently: the name the language calls it by,
/// and the signature the reading holds a call to.
///
/// The engine's own function stays — what is added is the reading in front of it
/// ([`guard`]), because a call the signature admits must compute exactly what it computed
/// before. A call it does NOT admit is refused at the position the language's own reading
/// names, which for a function whose first parameter may be taken from the expression's
/// context item is a position the engine's own per-argument check does not reach.
const GUARDED: &[(&str, &[Param])] = &[("replace", REPLACE_SIGNATURE)];

/// How many arguments the wrapper [`binding_block`] writes hands a guarded function,
/// which is the most any signature in [`GUARDED`] declares parameters for.
const GUARDED_ARITY: usize = 4;

/// The names this crate binds the replacements under, which [`binding_block`] leaves
/// bound to nothing once it has read each of them.
///
/// Short, because the block carrying them is PARSED again for every expression this seam
/// evaluates and nothing a caller writes reads them.
const BOUND_NUMBER: &str = "rbNum";
const BOUND_ROUND: &str = "rbRnd";
const BOUND_SORT: &str = "rbSrt";
const BOUND_REDUCE: &str = "rbRdc";
const BOUND_UPPERCASE: &str = "rbUpr";
const BOUND_STRING: &str = "rbStr";
const BOUND_SUBSTRING: &str = "rbSub";
const BOUND_COUNT: &str = "rbCnt";
const BOUND_EXISTS: &str = "rbExs";
const BOUND_GUARD: &str = "rbRead";

/// The name the block binds the wrapper it writes under, which it also leaves bound to
/// nothing.
const WRAPPER: &str = "rbWrap";

/// The name [`binding_block`] reads nothing through, which is what it leaves each of the
/// names above bound to.
const UNBOUND: &str = "rbNone";

/// `$number(arg)`: "Casts the arg parameter to a number using the following casting
/// rules: Numbers are unchanged; Strings that contain a sequence of characters that
/// represent a legal JSON number are converted to that number; Hexadecimal numbers start
/// with 0x; Boolean true casts to 1, Boolean false casts to 0; All other values cause an
/// error to be thrown."
fn number<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(NUMBER_NAME, NUMBER_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() || value.is_number() {
        return Ok(value);
    }
    if value.is_bool() {
        let cast = match value.as_bool() {
            true => 1.0,
            false => 0.0,
        };
        return Ok(Value::number(context.arena, cast));
    }
    match cast_to_number(value.as_str().as_ref()) {
        Some(cast) => Ok(Value::number(context.arena, cast)),
        None => Err(Error::D3030NonNumericCast(
            context.char_index,
            value.serialize(false),
        )),
    }
}

/// The number `text` spells, or `None` for a text that spells none.
///
/// Two kinds of notation: the DECIMAL form the language validates a numeric string with
/// — an optional minus, digits, an optional fraction, an optional exponent — and the radix
/// forms it reads a number in ("Hexadecimal numbers start with 0x"). A radix form is read
/// by the language's own INTEGER parse, which detects the hexadecimal opening and no
/// other — so a hexadecimal form is the figure its digits spell, and an octal or a binary
/// form is read as the leading zero it begins with, the opening letter ending the parse. A
/// text neither form covers is no number the language reads: a missing integer part, a
/// sign in front of a radix form, a digit of another script.
///
/// The decimal form is scanned here rather than handed to a JSON reader because it is NOT
/// the JSON grammar: JSON writes no leading zero and the language's own validation admits
/// one.
fn cast_to_number(text: &str) -> Option<f64> {
    for notation in RADIX_NOTATIONS {
        let Some(digits) = text
            .strip_prefix(notation.opening)
            .or_else(|| text.strip_prefix(&notation.opening.to_uppercase()))
        else {
            continue;
        };
        if digits.is_empty()
            || !digits
                .chars()
                .all(|digit| digit.is_digit(notation.radix))
        {
            return None;
        }
        return match notation.read {
            true => u128::from_str_radix(digits, notation.radix)
                .ok()
                .map(|read| read as f64),
            false => Some(0.0),
        };
    }
    decimal_number(text)?;
    text.parse::<f64>().ok().filter(|read| read.is_finite())
}

/// One radix notation the language reads a number in: the opening it is written with, the
/// radix its digits are read in, and whether the language's integer parse reads those
/// digits at all.
struct Radix {
    opening: &'static str,
    radix: u32,
    read: bool,
}

/// The radix notations the language reads a number in.
const RADIX_NOTATIONS: &[Radix] = &[
    Radix {
        opening: "0x",
        radix: 16,
        read: true,
    },
    Radix {
        opening: "0o",
        radix: 8,
        read: false,
    },
    Radix {
        opening: "0b",
        radix: 2,
        read: false,
    },
];

/// Whether `text` is a number in the DECIMAL form the language validates a numeric string
/// with: an optional minus, an integer part of at least one digit, an optional fraction of
/// at least one digit, and an optional exponent.
fn decimal_number(text: &str) -> Option<()> {
    let digits = text.as_bytes();
    let mut at = 0;
    if digits.get(at) == Some(&b'-') {
        at += 1;
    }
    let from = at;
    while digits.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    if at == from {
        return None;
    }
    if digits.get(at) == Some(&b'.') {
        at += 1;
        let from = at;
        while digits.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == from {
            return None;
        }
    }
    if matches!(digits.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(digits.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let from = at;
        while digits.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == from {
            return None;
        }
    }
    (at == digits.len()).then_some(())
}

/// `$round(number [, precision])`: "Returns the value of the number parameter rounded to
/// the number of decimal places specified by the optional precision parameter. […] This
/// function uses the 'Round half to even' strategy."
fn round<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(ROUND_NAME, ROUND_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() {
        return Ok(value);
    }
    let places = handed
        .get(1)
        .filter(|places| places.is_number())
        .map_or(0.0, |places| places.as_f64());
    Ok(Value::number(
        context.arena,
        rounded(value.as_f64(), places),
    ))
}

/// `value` rounded to `places` decimal places, half to even.
///
/// The rounding itself is to the NEAREST whole number, with a value exactly between two
/// of them taken upwards; a value that was exactly between them and came to an odd
/// number is then taken to the even one, which is what "round half to even" states.
///
/// A precision past what the figure carries decides the answer on its own, so it is
/// answered rather than computed with: a double holds no digit that far out, so rounding
/// to more places than it carries leaves the figure as it is, and rounding to a multiple
/// larger than any finite figure leaves nothing of it.
fn rounded(value: f64, places: f64) -> f64 {
    let scale = match places == 0.0 {
        true => 1.0,
        false => 10.0_f64.powf(places),
    };
    if !scale.is_finite() {
        return value;
    }
    if scale == 0.0 {
        return 0.0;
    }
    let scaled = value * scale;
    let mut whole = (scaled + 0.5).floor();
    if (scaled - whole).abs() == 0.5 && whole % 2.0 != 0.0 {
        whole -= 1.0;
    }
    whole / scale
}

/// `$sort(array [, function])`: "Returns an array containing all the values in the array
/// parameter, but sorted into order. […] If a comparator function is supplied, then it
/// must be a function that takes two parameters […] and that returns true if the first
/// parameter should be placed after the second parameter in the desired sort order."
///
/// The order is STABLE — two members the comparison does not separate stay in the order
/// the array holds them — which is what the language's own merge of the two halves
/// gives.
fn sort<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(SORT_NAME, SORT_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() {
        return Ok(value);
    }
    // "If the array contains a single value, then that value is returned": an array of
    // one value and an empty array are their own sorted order, and so is a value that is
    // not an array at all.
    if !value.is_array() || value.len() <= 1 {
        return Ok(value);
    }
    let comparator = handed.get(1).copied().filter(|given| given.is_function());
    let members: Vec<&'a Value<'a>> = value.members().collect();
    let mut left = MAX_WALKED_VALUES;
    let ordered = merged(&context, comparator, members, &mut left)?;
    let sorted = Value::array(context.arena, ArrayFlags::empty());
    for member in ordered {
        sorted.push(member);
    }
    Ok(sorted)
}

/// `members` in order, by merging the two halves of them: one pass per level, with the
/// member from the left half taken whenever the comparison does not place it after the
/// one from the right, which is what makes the order stable.
///
/// Iterative over the runs rather than recursive: the array is a caller's and may hold
/// as many members as the arena admits, which this thread's stack does not bound.
fn merged<'a>(
    context: &FunctionContext<'a, '_>,
    comparator: Option<&'a Value<'a>>,
    members: Vec<&'a Value<'a>>,
    left: &mut usize,
) -> Result<Vec<&'a Value<'a>>> {
    let mut ordered = members;
    let mut run = 1;
    while run < ordered.len() {
        let mut merged: Vec<&'a Value<'a>> = Vec::with_capacity(ordered.len());
        let mut from = 0;
        while from < ordered.len() {
            let middle = (from + run).min(ordered.len());
            let to = (from + 2 * run).min(ordered.len());
            let (mut first, mut second) = (from, middle);
            while first < middle || second < to {
                walked(left)?;
                let take_first = match (first < middle, second < to) {
                    (true, false) => true,
                    (false, _) => false,
                    // The member from the right half is taken only when the left one is
                    // placed AFTER it, so an undecided pair keeps its order.
                    (true, true) => !after(context, comparator, ordered[first], ordered[second])?,
                };
                match take_first {
                    true => {
                        merged.push(ordered[first]);
                        first += 1;
                    }
                    false => {
                        merged.push(ordered[second]);
                        second += 1;
                    }
                }
            }
            from = to;
        }
        ordered = merged;
        run *= 2;
    }
    Ok(ordered)
}

/// Whether `first` is placed AFTER `second`: what the supplied comparator answers, or
/// the language's own comparison of two values of the same kind.
///
/// The default comparison is over numbers and over strings, and a string is compared the
/// way the language compares one: by the UTF-16 code units it is written in, so a
/// character outside the basic plane — written as a surrogate pair — orders by the first
/// of those units rather than by its own code point.
///
/// A pair that comparison does not order — two values of different kinds, or a value of a
/// kind it orders none of — is a sort the call has to supply a comparator for, which is
/// what the language refuses the single-argument form with rather than answering an order
/// it did not decide ([`super::worded`], for a code the engine's error type has no
/// variant of).
fn after<'a>(
    context: &FunctionContext<'a, '_>,
    comparator: Option<&'a Value<'a>>,
    first: &'a Value<'a>,
    second: &'a Value<'a>,
) -> Result<bool> {
    if let Some(comparator) = comparator {
        let answered = context.evaluate_function(comparator, &[first, second])?;
        let mut left = MAX_WALKED_VALUES;
        return truthy(answered, &mut left);
    }
    if first.is_number() && second.is_number() {
        return Ok(first.as_f64() > second.as_f64());
    }
    if first.is_string() && second.is_string() {
        return Ok(utf16_units(first.as_str().as_ref()) > utf16_units(second.as_str().as_ref()));
    }
    super::worded(UNORDERED.to_string());
    Err(Error::T0410ArgumentNotValid(
        context.char_index,
        1,
        SORT_NAME.to_string(),
    ))
}

/// What the language refuses a single-argument sort over values it does not order with.
const UNORDERED: &str = "D3070: The single argument form of the sort function can only be \
                        applied to an array of strings or an array of numbers. Use the \
                        second argument to specify a comparison function";

/// `text` as the UTF-16 code units it is written in, which is the sequence the language
/// compares two strings by.
fn utf16_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `$reduce(array, function [, init])`: "Returns an aggregated value derived from
/// applying the function parameter successively to each value in array in combination
/// with the result of the previous application of the function. […] The function must
/// accept at least two arguments, and behaves like an infix operator between each value
/// within the array. The signature of this supplied function must be of the form:
/// `myfunc($accumulator, $value[, $index[, $array]])`."
///
/// The POSITION the reducer is handed is the position in the array of the value being
/// folded in. A fold given no initial value starts from the array's first value, so the
/// first position the reducer sees is the second of the array; a fold given one starts
/// from it, so the first position is the array's own first.
fn reduce<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(REDUCE_NAME, REDUCE_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() {
        return Ok(value);
    }
    let reducer = argument(&handed, 1);
    let initial = handed.get(2).copied().unwrap_or_else(Value::undefined);
    let members: Vec<&'a Value<'a>> = match value.is_array() {
        true => value.members().collect(),
        false => vec![value],
    };
    let (mut folded, from) = match initial.is_undefined() {
        true => match members.first() {
            Some(first) => (*first, 1),
            // No values and no initial value: there is nothing for the fold to answer.
            None => return Ok(Value::undefined()),
        },
        false => (initial, 0),
    };
    let mut left = MAX_WALKED_VALUES;
    for (position, member) in members.iter().enumerate().skip(from) {
        walked(&mut left)?;
        let mut applied: Vec<&'a Value<'a>> = vec![folded, member];
        // As many arguments as the reducer takes, which is how the language applies a
        // function it hands an accumulator, a value and that value's position to.
        if reducer.arity() >= 3 {
            applied.push(Value::number(context.arena, position as f64));
        }
        if reducer.arity() >= 4 {
            applied.push(value);
        }
        folded = context.evaluate_function(reducer, &applied)?;
    }
    Ok(folded)
}

/// `$uppercase(str)`: "Returns a string with all the characters of str converted to
/// uppercase."
///
/// A STRING, as the signature declares: a value of another kind is a call the signature
/// does not admit rather than one answered with nothing.
fn uppercase<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(UPPERCASE_NAME, UPPERCASE_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() {
        return Ok(value);
    }
    let raised = value.as_str().to_uppercase();
    Ok(Value::string(context.arena, &raised))
}

/// `$string(arg [, prettify])`: "Casts the arg parameter to a string […] If prettify is
/// true, then 'prettified' JSON is produced. i.e. One line per field and lines will be
/// indented based on the field depth."
///
/// The indentation is TWO spaces per level, which is the one the language's own
/// serialization writes.
///
/// BOTH forms write one object's members in the order the document carries them
/// ([`serialized`]), because they are two renderings of the same JSON text: the cast is
/// how a workflow turns structured data into a payload another call is made with, so a
/// caller that compares, signs or hashes that text reads the document it handed in.
fn string_of<'a>(
    context: FunctionContext<'a, '_>,
    args: &[&'a Value<'a>],
) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(STRING_NAME, STRING_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() {
        return Ok(value);
    }
    // "Strings are unchanged": the cast of a string is the string itself rather than the
    // JSON text of it.
    if value.is_string() {
        return Ok(value);
    }
    let prettify = handed
        .get(1)
        .is_some_and(|prettify| prettify.is_bool() && prettify.as_bool());
    let mut left = MAX_WALKED_VALUES;
    let text = serialized(value, prettify, 0, &mut left)?;
    Ok(Value::string(context.arena, &text))
}

/// The compact JSON text of `value`, for the seam itself: the value an expression
/// produced is read back out of this text ([`super::contained`]), so it carries the
/// member order the document that value came from writes ([`serialized`]) rather than the
/// engine's own hash order — the same text the language's `$string` writes for it.
///
/// The engine's own serialization answers for a value this walk will not follow: its
/// budget is spent, or it nests past what this seam evaluates over. That text is NOT
/// order-stable — it is the hash order this exists to avoid — and it is written only for
/// a value the caller is already being refused for, which is why it is answered rather
/// than withheld: a value no walk may follow has no order to report.
pub(super) fn json_text<'a>(value: &'a Value<'a>) -> String {
    let mut left = MAX_WALKED_VALUES;
    serialized(value, false, 0, &mut left).unwrap_or_else(|_| value.serialize(false))
}

/// The JSON text of `value`: `prettified` writes one line per member and indents it by
/// its depth, of which `depth` levels are already open, and the compact form writes the
/// same text with no separator whitespace at all.
///
/// Every value that is not a document of its own is written by the engine's own
/// serialization, so a number, a string and a literal read exactly as they do in the
/// text the engine writes. That is also why the layout is written here rather than by a
/// JSON serializer: a round trip through one would RE-RENDER every number out of a
/// double of its own reading, and the text of a value this engine produced is the text
/// the engine writes for it.
///
/// A document's members are written in the order the document the value was read from
/// writes them ([`super::member_order`]): the engine's own object is a hash map, which
/// retains neither that order nor the order it was built in and answers two different
/// orders for two reads of ONE document, so the order comes from the document this seam
/// was handed. An object no document of this evaluation carries the names of — one an
/// expression's own constructor built — is written by name, which is the one
/// deterministic order left for it.
///
/// `left` bounds how many values the walk visits, as every walk over a caller's value in
/// this seam is bounded, and `depth` bounds the recursion.
fn serialized<'a>(
    value: &'a Value<'a>,
    prettify: bool,
    depth: usize,
    left: &mut usize,
) -> Result<String> {
    walked(left)?;
    if depth > super::MAX_EVALUATION_DEPTH {
        return Err(Error::U1001StackOverflow);
    }
    // What one level of the layout is: the prettified form opens a line per member and
    // indents it, and the compact form writes no separator whitespace at all.
    let (opened, closed, between, after_name) = match prettify {
        true => (INDENT.repeat(depth + 1), INDENT.repeat(depth), ",\n", ": "),
        false => (String::new(), String::new(), ",", ":"),
    };
    let line = match prettify {
        true => "\n",
        false => "",
    };
    if value.is_array() {
        if value.is_empty() {
            return Ok("[]".to_string());
        }
        let mut written: Vec<String> = Vec::with_capacity(value.len());
        for member in value.members() {
            written.push(format!(
                "{opened}{}",
                serialized(member, prettify, depth + 1, left)?
            ));
        }
        return Ok(format!("[{line}{}{line}{closed}]", written.join(between)));
    }
    if value.is_object() {
        let members = ordered_members(value);
        if members.is_empty() {
            return Ok("{}".to_string());
        }
        let mut written: Vec<String> = Vec::with_capacity(members.len());
        for (name, member) in members {
            written.push(format!(
                "{opened}{}{after_name}{}",
                ::serde_json::Value::String(name.to_string()),
                serialized(member, prettify, depth + 1, left)?
            ));
        }
        return Ok(format!("{{{line}{}{line}{closed}}}", written.join(between)));
    }
    Ok(value.serialize(false))
}

/// The members of the object `value`, in the order the document it was read from writes
/// them.
///
/// By NAME where no document of this evaluation carries exactly those names in one order
/// ([`super::member_order`]), and by name among any members such an order leaves out, so
/// the order is total however much of it the documents decided.
fn ordered_members<'a>(value: &'a Value<'a>) -> Vec<(&'a str, &'a Value<'a>)> {
    let mut members: Vec<(&str, &Value<'_>)> = value
        .entries()
        .map(|(name, member)| (name.as_str(), *member))
        .collect();
    members.sort_by_key(|(name, _)| *name);
    let names: Vec<&str> = members.iter().map(|(name, _)| *name).collect();
    if let Some(places) = super::member_order::places(&names) {
        let mut placed: Vec<(usize, (&str, &Value<'_>))> =
            places.into_iter().zip(members).collect();
        placed.sort_by_key(|(place, _)| *place);
        return placed.into_iter().map(|(_, member)| member).collect();
    }
    members
}

/// What one level of a prettified document is indented by.
const INDENT: &str = "  ";

/// `$substring(str, start [, length])`: "Returns a string containing the characters in
/// the first parameter str starting at position start (zero-offset). […] If length is
/// specified, then the substring will contain maximum length characters. If start is
/// negative then it indicates the number of characters from the end of str."
///
/// The characters are the string's own CHARACTERS rather than the units it is encoded
/// in, so a start or a length counts a character outside the basic plane once. A start
/// past the end of the string selects no characters, which is the empty string, and so
/// does a length that is not positive.
fn substring<'a>(
    context: FunctionContext<'a, '_>,
    args: &[&'a Value<'a>],
) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(SUBSTRING_NAME, SUBSTRING_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    if value.is_undefined() {
        return Ok(value);
    }
    let text = value.as_str();
    let characters: Vec<char> = text.chars().collect();
    let length = characters.len() as f64;
    let start = handed
        .get(1)
        .filter(|start| start.is_number())
        .map_or(0.0, |start| start.as_f64().trunc());
    let from = match start < 0.0 {
        true => (length + start).max(0.0),
        false => start.min(length),
    } as usize;
    let taken = handed.get(2).filter(|taken| taken.is_number());
    let to = match taken {
        Some(taken) => match taken.as_f64().trunc() {
            // "If length is not specified, then the substring will contain all the
            // characters to the end" — a length that selects nothing selects nothing.
            counted if counted <= 0.0 => from,
            counted => ((from as f64) + counted).min(length) as usize,
        },
        None => characters.len(),
    };
    let selected: String = characters.get(from..to).unwrap_or_default().iter().collect();
    Ok(Value::string(context.arena, &selected))
}

/// `$count(array)`: "Returns the number of items in the array parameter. If the array
/// parameter is not an array, but rather a value of another JSON type, then the
/// parameter is treated as a singleton array containing that value."
///
/// It is replaced for its SIGNATURE alone: the count itself is the one the language
/// states, and what the engine answers differently is the position a call handing an
/// argument the signature declares no parameter for is refused at ([`validated`]).
fn count<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(COUNT_NAME, COUNT_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    let value = argument(&handed, 0);
    let counted = if value.is_undefined() {
        0
    } else if value.is_array() {
        value.len()
    } else {
        1
    };
    Ok(Value::number(context.arena, counted as f64))
}

/// `$exists(arg)`: "Returns boolean true if the arg expression evaluates to a value, or
/// false if the expression does not match anything."
///
/// Replaced for its signature, exactly as [`count`] is.
fn exists<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let Some(handed) = validated(EXISTS_NAME, EXISTS_SIGNATURE, &context, args)? else {
        return Ok(Value::undefined());
    };
    Ok(Value::bool(!argument(&handed, 0).is_undefined()))
}

/// The READING of a call against the signature of a function this module does not
/// replace, and then that function: its own name, the function itself, and the arguments
/// the wrapper [`binding_block`] writes handed it.
///
/// It computes nothing of its own — the engine's own binding does that, called from here
/// — so what it may do is refuse the call the signature does not admit ([`validated`]),
/// and answer nothing for the call the reading found no value for.
///
/// The wrapper is a function of a FIXED number of parameters, so it hands on a value that
/// is not there for every parameter the call wrote nothing for. Those trailing absences
/// are not arguments of the call: they are dropped before the reading, which makes the
/// reading the one the language makes of the call as the caller wrote it. The function is
/// then called with the arguments that reading ALIGNED to its parameters, so a parameter
/// the call left to the expression's context item is handed that item rather than the
/// argument written after it.
fn guard<'a>(context: FunctionContext<'a, '_>, args: &[&'a Value<'a>]) -> Result<&'a Value<'a>> {
    let named = argument(args, 0);
    let native = argument(args, 1);
    if !named.is_string() || !native.is_function() {
        return Ok(Value::undefined());
    }
    let name = named.as_str();
    let Some((_, params)) = GUARDED
        .iter()
        .find(|(guarded, _)| *guarded == name.as_ref())
    else {
        return Ok(Value::undefined());
    };
    let mut handed: &[&'a Value<'a>] = args.get(2..).unwrap_or_default();
    while handed.last().is_some_and(|last| last.is_undefined()) {
        handed = handed.get(..handed.len() - 1).unwrap_or_default();
    }
    let Some(read) = validated(name.as_ref(), params, &context, handed)? else {
        return Ok(Value::undefined());
    };
    // A parameter the reading matched with nothing and the signature takes no context
    // item for is no argument of the call either, so it is dropped again before the call
    // is made: the function reads how many arguments it was handed.
    let mut aligned: &[&'a Value<'a>] = &read;
    while aligned.last().is_some_and(|last| last.is_undefined()) {
        aligned = aligned.get(..aligned.len() - 1).unwrap_or_default();
    }
    context.evaluate_function(native, aligned)
}

/// The names the LANGUAGE calls each replaced function by, which is the name its
/// refusals name ([`validated`]).
const NUMBER_NAME: &str = "number";
const ROUND_NAME: &str = "round";
const SORT_NAME: &str = "sort";
const REDUCE_NAME: &str = "reduce";
const UPPERCASE_NAME: &str = "uppercase";
const STRING_NAME: &str = "string";
const SUBSTRING_NAME: &str = "substring";
const COUNT_NAME: &str = "count";
const EXISTS_NAME: &str = "exists";

/// The signature of each replaced function, as the language declares it.
///
/// A first parameter the language lets an expression leave to its context item is
/// declared optional here, which is what the language's own reading of such a signature
/// does with it.
const NUMBER_SIGNATURE: &[Param] = &[Param::from_context(NUMBER_STRING_OR_BOOLEAN)];
const ROUND_SIGNATURE: &[Param] = &[Param::from_context(NUMBER), Param::optional(NUMBER)];
const SORT_SIGNATURE: &[Param] = &[Param::required(ARRAY), Param::optional(FUNCTION)];
const REDUCE_SIGNATURE: &[Param] = &[
    Param::required(ARRAY),
    Param::required(FUNCTION),
    Param::optional(JSON),
];
const UPPERCASE_SIGNATURE: &[Param] = &[Param::from_context(STRING)];
const STRING_SIGNATURE: &[Param] = &[Param::from_context(ANY), Param::optional(BOOLEAN)];
const SUBSTRING_SIGNATURE: &[Param] = &[
    Param::from_context(STRING),
    Param::required(NUMBER),
    Param::optional(NUMBER),
];
const COUNT_SIGNATURE: &[Param] = &[Param::required(ARRAY)];
const EXISTS_SIGNATURE: &[Param] = &[Param::required(ANY)];

/// `$replace(str, pattern, replacement [, limit])`: the string the replacement is made
/// in, which the call may leave to the expression's context item; the pattern and the
/// replacement, each a string or a function; and how many replacements at most.
const REPLACE_SIGNATURE: &[Param] = &[
    Param::from_context(STRING),
    Param::required(STRING_OR_FUNCTION),
    Param::required(STRING_OR_FUNCTION),
    Param::optional(NUMBER),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A numeric cast reads the notations the language reads a number in, and no other.
    ///
    /// Rows vary along the notation and along what is wrong with a text that spells no
    /// number: a figure JSON does not write, a digit of another script,
    /// no digits at all.
    #[test]
    fn a_numeric_cast_reads_json_and_radix_notation() {
        // (case, the text, the number it spells)
        let cases: [(&str, &str, Option<f64>); 15] = [
            ("a whole number", "17", Some(17.0)),
            ("a negative whole number", "-17", Some(-17.0)),
            ("a negative zero", "-0", Some(0.0)),
            ("a fraction", "1.25", Some(1.25)),
            ("an exponent", "1e3", Some(1000.0)),
            ("a hexadecimal form", "0x12", Some(18.0)),
            ("an upper-case hexadecimal form", "0XFF", Some(255.0)),
            ("an octal form", "0o17", Some(0.0)),
            ("a binary form", "0b101", Some(0.0)),
            ("a digit no radix admits", "0b123", None),
            ("a signed hexadecimal form", "-0x12", None),
            ("a leading zero", "012", Some(12.0)),
            ("no integer part", ".5", None),
            ("a digit of another script", "\u{0661}", None),
            ("no digits at all", "", None),
        ];
        for (case, text, expected) in cases {
            let read = cast_to_number(text);
            // A negative zero and a zero are the same number, so the comparison is on
            // the figure rather than on its bits.
            let same = match (read, expected) {
                (Some(read), Some(expected)) => read == expected,
                (None, None) => true,
                _ => false,
            };
            assert!(
                same,
                "case {case:?}: expected {expected:?}, got {read:?} for {text:?}"
            );
        }
    }

    /// Rounding is to the nearest whole number at the precision asked for, with a value
    /// exactly between two of them taken to the even one.
    ///
    /// Rows vary along the sign, whether the value sits exactly between two whole
    /// numbers, and the precision asked for.
    #[test]
    fn rounding_takes_a_value_between_two_whole_numbers_to_the_even_one() {
        // (case, the value, the precision, the figure)
        let cases: [(&str, f64, f64, f64); 10] = [
            ("zero", 0.0, 0.0, 0.0),
            ("a half up to an even number", 3.5, 0.0, 4.0),
            ("a half down to an even number", 2.5, 0.0, 2.0),
            ("a negative half to an even number", -2.5, 0.0, -2.0),
            ("a quarter below a half", 1.25, 0.0, 1.0),
            ("a small fraction", 0.004, 0.0, 0.0),
            ("two decimal places", 1.2345, 2.0, 1.23),
            ("a negative precision", 1234.0, -2.0, 1200.0),
            // A precision past what the figure carries decides the answer on its own.
            ("more places than a double carries", 1.25, 400.0, 1.25),
            ("a multiple larger than any figure", 1.25, -400.0, 0.0),
        ];
        for (case, value, places, expected) in cases {
            let figure = rounded(value, places);
            assert!(
                (figure - expected).abs() < 1e-9,
                "case {case:?}: expected {expected}, got {figure}"
            );
        }
    }

    /// A string is compared by the UTF-16 code units it is written in, so a character
    /// outside the basic plane orders by the first of its two units.
    #[test]
    fn strings_are_compared_by_their_utf16_code_units() {
        let mut words = [
            "\u{1F600}", "\u{FF5A}", "A", "z", "\u{E9}", "ab", "a", "Z",
        ];
        words.sort_by_key(|word| utf16_units(word));
        assert_eq!(
            words,
            [
                "A",
                "Z",
                "a",
                "ab",
                "z",
                "\u{E9}",
                "\u{1F600}",
                "\u{FF5A}"
            ],
            "expected the surrogate pair to order before the full-width letter, got \
             {words:?}"
        );
    }
}
