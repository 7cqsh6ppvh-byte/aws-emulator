// SPDX-License-Identifier: CC0-1.0

//! What a BUILT-IN slot type makes of the words a user said.
//!
//! A slot's type decides what the words in its position MEAN. For a type the bot
//! declares, the meaning is the vocabulary the bot author wrote
//! ([`super::bot_model::ModelSlotType`]); for one Amazon Lex supplies — the
//! `AMAZON.*` references the control plane's `BuiltInOrCustomSlotTypeId` admits —
//! the meaning is Amazon's own, and the bot holds no vocabulary for it at all.
//!
//! Two kinds of built-in type, which is the whole of the rule here:
//!
//! * a type whose values have a NORMALIZED form — a time, a number — converts
//!   what was said into that form, which is what `Value$interpretedValue` ("the
//!   value that Amazon Lex V2 determines for the slot") then carries, with the
//!   candidate readings in `resolvedValues` ("a list of values that Amazon Lex V2
//!   determines are possible resolutions for the user input. The first value
//!   matches the interpretedValue"). Words that are no value of that type are no
//!   value at all, so the slot stays unfilled and the dialog goes on asking;
//! * a type whose values ARE the words — a name, a city, free-form input — leaves
//!   them standing, which is [`interpret`] answering `None` for it: there is
//!   nothing to convert, so the words the user said are the value.
//!
//! The conversions themselves are the ones the built-in types document:
//! `AMAZON.Time` "converts words that represent times into time values" and
//! reports a single reading as ISO-8601 `hh:mm` while "if the utterance is
//! ambiguous … Amazon Lex returns the possible resolutions" (its own example
//! lists the morning reading before the afternoon one), and `AMAZON.Number`
//! "converts words or numbers into digits", so the spelled-out word and the
//! digits are one value.

use ::chrono::NaiveTime;

/// The reference a slot carries for `AMAZON.Time`.
const AMAZON_TIME: &str = "AMAZON.Time";

/// The reference a slot carries for `AMAZON.Number`.
const AMAZON_NUMBER: &str = "AMAZON.Number";

/// The most characters of answer one built-in reading looks at.
///
/// The words come from a caller, and every reading below is linear in them; the
/// bound is well past any time or number a user says, so a longer answer is no
/// value of a normalizing built-in type rather than work this service does.
const MAX_SAID_CHARS: usize = 64;

/// What a built-in slot type made of what was said: the value Amazon Lex V2
/// determined, and the readings it was determined from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interpretation {
    /// `Value$interpretedValue`, which is `resolved`'s first entry.
    pub interpreted: String,
    /// `Value$resolvedValues`, interpreted value first.
    pub resolved: Vec<String>,
}

impl Interpretation {
    /// One reading, which is both the interpreted value and the whole of the
    /// resolutions.
    fn single(value: impl Into<String>) -> Self {
        let value = value.into();
        Self {
            interpreted: value.clone(),
            resolved: vec![value],
        }
    }

    /// Several readings, the first of which is the interpreted value — the order
    /// the member states ("the first value matches the interpretedValue").
    fn ranked(values: Vec<String>) -> Option<Self> {
        let interpreted = values.first()?.clone();
        Some(Self {
            interpreted,
            resolved: values,
        })
    }
}

/// What the built-in slot type `slot_type_id` makes of `said`.
///
/// `Some` for a type that NORMALIZES its values, carrying the reading it made;
/// `None` for one whose values are the words themselves, for an id that is no
/// built-in reference at all, and for words that are no value of a normalizing
/// type — the three cases the caller tells apart by also knowing whether the type
/// normalizes ([`normalizes`]).
pub fn interpret(slot_type_id: &str, said: &str) -> Option<Interpretation> {
    let said = said.trim();
    if said.chars().count() > MAX_SAID_CHARS {
        return None;
    }
    match built_in(slot_type_id)? {
        BuiltIn::Time => time(said),
        BuiltIn::Number => number(said),
    }
}

/// Does `slot_type_id` name a built-in slot type whose values have a normalized
/// form, so that words it cannot convert are no value of it?
pub fn normalizes(slot_type_id: &str) -> bool {
    built_in(slot_type_id).is_some()
}

/// The built-in types a reading is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuiltIn {
    Time,
    Number,
}

/// Which of them `slot_type_id` names, compared without regard to case as a
/// reference to one type is.
fn built_in(slot_type_id: &str) -> Option<BuiltIn> {
    let slot_type_id = slot_type_id.trim();
    if slot_type_id.eq_ignore_ascii_case(AMAZON_TIME) {
        return Some(BuiltIn::Time);
    }
    if slot_type_id.eq_ignore_ascii_case(AMAZON_NUMBER) {
        return Some(BuiltIn::Number);
    }
    None
}

/// The ISO-8601 `hh:mm` layout a time is reported in.
const TIME_OF_DAY: &str = "%H:%M";

/// The layout a said clock reading is read with once its meridiem is separated
/// from it: `chrono`'s `%I` is the hour on the clock face and `%p` the meridiem,
/// which is what turns `12 am` into the first minute of the day and `12 pm` into
/// midday.
const CLOCK_FACE: &str = "%I:%M %p";

/// The words that name a half of the day, so a reading carrying one names exactly
/// one time.
const MERIDIEMS: [&str; 2] = ["am", "pm"];

/// The words that name one time of day on their own, with the time each names.
///
/// `AMAZON.Time` "converts words that represent times into time values": midday
/// and midnight are the two times English names with a word rather than with a
/// clock reading, and each names exactly one.
const NAMED_TIMES: [(&str, &str); 2] = [("noon", "12:00"), ("midnight", "00:00")];

/// The time RANGES `AMAZON.Time` resolves to a code rather than to a clock
/// reading, with the code each resolves to.
///
/// The type's own documentation: "if the user's utterance resolves to a time
/// range, Amazon Lex V2 returns one of the following values" — `MO` for the
/// morning, `AF` for the afternoon, `EV` for the evening and `NI` for the night.
/// A range names a span of the day rather than one time in it, so the value is
/// the code for that span and there is nothing on the clock to report.
/// (Catalogue source: the `AMAZON.Time` built-in slot type reference.)
const TIME_RANGES: [(&str, &str); 4] = [
    ("morning", "MO"),
    ("afternoon", "AF"),
    ("evening", "EV"),
    ("night", "NI"),
];

/// The words a said range carries around the one that names it — "in the
/// morning", "this afternoon" — which say nothing about WHICH range it is. An
/// answer that names anything else beside the range word is read as the clock
/// reading it is not, so it is no value of the type: what a range resolves to is
/// published, which words may surround it is not.
const RANGE_FILLERS: [&str; 7] = ["in", "at", "on", "for", "during", "the", "this"];

/// What `AMAZON.Time` makes of `said`.
///
/// A reading that names a RANGE of the day is the code for that range
/// ([`time_range`]). One that names its half of the day — a meridiem, or one of
/// [`NAMED_TIMES`] — is the one time it names. A clock reading that does not is
/// ambiguous wherever the clock face allows two times, and then both are
/// reported: the morning one first, as the type's own example lists them, so the
/// interpreted value is the earlier of the two.
fn time(said: &str) -> Option<Interpretation> {
    let said = said.to_lowercase();
    let said = said.trim();
    if let Some(code) = time_range(said) {
        return Some(Interpretation::single(code));
    }
    for (word, named) in NAMED_TIMES {
        if said == word {
            return Some(Interpretation::single(named));
        }
    }
    if let Some((clock, meridiem)) = meridiem_of(said) {
        // The hour alone names the hour exactly ("10 AM" is ten o'clock), so the
        // reading is completed to the layout a clock face is read in.
        let clock = if clock.contains(':') {
            clock.to_string()
        } else {
            format!("{clock}:00")
        };
        let at = NaiveTime::parse_from_str(&format!("{clock} {meridiem}"), CLOCK_FACE).ok()?;
        return Some(Interpretation::single(at.format(TIME_OF_DAY).to_string()));
    }
    // A clock reading with no meridiem: `h:mm`, or an hour on its own.
    let (hour, minute) = match said.split_once(':') {
        Some((hour, minute)) => (
            hour.trim().parse::<u32>().ok()?,
            minute.trim().parse::<u32>().ok()?,
        ),
        None => (said.parse::<u32>().ok()?, 0),
    };
    if hour > 23 || minute > 59 {
        return None;
    }
    let readings = if hour == 0 || hour > 12 {
        // Only one time of day is written that way.
        vec![reading(hour, minute)]
    } else {
        // Both halves of the day are, so both are possible resolutions.
        vec![reading(hour % 12, minute), reading(hour % 12 + 12, minute)]
    };
    Interpretation::ranked(readings)
}

/// The code [`TIME_RANGES`] gives the range `said` names, or `None` when it names
/// none.
///
/// The range is named by ONE word, around which an answer carries only words that
/// say nothing about which range it is ([`RANGE_FILLERS`]): so "morning", "in the
/// morning" and "this morning" are the one range, while an answer naming anything
/// else beside it is not a range on its own.
fn time_range(said: &str) -> Option<&'static str> {
    let words: Vec<&str> = said
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty() && !RANGE_FILLERS.iter().any(|filler| filler == word))
        .collect();
    let [named] = words.as_slice() else {
        return None;
    };
    TIME_RANGES
        .iter()
        .find(|(word, _)| word == named)
        .map(|(_, code)| *code)
}

/// The clock reading and the meridiem `said` carries, or `None` when it names no
/// half of the day.
fn meridiem_of(said: &str) -> Option<(&str, &'static str)> {
    MERIDIEMS.into_iter().find_map(|meridiem| {
        said.strip_suffix(meridiem)
            .map(str::trim)
            .filter(|clock| !clock.is_empty())
            .map(|clock| (clock, meridiem))
    })
}

/// One time of day in the ISO-8601 layout a time slot reports.
fn reading(hour: u32, minute: u32) -> String {
    format!("{hour:02}:{minute:02}")
}

/// The English words for the numbers below twenty, by the value each names.
///
/// `AMAZON.Number` "converts words or numbers into digits", so the word and the
/// digits are one value of the type. Below twenty English names each number with
/// its own word; from twenty up it names the tens ([`TENS`]) and composes the rest
/// of a tens word and a unit word, which is the whole of the grammar read here.
const UNITS: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];

/// The English words for the tens, by the ten each names: see [`UNITS`].
const TENS: [(&str, u32); 8] = [
    ("twenty", 20),
    ("thirty", 30),
    ("forty", 40),
    ("fifty", 50),
    ("sixty", 60),
    ("seventy", 70),
    ("eighty", 80),
    ("ninety", 90),
];

/// What `AMAZON.Number` makes of `said`: the digits, whether the user wrote them
/// or said the word for them.
fn number(said: &str) -> Option<Interpretation> {
    let said = said.to_lowercase();
    let said = said.trim();
    if let Some(digits) = digits(said) {
        return Some(Interpretation::single(digits));
    }
    worded(said).map(|value| Interpretation::single(value.to_string()))
}

/// `said` read as digits, in the canonical form of the value it names — so a
/// number written with a sign, a leading zero or a trailing fractional zero is
/// the one number it is.
fn digits(said: &str) -> Option<String> {
    if let Ok(whole) = said.parse::<i64>() {
        return Some(whole.to_string());
    }
    let fraction = said.parse::<f64>().ok()?;
    fraction.is_finite().then(|| fraction.to_string())
}

/// `said` read as the English words for a number, or `None` when it is no such
/// word: the units and tens of [`UNITS`] and [`TENS`], a tens word composed with a
/// unit word (`twenty one`, `twenty-one`), and nothing else.
fn worded(said: &str) -> Option<u32> {
    let words: Vec<&str> = said
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|word| !word.is_empty())
        .collect();
    match words.as_slice() {
        [word] => unit(word).or_else(|| ten(word)),
        [first, second] => {
            let ten = ten(first)?;
            let unit = unit(second).filter(|unit| (1..10).contains(unit))?;
            Some(ten + unit)
        }
        _ => None,
    }
}

/// The value `word` names among [`UNITS`].
fn unit(word: &str) -> Option<u32> {
    UNITS
        .iter()
        .position(|named| *named == word)
        .map(|value| u32::try_from(value).unwrap_or(0))
}

/// The value `word` names among [`TENS`].
fn ten(word: &str) -> Option<u32> {
    TENS.iter()
        .find(|(named, _)| *named == word)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    //! What each normalizing built-in type makes of what was said, over a table
    //! spanning the written forms it accepts and the ones it does not; the
    //! end-to-end slot the readings fill is driven in the crate's
    //! `tests/all/built_in_slot_values.rs` suite.

    use super::*;

    #[test]
    fn a_time_reads_as_the_times_the_words_can_name() {
        // (case, what was said, the resolutions due, interpreted value first)
        let rows: [(&str, &str, &[&str]); 19] = [
            ("an afternoon time with its meridiem", "3:30 pm", &["15:30"]),
            ("an hour with its meridiem", "10 AM", &["10:00"]),
            ("a meridiem written without a space", "7:45pm", &["19:45"]),
            ("midnight by its meridiem", "12 am", &["00:00"]),
            ("midday by its meridiem", "12 pm", &["12:00"]),
            ("the word for midday", "noon", &["12:00"]),
            ("the word for midnight", "Midnight", &["00:00"]),
            // The time RANGES: a span of the day resolves to its own code, not
            // to a clock reading.
            ("the morning range as the one word for it", "morning", &["MO"]),
            ("the morning range as a user says it", "in the morning", &["MO"]),
            ("the afternoon range", "this afternoon", &["AF"]),
            ("the evening range", "in the evening", &["EV"]),
            ("the night range", "at night", &["NI"]),
            ("a range named in another case", "In The Morning", &["MO"]),
            // Words naming something else beside the range word: no reading of
            // this type at all.
            ("words that name no time", "gravel", &[]),
            ("an hour the clock face reads two ways", "7", &["07:00", "19:00"]),
            (
                "a clock reading the face reads two ways",
                "7:30",
                &["07:30", "19:30"],
            ),
            ("a reading only the afternoon has", "15:30", &["15:30"]),
            ("the last minute of the day", "23:59", &["23:59"]),
            ("an hour past the clock", "25:00", &[]),
        ];
        for (case, said, due) in rows {
            let got = interpret(AMAZON_TIME, said);
            match due.first() {
                None => assert!(
                    got.is_none(),
                    "case {case:?}: {said:?} is no time, so it must resolve to nothing, got {got:?}"
                ),
                Some(interpreted) => {
                    let got = got.unwrap_or_else(|| {
                        panic!("case {case:?}: {said:?} must read as {due:?}, got nothing")
                    });
                    let resolved: Vec<&str> =
                        got.resolved.iter().map(String::as_str).collect();
                    assert_eq!(
                        (got.interpreted.as_str(), resolved.as_slice()),
                        (*interpreted, due),
                        "case {case:?}: expected {due:?} with the first as the interpreted \
                         value, got {:?} / {resolved:?}",
                        got.interpreted
                    );
                }
            }
        }
    }

    #[test]
    fn a_number_reads_as_the_digits_it_names() {
        // (case, what was said, the digits due or "" for no value at all)
        let rows: [(&str, &str, &str); 10] = [
            ("digits", "3", "3"),
            ("a signed number", "-12", "-12"),
            ("a number with a leading zero", "007", "7"),
            ("a fraction", "2.5", "2.5"),
            ("the word for a unit", "three", "3"),
            ("the word for a teen", "seventeen", "17"),
            ("the word for a ten", "Forty", "40"),
            ("a composed word", "twenty one", "21"),
            ("a hyphenated composed word", "ninety-nine", "99"),
            ("words that name no number", "gravel", ""),
        ];
        for (case, said, due) in rows {
            let got = interpret(AMAZON_NUMBER, said);
            if due.is_empty() {
                assert!(
                    got.is_none(),
                    "case {case:?}: {said:?} is no number, so it must resolve to nothing, \
                     got {got:?}"
                );
                continue;
            }
            assert_eq!(
                got,
                Some(Interpretation::single(due)),
                "case {case:?}: expected {said:?} to read as {due:?}"
            );
        }
    }

    #[test]
    fn a_type_whose_values_are_the_words_normalizes_nothing() {
        // The built-in types whose values ARE what the user said, plus a custom
        // slot type's id: none of them has a reading of its own, so the words
        // stand.
        let rows = [
            "AMAZON.AlphaNumeric",
            "AMAZON.FreeFormInput",
            "AMAZON.City",
            "AMAZON.FirstName",
            "PizzaSizes",
        ];
        for slot_type_id in rows {
            assert!(
                !normalizes(slot_type_id) && interpret(slot_type_id, "3:30 pm").is_none(),
                "case {slot_type_id:?}: the words a slot of this type captures are its \
                 value, so nothing normalizes them"
            );
        }
    }

    #[test]
    fn a_reference_is_named_without_regard_to_case() {
        for spelling in ["AMAZON.Time", "amazon.time", "AMAZON.TIME"] {
            assert_eq!(
                interpret(spelling, "3:30 pm"),
                Some(Interpretation::single("15:30")),
                "case {spelling:?}: a reference to one built-in type names that type"
            );
        }
    }

    #[test]
    fn an_answer_longer_than_the_bound_is_no_value() {
        let said = "7".repeat(MAX_SAID_CHARS + 1);
        assert!(
            interpret(AMAZON_NUMBER, &said).is_none(),
            "an answer past the bound is no value of a normalizing type, got a reading"
        );
    }
}
