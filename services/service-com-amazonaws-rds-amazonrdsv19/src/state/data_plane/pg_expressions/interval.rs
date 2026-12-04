// SPDX-License-Identifier: CC0-1.0

//! The `interval` type on the PostgreSQL wire: the value a literal denotes, its text form,
//! and the instant that shifting another instant by it gives.
//!
//! PostgreSQL's `interval` "stores … a time span" in three independent fields — months, days
//! and microseconds — and the span a literal denotes is read from unit-qualified quantities
//! (`interval '1 month'`, `'1 day 02:03:04'`, `'90 minutes'`, "Interval Input"). Adding one to
//! a timestamp is CALENDAR arithmetic and not an addition of seconds: "when adding an interval
//! value to … a timestamp value, the months … are added first, and if the resulting day
//! overflows the month it is reduced to the last day of that month" — which is why
//! 2024-01-31 plus one month is 2024-02-29 and not the start of March.
//!
//! The embedded engine has neither the type nor that arithmetic, so both live here:
//!
//! * [`SHIFT_FUNCTION`] is the engine function the `+` and `-` of a timestamp and an interval
//!   become — the instant shifted by the span, computed on the calendar;
//! * [`NORMALISE_FUNCTION`] is the reading of an interval on its own, which answers the value
//!   in the text form PostgreSQL prints one in (`1 mon`);
//! * [`rewritten`] is what puts either of them in the statement's place, over the statement's
//!   own parse.
//!
//! The calendar is [`::chrono`]'s, whose month arithmetic saturates to the last day of the
//! target month exactly as PostgreSQL's does; nothing here parses a date by hand beyond
//! separating the UTC offset a timestamp's text carries, which is kept as the client's own so
//! the shifted instant is printed at the offset the unshifted one was.

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use sqlparser::ast::{BinaryOperator, Expr};

use super::super::sql_engine::{EngineError, EngineErrorKind};
use super::{call, failed, text_literal};

/// The function an instant shifted by an interval is computed by:
/// `pg_interval_shift(<instant>, <interval>, <sign>)`, where the sign is `1` for the `+` of
/// the two and `-1` for the `-`.
pub const SHIFT_FUNCTION: &str = "pg_interval_shift";

/// The function an interval READ on its own is answered by: `pg_interval(<interval>)`, which
/// is the value in the text form PostgreSQL prints one in.
pub const NORMALISE_FUNCTION: &str = "pg_interval";

/// The function the SPAN BETWEEN TWO INSTANTS is computed by:
/// `pg_instant_difference(<instant>, <instant>)`, which is what the `-` of two timestamps is.
pub const DIFFERENCE_FUNCTION: &str = "pg_instant_difference";

/// Whether `function` is one of them.
#[must_use]
pub fn is_interval_function(function: &str) -> bool {
    [SHIFT_FUNCTION, NORMALISE_FUNCTION, DIFFERENCE_FUNCTION]
        .iter()
        .any(|known| known.eq_ignore_ascii_case(function))
}

/// The PostgreSQL type the wire reports for a column one of them produced.
///
/// Shifting an instant by an interval answers an instant, which is the type the operand it
/// shifted carries; reading an interval on its own, and the span between two instants, answer
/// an `interval`.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    if function.eq_ignore_ascii_case(SHIFT_FUNCTION) {
        return Some("timestamptz");
    }
    if function.eq_ignore_ascii_case(NORMALISE_FUNCTION)
        || function.eq_ignore_ascii_case(DIFFERENCE_FUNCTION)
    {
        return Some("interval");
    }
    None
}

/// MONTHS in a year, and the conversions PostgreSQL documents for the FRACTIONAL part of a
/// field: "field values can have fractional parts … the conversion uses 30 days per month and
/// 24 hours per day" ("Interval Input").
const MONTHS_PER_YEAR: f64 = 12.0;
const DAYS_PER_MONTH: f64 = 30.0;
const MICROS_PER_DAY: f64 = 86_400_000_000.0;
const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_SECOND_F: f64 = 1_000_000.0;

/// The most MONTHS, DAYS and MICROSECONDS one interval may carry.
///
/// PostgreSQL's own `interval` holds the months and the days as 32-bit counts and the time as
/// a 64-bit microsecond count, so a span past any of the three is no value of the type at all.
/// The microsecond ceiling is held one step inside the 64-bit range, which is what makes
/// NEGATING a span this reads ([`Span::negated`]) exact: no field can hold the one value whose
/// negation that width has no room for.
const MAX_MONTHS: f64 = i32::MAX as f64;
const MAX_DAYS: f64 = i32::MAX as f64;
const MAX_MICROS: f64 = 9_000_000_000_000_000_000.0;

/// The most BYTES and the most FIELDS one interval's text may carry.
///
/// An EMULATOR bound, and the bound on the work reading one does: PostgreSQL's own date and
/// time reader takes at most 25 fields (`MAXDATEFIELDS`), and a span of every unit the type
/// has is written in a few dozen characters — so a value past either is no interval, and a
/// client's own text cannot make this read without limit.
const MAX_INTERVAL_BYTES: usize = 1_024;
const MAX_INTERVAL_FIELDS: usize = 64;

/// A span of time, in the three independent fields PostgreSQL's own `interval` carries: the
/// months are calendar months, the days are calendar days, and the microseconds are a
/// duration.
///
/// They are independent because a month is not a fixed number of days and a day is not always
/// 24 hours: adding one month to the last day of January is a different instant from adding 30
/// days to it, and PostgreSQL keeps the two apart for exactly that reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Span {
    months: i64,
    days: i64,
    micros: i64,
}

/// The units an interval's quantities are written in, each with how many of the three fields
/// one of it is.
///
/// Source: PostgreSQL's "Interval Input" unit list and the abbreviations its own date/time
/// parser accepts — `microsecond`, `millisecond`, `second`, `minute`, `hour`, `day`, `week`,
/// `month`, `year`, `decade`, `century`, `millennium`, each in the singular, the plural and
/// the short forms it lists.
const UNITS: [(&str, Field, f64); 36] = [
    ("microsecond", Field::Micros, 1.0),
    ("microseconds", Field::Micros, 1.0),
    ("usec", Field::Micros, 1.0),
    ("usecs", Field::Micros, 1.0),
    ("us", Field::Micros, 1.0),
    ("millisecond", Field::Micros, 1_000.0),
    ("milliseconds", Field::Micros, 1_000.0),
    ("msec", Field::Micros, 1_000.0),
    ("msecs", Field::Micros, 1_000.0),
    ("ms", Field::Micros, 1_000.0),
    ("second", Field::Micros, 1_000_000.0),
    ("seconds", Field::Micros, 1_000_000.0),
    ("sec", Field::Micros, 1_000_000.0),
    ("secs", Field::Micros, 1_000_000.0),
    ("s", Field::Micros, 1_000_000.0),
    ("minute", Field::Micros, 60_000_000.0),
    ("minutes", Field::Micros, 60_000_000.0),
    ("min", Field::Micros, 60_000_000.0),
    ("mins", Field::Micros, 60_000_000.0),
    ("m", Field::Micros, 60_000_000.0),
    ("hour", Field::Micros, 3_600_000_000.0),
    ("hours", Field::Micros, 3_600_000_000.0),
    ("hr", Field::Micros, 3_600_000_000.0),
    ("hrs", Field::Micros, 3_600_000_000.0),
    ("h", Field::Micros, 3_600_000_000.0),
    ("day", Field::Days, 1.0),
    ("days", Field::Days, 1.0),
    ("d", Field::Days, 1.0),
    ("week", Field::Days, 7.0),
    ("weeks", Field::Days, 7.0),
    ("w", Field::Days, 7.0),
    ("month", Field::Months, 1.0),
    ("months", Field::Months, 1.0),
    ("mon", Field::Months, 1.0),
    ("mons", Field::Months, 1.0),
    ("year", Field::Months, MONTHS_PER_YEAR),
];

/// The units whose name has no plural of its own form, kept beside [`UNITS`] so the table
/// above stays one row per spelling.
const LONG_UNITS: [(&str, Field, f64); 12] = [
    ("years", Field::Months, MONTHS_PER_YEAR),
    ("yr", Field::Months, MONTHS_PER_YEAR),
    ("yrs", Field::Months, MONTHS_PER_YEAR),
    ("y", Field::Months, MONTHS_PER_YEAR),
    ("decade", Field::Months, 10.0 * MONTHS_PER_YEAR),
    ("decades", Field::Months, 10.0 * MONTHS_PER_YEAR),
    ("century", Field::Months, 100.0 * MONTHS_PER_YEAR),
    ("centuries", Field::Months, 100.0 * MONTHS_PER_YEAR),
    ("millennium", Field::Months, 1_000.0 * MONTHS_PER_YEAR),
    ("millennia", Field::Months, 1_000.0 * MONTHS_PER_YEAR),
    ("mil", Field::Months, 1_000.0 * MONTHS_PER_YEAR),
    ("mils", Field::Months, 1_000.0 * MONTHS_PER_YEAR),
];

/// WHICH of an interval's three fields a unit counts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Months,
    Days,
    Micros,
}

impl Span {
    /// The span `written` denotes, or `None` for text that is no interval at all.
    ///
    /// The forms read are the input styles PostgreSQL documents for the type ("Interval
    /// Input"):
    ///
    /// * the UNIT style — a sequence of quantities each followed by its unit, a
    ///   `HH:MM:SS[.fraction]` time of its own, a leading sign over the whole span, and the
    ///   trailing `ago` that negates it;
    /// * the SQL standard style — `'1-2'` for a year and two months, and a bare day count
    ///   before a time of day (`'3 04:05:06'`);
    /// * the ISO 8601 style — `'P1Y2M3DT4H5M6S'`, whose designators name the field each
    ///   quantity counts in.
    ///
    /// The reading is ONE PASS over the words of a bounded text, allocates nothing per word
    /// and recurses nowhere: text longer than [`MAX_INTERVAL_BYTES`], or carrying more fields
    /// than [`MAX_INTERVAL_FIELDS`], is no interval this reads — so a client's own value
    /// cannot drive the work this does.
    fn read(written: &str) -> Option<Self> {
        if written.len() > MAX_INTERVAL_BYTES
            || written.split_whitespace().count() > MAX_INTERVAL_FIELDS
        {
            return None;
        }
        if let Some(span) = iso_8601_span(written) {
            return Some(span);
        }
        let mut months = 0.0f64;
        let mut days = 0.0f64;
        let mut micros = 0.0f64;
        let mut quantity: Option<f64> = None;
        let mut sign = 1.0f64;
        let mut read_anything = false;
        for word in written.split_whitespace() {
            // A leading `-` or `+` of its own applies to everything after it, which is how
            // PostgreSQL reads `'- 1 day'`.
            if word == "-" {
                sign = -1.0;
                continue;
            }
            if word == "+" {
                continue;
            }
            if word.eq_ignore_ascii_case("ago") {
                // "the `ago` … negates all the fields".
                months = -months;
                days = -days;
                micros = -micros;
                if let Some(pending) = quantity.take() {
                    // A quantity with no unit is SECONDS, and it is negated with the rest.
                    micros -= pending * MICROS_PER_SECOND_F;
                    read_anything = true;
                }
                continue;
            }
            // The SQL standard's year-month field, `'<years>-<months>'`, which is one word
            // carrying two quantities.
            if let Some(year_month) = year_month(word) {
                months += year_month;
                read_anything = true;
                continue;
            }
            if let Some(time) = time_of_day(word) {
                // A bare quantity before a time of day is the SQL standard's DAY field
                // (`'3 04:05:06'`), and not the unit-less seconds a bare quantity is on its
                // own.
                if let Some(pending) = quantity.take() {
                    days += pending;
                }
                micros += time;
                read_anything = true;
                continue;
            }
            if let Ok(number) = word.parse::<f64>() {
                // A quantity whose unit is still to come; a quantity directly after another
                // one is the previous one's own unit-less reading (seconds).
                if let Some(pending) = quantity.replace(number) {
                    micros += pending * MICROS_PER_SECOND_F;
                    read_anything = true;
                }
                continue;
            }
            // A unit, with the quantity before it — or the quantity written joined to it
            // (`1month`), which PostgreSQL also reads.
            let (number, unit) = match quantity.take() {
                Some(number) => (number, word.to_string()),
                None => split_joined(word)?,
            };
            let (field, per_unit) = unit_of(&unit)?;
            match field {
                Field::Months => months += number * per_unit,
                Field::Days => days += number * per_unit,
                Field::Micros => micros += number * per_unit,
            }
            read_anything = true;
        }
        if let Some(seconds) = quantity {
            // A trailing quantity with no unit at all is seconds, which is what `interval
            // '90'` denotes.
            micros += seconds * MICROS_PER_SECOND_F;
            read_anything = true;
        }
        if !read_anything {
            return None;
        }
        Self::of(sign * months, sign * days, sign * micros)
    }

    /// The span those three (possibly fractional) field values make up, or `None` for one past
    /// what the type holds.
    ///
    /// The FRACTIONAL part of a field spills into the next one down, at the fixed conversions
    /// PostgreSQL documents for it: a fraction of a month is 30 days and a fraction of a day
    /// is 24 hours.
    fn of(months: f64, days: f64, micros: f64) -> Option<Self> {
        if !months.is_finite() || !days.is_finite() || !micros.is_finite() {
            return None;
        }
        if months.abs() > MAX_MONTHS || days.abs() > MAX_DAYS || micros.abs() > MAX_MICROS {
            return None;
        }
        let whole_months = months.trunc();
        let days = days + (months - whole_months) * DAYS_PER_MONTH;
        let whole_days = days.trunc();
        let micros = micros + (days - whole_days) * MICROS_PER_DAY;
        if micros.abs() > MAX_MICROS {
            return None;
        }
        Some(Self {
            months: whole_months as i64,
            days: whole_days as i64,
            micros: micros.round() as i64,
        })
    }

    /// The span with every field negated, which is what subtracting it adds.
    ///
    /// Exact for every span [`Span::of`] builds: each field is held inside its own width
    /// ([`MAX_MICROS`]), so none of them carries the one value whose negation that width has no
    /// room for.
    fn negated(self) -> Self {
        Self {
            months: self.months.saturating_neg(),
            days: self.days.saturating_neg(),
            micros: self.micros.saturating_neg(),
        }
    }

    /// The two spans added field by field, which is what adding one interval to another is;
    /// `None` for a sum past what the type holds.
    fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            months: self.months.checked_add(other.months)?,
            days: self.days.checked_add(other.days)?,
            micros: self.micros.checked_add(other.micros)?,
        })
    }

    /// The span in the text form PostgreSQL prints an `interval` in under its own
    /// `IntervalStyle`: the years and months, the days, and the time of day, each written only
    /// where it carries something — `1 mon`, `1 day 02:03:04`, `-1 year -2 mons` — and
    /// `00:00:00` for a span of no time at all.
    fn written(self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let years = self.months / 12;
        let months = self.months % 12;
        if years != 0 {
            parts.push(format!("{years} {}", plural("year", years)));
        }
        if months != 0 {
            parts.push(format!("{months} {}", plural("mon", months)));
        }
        if self.days != 0 {
            parts.push(format!("{} {}", self.days, plural("day", self.days)));
        }
        if self.micros != 0 || parts.is_empty() {
            parts.push(clock_text(self.micros));
        }
        parts.join(" ")
    }
}

/// `unit` with the plural `s` an interval's own output form writes for a count other than
/// exactly one — which is what PostgreSQL prints for a negative count too (`-1 mons`).
fn plural(unit: &str, count: i64) -> String {
    match count == 1 {
        true => unit.to_string(),
        false => format!("{unit}s"),
    }
}

/// The time of day `micros` makes up, as the `[-]HH:MM:SS[.fraction]` an interval's text form
/// writes: the hours are not wrapped at 24, because an interval's time field is a duration and
/// not a clock reading.
fn clock_text(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let micros = micros.unsigned_abs();
    let seconds = micros / MICROS_PER_SECOND.unsigned_abs();
    let fraction = micros % MICROS_PER_SECOND.unsigned_abs();
    let rendered = format!(
        "{sign}{:02}:{:02}:{:02}",
        seconds / 3_600,
        (seconds / 60) % 60,
        seconds % 60
    );
    if fraction == 0 {
        return rendered;
    }
    format!("{rendered}.{}", format!("{fraction:06}").trim_end_matches('0'))
}

/// The MONTHS the SQL standard's year-month field `word` names — `'1-2'` is one year and two
/// months, and the sign of the years carries to the months — or `None` where `word` is not
/// one.
///
/// Both fields are WHOLE counts: the standard's year-month literal carries no fraction, so a
/// value that spells one is no field of this form.
fn year_month(word: &str) -> Option<f64> {
    let (sign, rest) = match word.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, word.strip_prefix('+').unwrap_or(word)),
    };
    let (years, months) = rest.split_once('-')?;
    if !years.bytes().all(|byte| byte.is_ascii_digit())
        || !months.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let years: f64 = years.parse::<u32>().ok()?.into();
    let months: f64 = months.parse::<u32>().ok()?.into();
    Some(sign * (years * MONTHS_PER_YEAR + months))
}

/// The span an ISO 8601 duration names (`P1Y2M3DT4H5M6S`), or `None` where `written` is not
/// one.
///
/// The designators are the standard's own, and `M` means MONTHS before the `T` and MINUTES
/// after it — which is the whole reason the `T` is there.
fn iso_8601_span(written: &str) -> Option<Span> {
    let body = written.trim();
    let (sign, body) = match body.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, body.strip_prefix('+').unwrap_or(body)),
    };
    let body = body.strip_prefix(['P', 'p'])?;
    let (date, time) = match body.split_once(['T', 't']) {
        Some((date, time)) => (date, Some(time)),
        None => (body, None),
    };
    let mut months = 0.0f64;
    let mut days = 0.0f64;
    let mut micros = 0.0f64;
    let mut read_anything = false;
    for (part, after_the_t) in [(date, false)]
        .into_iter()
        .chain(time.map(|time| (time, true)))
    {
        let mut quantity = String::new();
        for character in part.chars() {
            if character.is_ascii_digit() || character == '.' || character == ',' {
                quantity.push(if character == ',' { '.' } else { character });
                continue;
            }
            let number: f64 = quantity.parse().ok()?;
            quantity.clear();
            match (character.to_ascii_uppercase(), after_the_t) {
                ('Y', false) => months += number * MONTHS_PER_YEAR,
                ('M', false) => months += number,
                ('W', false) => days += number * 7.0,
                ('D', false) => days += number,
                ('H', true) => micros += number * 3_600_000_000.0,
                ('M', true) => micros += number * 60_000_000.0,
                ('S', true) => micros += number * MICROS_PER_SECOND_F,
                _ => return None,
            }
            read_anything = true;
        }
        if !quantity.is_empty() {
            // A quantity with no designator after it: the duration is not one of the
            // standard's.
            return None;
        }
    }
    if !read_anything {
        return None;
    }
    Span::of(sign * months, sign * days, sign * micros)
}

/// The microseconds the `HH:MM[:SS[.fraction]]` time `word` denotes, or `None` where it is not
/// one.
fn time_of_day(word: &str) -> Option<f64> {
    let (sign, rest) = match word.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, word.strip_prefix('+').unwrap_or(word)),
    };
    let mut fields = rest.split(':');
    let hours: f64 = fields.next()?.parse().ok()?;
    let minutes: f64 = fields.next()?.parse().ok()?;
    let seconds: f64 = match fields.next() {
        Some(written) => written.parse().ok()?,
        None => 0.0,
    };
    if fields.next().is_some() {
        return None;
    }
    Some(sign * (hours * 3_600.0 + minutes * 60.0 + seconds) * 1_000_000.0)
}

/// A quantity written joined to its unit (`1month`), split into the two.
fn split_joined(word: &str) -> Option<(f64, String)> {
    let at = word
        .char_indices()
        .find(|(_, character)| character.is_alphabetic())
        .map(|(at, _)| at)?;
    let (number, unit) = word.split_at(at);
    Some((number.parse().ok()?, unit.to_string()))
}

/// Which field `unit` counts in and how many of that field one of it is; `None` for a word
/// that is no unit of an interval.
fn unit_of(unit: &str) -> Option<(Field, f64)> {
    let lowered = unit.trim_end_matches(',').to_ascii_lowercase();
    UNITS
        .iter()
        .chain(LONG_UNITS.iter())
        .find(|(named, _, _)| *named == lowered)
        .map(|(_, field, per_unit)| (*field, *per_unit))
}

/// The statement's own expression for the interval form `expr` is, or `None` where `expr` is
/// not one.
///
/// Three forms, which are the ones PostgreSQL's grammar puts an interval in:
///
/// * `<instant> + <interval>` and `<interval> + <instant>`, the shift forward;
/// * `<instant> - <interval>`, the shift back;
/// * `<instant> - <instant>`, the span between the two;
/// * `<interval> + <interval>` and `<interval> - <interval>`, which are a span of their own;
/// * an interval on its own, which is the value it denotes.
///
/// `<interval> - <instant>` is not a form of PostgreSQL's at all, so it is left for the engine
/// to answer as the expression it is.
///
/// The pass reaches an expression's PARTS before the expression itself, so by the time an
/// operator is reached its interval operand is already the READING of that interval
/// ([`NORMALISE_FUNCTION`]) — which is why an operand is read as either
/// ([`literal_span`]), and why the shift replaces the whole operator rather than nesting
/// inside it.
#[must_use]
pub(super) fn rewritten(expr: &Expr) -> Option<Expr> {
    match expr {
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Plus,
            right,
        } => match (literal_span(left), literal_span(right)) {
            // An interval added to an interval is a span of its own, which this server has no
            // value for: left for the engine, as a statement naming a form it does not serve.
            // An interval added to an interval is a span of its own, which is what
            // PostgreSQL answers for the pair.
            (Some(first), Some(second)) => {
                call(NORMALISE_FUNCTION, &[text_literal(&first.plus(second)?.written())])
            }
            (None, Some(span)) => shift(left, &span),
            (Some(span), None) => shift(right, &span),
            (None, None) => None,
        },
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Minus,
            right,
        } => match (literal_span(left), literal_span(right)) {
            (Some(first), Some(second)) => call(
                NORMALISE_FUNCTION,
                &[text_literal(&first.plus(second.negated())?.written())],
            ),
            (None, Some(span)) => shift(left, &span.negated()),
            // An instant taken from an instant is the SPAN between them, which is what the
            // `-` of two timestamps answers.
            (None, None) if is_instant_valued(left) || is_instant_valued(right) => call(
                DIFFERENCE_FUNCTION,
                &[left.to_string(), right.to_string()],
            ),
            // An instant taken FROM an interval is no form of PostgreSQL's: it is left as the
            // expression the client wrote, for the engine to answer.
            (Some(_), None) | (None, None) => None,
        },
        Expr::Interval(_) => {
            let span = literal_span(expr)?;
            call(NORMALISE_FUNCTION, &[text_literal(&span.written())])
        }
        _ => None,
    }
}

/// Whether `expr` is an expression whose VALUE is an instant, which is what makes the `-` of
/// two of them the span between them rather than an arithmetic subtraction.
///
/// The type a statement gives an expression, read where the statement states it: a CAST to one
/// of the date and time types, and a call of a function whose own return type is one of them —
/// this server's clock functions ([`super::super::engine_time`]) and the shift above. An
/// expression whose type the statement does not state (a column reference, a literal) is not
/// one: nothing here reads the database's own declarations.
fn is_instant_valued(expr: &Expr) -> bool {
    use sqlparser::ast::DataType;
    match expr {
        Expr::Nested(inner) => is_instant_valued(inner),
        Expr::Cast { data_type, .. } => matches!(
            data_type,
            DataType::Timestamp(..) | DataType::Datetime(..) | DataType::Date
        ),
        Expr::Function(function) => {
            let named = function.name.to_string();
            if named.eq_ignore_ascii_case(SHIFT_FUNCTION) {
                return true;
            }
            // ... and the reading of a cast to `timestamptz` this pass puts in such a cast's
            // place ([`super::timestamptz`]), whose value is the instant that cast named.
            if super::timestamptz::is_timestamptz_function(&named) {
                return true;
            }
            matches!(
                super::super::engine_time::function_result_type(&named),
                Some("timestamptz" | "timestamp" | "date")
            )
        }
        _ => false,
    }
}

/// `instant` shifted by `span`, as the call the engine computes it with.
fn shift(instant: &Expr, span: &Span) -> Option<Expr> {
    call(
        SHIFT_FUNCTION,
        &[
            instant.to_string(),
            text_literal(&span.written()),
            // The span carries its own sign, so the shift is always forward from here.
            "1".to_string(),
        ],
    )
}

/// The span the interval operand `expr` carries, or `None` where `expr` is not one.
///
/// Either form it takes at this point: the literal the client wrote, or the reading of that
/// literal this pass has already put in its place ([`rewritten`]). An interval over an
/// expression, or one written with a range of fields (`'1 2' DAY TO HOUR`), is left exactly as
/// the client wrote it.
fn literal_span(expr: &Expr) -> Option<Span> {
    let Expr::Interval(interval) = expr else {
        return normalised_span(expr);
    };
    if interval.last_field.is_some() {
        return None;
    }
    let written = literal_text(&interval.value)?;
    // The field a literal names OUTSIDE its quotes (`INTERVAL '1' MONTH`) is the unit of the
    // quantity inside them, which is the same span written the other way round.
    let written = match &interval.leading_field {
        Some(field) => format!("{written} {field}"),
        None => written,
    };
    Span::read(&written)
}

/// The span a READING of an interval carries — `pg_interval('<span>')`, which is what this
/// pass puts an interval literal's place — and `None` for every other expression.
fn normalised_span(expr: &Expr) -> Option<Span> {
    use sqlparser::ast::{FunctionArg, FunctionArgExpr, FunctionArguments};
    let Expr::Function(function) = expr else {
        return None;
    };
    if !function
        .name
        .to_string()
        .eq_ignore_ascii_case(NORMALISE_FUNCTION)
    {
        return None;
    }
    let FunctionArguments::List(arguments) = &function.args else {
        return None;
    };
    let [FunctionArg::Unnamed(FunctionArgExpr::Expr(value))] = arguments.args.as_slice() else {
        return None;
    };
    Span::read(&literal_text(value)?)
}

/// The text a single-quoted literal carries, or `None` where `expr` is not one.
fn literal_text(expr: &Expr) -> Option<String> {
    let rendered = expr.to_string();
    let inner = rendered
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))?;
    Some(inner.replace("''", "'"))
}

/// Register both functions on `conn`.
pub fn register_interval_functions(conn: &Connection) -> Result<(), EngineError> {
    scalar(conn, SHIFT_FUNCTION, 3, |context| {
        let instant = match context.get_raw(0) {
            ValueRef::Null => return Ok(None),
            other => text_of(other),
        };
        let written = match context.get_raw(1) {
            ValueRef::Null => return Ok(None),
            other => text_of(other),
        };
        let Some(span) = Span::read(&written) else {
            return Err(failed(format!(
                "invalid input syntax for type interval: \"{written}\""
            )));
        };
        let span = match context.get::<i64>(2).unwrap_or(1) < 0 {
            true => span.negated(),
            false => span,
        };
        shifted(&instant, span).map(Some)
    })?;
    scalar(conn, NORMALISE_FUNCTION, 1, |context| {
        let written = match context.get_raw(0) {
            ValueRef::Null => return Ok(None),
            other => text_of(other),
        };
        match Span::read(&written) {
            Some(span) => Ok(Some(span.written())),
            None => Err(failed(format!(
                "invalid input syntax for type interval: \"{written}\""
            ))),
        }
    })?;
    scalar(conn, DIFFERENCE_FUNCTION, 2, |context| {
        let (later, earlier) = (context.get_raw(0), context.get_raw(1));
        if matches!(later, ValueRef::Null) || matches!(earlier, ValueRef::Null) {
            return Ok(None);
        }
        difference(&text_of(later), &text_of(earlier)).map(Some)
    })
}

/// The span between the instants `later` and `earlier`, as the text form an interval carries.
///
/// The two are compared as the INSTANTS they are, so the offset each one's text states is what
/// its calendar value is read against: the difference of two instants is the time between
/// them, whichever offset each was written at. The span carries no months — the result of
/// subtracting two timestamps is days and time, because a month is not a fixed number of days
/// — and its hours are justified into days, which is the form PostgreSQL prints it in.
fn difference(later: &str, earlier: &str) -> rusqlite::Result<String> {
    let micros = |written: &str| -> rusqlite::Result<i64> {
        let Some((at, offset)) = read_instant(written) else {
            return Err(failed(format!(
                "invalid input syntax for type timestamp with time zone: \"{written}\""
            )));
        };
        let offset = i64::from(::service_common::sql_dialect_time::zone_offset_seconds(
            &offset,
            0.0,
        ));
        at.and_utc()
            .timestamp_micros()
            .checked_sub(offset.saturating_mul(MICROS_PER_SECOND))
            .ok_or_else(|| failed(format!("timestamp out of range: \"{written}\"")))
    };
    let between = micros(later)?
        .checked_sub(micros(earlier)?)
        .ok_or_else(|| failed("interval out of range".to_string()))?;
    let days = between / (MICROS_PER_SECOND * 86_400);
    Ok(Span {
        months: 0,
        days,
        micros: between - days * MICROS_PER_SECOND * 86_400,
    }
    .written())
}

/// Define one function of this module on `conn`.
fn scalar<F>(conn: &Connection, name: &str, arguments: i32, body: F) -> Result<(), EngineError>
where
    F: Fn(&Context<'_>) -> rusqlite::Result<Option<String>> + Send + 'static,
{
    conn.create_scalar_function(
        name,
        arguments,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        body,
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// One value as the text it carries.
fn text_of(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).trim().to_string()
        }
    }
}

/// The instant `written` names, shifted by `span`, in the text form it was written in.
///
/// The fields are applied in PostgreSQL's own order — the months first, then the days, then
/// the time — which is what makes the arithmetic associative with the calendar: the month step
/// saturates to the last day of the target month before any day is added.
fn shifted(written: &str, span: Span) -> rusqlite::Result<String> {
    let Some((at, offset)) = read_instant(written) else {
        return Err(failed(format!(
            "invalid input syntax for type timestamp with time zone: \"{written}\""
        )));
    };
    let out_of_range = || {
        failed(format!(
            "timestamp out of range: \"{written}\" shifted by \"{}\"",
            span.written()
        ))
    };
    let months = u32::try_from(span.months.unsigned_abs()).map_err(|_| out_of_range())?;
    let shifted = match span.months < 0 {
        true => at.checked_sub_months(::chrono::Months::new(months)),
        false => at.checked_add_months(::chrono::Months::new(months)),
    }
    .ok_or_else(out_of_range)?;
    let shifted = shifted
        .checked_add_signed(::chrono::TimeDelta::try_days(span.days).ok_or_else(out_of_range)?)
        .and_then(|at| {
            at.checked_add_signed(::chrono::TimeDelta::microseconds(span.micros))
        })
        .ok_or_else(out_of_range)?;
    Ok(format!("{}{offset}", instant_text(&shifted)))
}

/// The calendar value `written` names and the UTC offset its text carried, or `None` where it
/// is no timestamp at all.
///
/// The offset is kept as the CLIENT's own text rather than resolved: the shifted instant is
/// printed at the offset the unshifted one was, which is the offset this server renders a
/// `timestamp with time zone` at.
fn read_instant(written: &str) -> Option<(::chrono::NaiveDateTime, String)> {
    let written = written.trim();
    let (local, offset) = split_offset(written);
    const FORMS: [&str; 6] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ];
    for form in FORMS {
        if let Ok(at) = ::chrono::NaiveDateTime::parse_from_str(local, form) {
            return Some((at, offset.to_string()));
        }
    }
    // A DATE on its own is midnight of that day, which is what PostgreSQL reads one as.
    let day = ::chrono::NaiveDate::parse_from_str(local, "%Y-%m-%d").ok()?;
    Some((day.and_time(::chrono::NaiveTime::MIN), offset.to_string()))
}

/// [`read_instant`] for the modules beside this one: the calendar value `written` names and the
/// UTC offset its text carried, so the one reading of a timestamp's text in this server is
/// shared by every form that reads one ([`super::extract`], [`super::timestamptz`]).
#[must_use]
pub(super) fn instant_fields(written: &str) -> Option<(::chrono::NaiveDateTime, String)> {
    read_instant(written)
}

/// The three fields of the span `written` denotes — `(months, days, microseconds)` — or `None`
/// for text that is no interval, for the modules beside this one; see [`Span::read`].
#[must_use]
pub(super) fn span_fields(written: &str) -> Option<(i64, i64, i64)> {
    let span = Span::read(written)?;
    Some((span.months, span.days, span.micros))
}

/// [`instant_text`] for the modules beside this one, so a timestamp this server renders is
/// written in one form wherever it is rendered.
#[must_use]
pub(super) fn instant_text_of(at: &::chrono::NaiveDateTime) -> String {
    instant_text(at)
}

/// The local part of a timestamp's text and the UTC offset after it (`+00`, `-03:30`, `Z`, or
/// nothing at all).
///
/// The offset is looked for after the DATE, so the `-` separating a date's own fields is never
/// read as one.
fn split_offset(written: &str) -> (&str, &str) {
    let time_at = written.find([' ', 'T']);
    if let Some(local) = written.strip_suffix('Z') {
        return (local, "+00");
    }
    let Some(time_at) = time_at else {
        return (written, "");
    };
    match written
        .get(time_at..)
        .and_then(|time| time.find(['+', '-']))
        .map(|at| at + time_at)
    {
        Some(at) => (
            written.get(..at).unwrap_or(written),
            written.get(at..).unwrap_or_default(),
        ),
        None => (written, ""),
    }
}

/// A calendar value in the text form PostgreSQL prints a timestamp in: the date and time
/// separated by a space, with the fractional seconds it carries and no trailing zeros.
fn instant_text(at: &::chrono::NaiveDateTime) -> String {
    let micros = at.and_utc().timestamp_subsec_micros();
    let rendered = at.format("%Y-%m-%d %H:%M:%S").to_string();
    if micros == 0 {
        return rendered;
    }
    format!(
        "{rendered}.{}",
        format!("{micros:06}").trim_end_matches('0')
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the table below: the case, the literal the client wrote, the three fields
    /// the span it denotes carries (or none, for text that is no interval), and the text form
    /// PostgreSQL prints that span in.
    type LiteralRow<'a> = (&'a str, &'a str, Option<(i64, i64, i64)>, &'a str);

    /// RULE: an interval literal denotes a span in the three fields the type carries, read
    /// from the quantities and units its text names — and its text form is the one PostgreSQL
    /// prints that span in.
    ///
    /// The rows span what the input syntax generalises over: the unit (each field of the type,
    /// and the units that are a multiple of one), the spelling (singular, plural, abbreviated,
    /// joined to its quantity), several quantities in one literal, a time of day, a fraction
    /// of a unit, a negative span, the `ago` form, and a quantity with no unit at all.
    #[test]
    fn an_interval_literal_denotes_the_span_its_units_name() {
        let rows: &[LiteralRow<'_>] = &[
            ("one month", "1 month", Some((1, 0, 0)), "1 mon"),
            ("several months", "2 months", Some((2, 0, 0)), "2 mons"),
            ("the abbreviated month", "3 mons", Some((3, 0, 0)), "3 mons"),
            ("a year", "1 year", Some((12, 0, 0)), "1 year"),
            (
                "years and months together",
                "1 year 2 months",
                Some((14, 0, 0)),
                "1 year 2 mons",
            ),
            ("a day", "1 day", Some((0, 1, 0)), "1 day"),
            ("weeks", "2 weeks", Some((0, 14, 0)), "14 days"),
            ("hours", "3 hours", Some((0, 0, 10_800_000_000)), "03:00:00"),
            ("minutes past an hour", "90 minutes", Some((0, 0, 5_400_000_000)), "01:30:00"),
            (
                "a time of day of its own",
                "1 day 02:03:04",
                Some((0, 1, 7_384_000_000)),
                "1 day 02:03:04",
            ),
            (
                "a fraction of a second",
                "1.5 seconds",
                Some((0, 0, 1_500_000)),
                "00:00:01.5",
            ),
            (
                // "the conversion uses 30 days per month": half a month is fifteen days.
                "a fraction of a month",
                "1.5 months",
                Some((1, 15, 0)),
                "1 mon 15 days",
            ),
            (
                "a millennium, the widest unit the type counts in",
                "1 millennium",
                Some((12_000, 0, 0)),
                "1000 years",
            ),
            ("a negative span", "-1 month", Some((-1, 0, 0)), "-1 mons"),
            ("a sign of its own", "- 2 days", Some((0, -2, 0)), "-2 days"),
            ("the ago form", "1 month ago", Some((-1, 0, 0)), "-1 mons"),
            (
                "a quantity joined to its unit",
                "1month",
                Some((1, 0, 0)),
                "1 mon",
            ),
            (
                "a quantity with no unit, which is seconds",
                "90",
                Some((0, 0, 90_000_000)),
                "00:01:30",
            ),
            (
                "the SQL standard year-month field",
                "1-2",
                Some((14, 0, 0)),
                "1 year 2 mons",
            ),
            (
                "the SQL standard day count before a time of day",
                "3 04:05:06",
                Some((0, 3, 14_706_000_000)),
                "3 days 04:05:06",
            ),
            (
                "an ISO 8601 duration",
                "P1Y2M3DT4H5M6S",
                Some((14, 3, 14_706_000_000)),
                "1 year 2 mons 3 days 04:05:06",
            ),
            (
                "an ISO 8601 duration in weeks",
                "P2W",
                Some((0, 14, 0)),
                "14 days",
            ),
            (
                "a negative ISO 8601 duration",
                "-P1M",
                Some((-1, 0, 0)),
                "-1 mons",
            ),
            ("a span of nothing", "0 days", Some((0, 0, 0)), "00:00:00"),
            // Text that is no interval at all.
            ("an empty literal", "", None, ""),
            ("a unit nothing counts in", "1 fortnight", None, ""),
            // Malformed, truncated and oversized text: no interval either, and read without
            // the text deciding how much work this does.
            ("a quantity with no unit and a unit with no quantity", "1 2 month day", None, ""),
            ("a truncated ISO 8601 duration", "P1Y2", None, ""),
            ("a designator the standard does not have", "P1Q", None, ""),
            ("a time of day with too many fields", "01:02:03:04", None, ""),
            ("a year-month field that is no number", "a-b", None, ""),
            ("a fractional year-month field", "1.5-2", None, ""),
            ("a word that is no field at all", "???", None, ""),
            // A span past what the type's own fields hold, each at its own width: no interval,
            // and in particular none whose negation the field has no room for.
            ("microseconds past the time field", "-9223372036854775808 us", None, ""),
            ("months past the month field", "3000000000 months", None, ""),
            ("days past the day field", "3000000000 days", None, ""),
        ];
        for (case, written, expected, printed) in rows {
            let span = Span::read(written);
            let fields = span.map(|span| (span.months, span.days, span.micros));
            assert_eq!(
                fields, *expected,
                "case {case:?}: expected the fields {expected:?}, got {fields:?}"
            );
            if let Some(span) = span {
                let text = span.written();
                assert_eq!(
                    text, *printed,
                    "case {case:?}: expected the text form {printed:?}, got {text:?}"
                );
            }
        }
        // And text past the bound this reads one under, which is no interval whatever it
        // spells: the work reading a value does is bounded by the reader and not by the text.
        for (case, written) in [
            (
                "more fields than the reader takes",
                "1 day ".repeat(MAX_INTERVAL_FIELDS),
            ),
            (
                "text longer than the reader takes",
                format!("{} day", "1".repeat(MAX_INTERVAL_BYTES)),
            ),
        ] {
            let span = Span::read(&written);
            assert_eq!(
                span, None,
                "case {case:?}: text past the bound is no interval, got {span:?}"
            );
        }
    }

    /// RULE: shifting an instant by an interval is CALENDAR arithmetic — the months are added
    /// first and a day that overflows the target month is reduced to that month's last day —
    /// and the shifted instant is printed in the form, and at the offset, the one it shifted
    /// was.
    ///
    /// The rows span what the rule generalises over: the direction, which field the span
    /// carries, the month overflow (into a shorter month, into a leap February, out of a leap
    /// February), the end of a year, the form the instant was written in (with an offset,
    /// without one, a date alone, the ISO separator) and a fractional second.
    #[test]
    fn an_instant_shifted_by_an_interval_is_the_calendars_own_answer() {
        let rows: &[(&str, &str, &str, i64, &str)] = &[
            (
                "a month onto the last day of January of a leap year",
                "2024-01-31 00:00:00+00",
                "1 mon",
                1,
                "2024-02-29 00:00:00+00",
            ),
            (
                "a month onto the last day of January of a common year",
                "2023-01-31 00:00:00+00",
                "1 mon",
                1,
                "2023-02-28 00:00:00+00",
            ),
            (
                "a month off the last day of March",
                "2024-03-31 00:00:00+00",
                "1 mon",
                -1,
                "2024-02-29 00:00:00+00",
            ),
            (
                "a year off a leap day",
                "2024-02-29 12:00:00+00",
                "1 year",
                -1,
                "2023-02-28 12:00:00+00",
            ),
            (
                "a month across the end of a year",
                "2024-12-15 08:30:00+00",
                "1 mon",
                1,
                "2025-01-15 08:30:00+00",
            ),
            (
                "days and a time together",
                "2024-01-31 23:00:00+00",
                "1 day 02:30:00",
                1,
                "2024-02-02 01:30:00+00",
            ),
            (
                "an instant with no offset at all",
                "2024-01-31 00:00:00",
                "1 mon",
                1,
                "2024-02-29 00:00:00",
            ),
            (
                "an instant at another offset, which is kept",
                "2024-01-31 00:00:00-03:30",
                "1 mon",
                1,
                "2024-02-29 00:00:00-03:30",
            ),
            (
                "a date on its own, which is midnight",
                "2024-01-31",
                "1 mon",
                1,
                "2024-02-29 00:00:00",
            ),
            (
                "the ISO separator",
                "2024-01-31T06:00:00Z",
                "1 mon",
                1,
                "2024-02-29 06:00:00+00",
            ),
            (
                "a fractional second, which is kept",
                "2024-01-31 00:00:00.5+00",
                "1 mon",
                1,
                "2024-02-29 00:00:00.5+00",
            ),
            (
                "microseconds added across a second",
                "2024-01-31 00:00:00+00",
                "1500 ms",
                1,
                "2024-01-31 00:00:01.5+00",
            ),
        ];
        for (case, instant, written, sign, expected) in rows {
            let span = Span::read(written)
                .unwrap_or_else(|| panic!("case {case:?}: {written:?} must be an interval"));
            let span = match *sign < 0 {
                true => span.negated(),
                false => span,
            };
            let answered = shifted(instant, span)
                .unwrap_or_else(|error| panic!("case {case:?}: must answer, got {error}"));
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: a value that is no timestamp, and an interval that is no span, are refused rather
    /// than answered with something else.
    #[test]
    fn a_value_that_is_no_instant_or_no_interval_is_refused() {
        for (case, instant) in [
            ("a word", "not-a-timestamp"),
            ("a number", "17"),
            ("an empty value", ""),
        ] {
            let error = shifted(instant, Span { months: 1, days: 0, micros: 0 })
                .expect_err(&format!("case {case:?}: must be refused"));
            let message = error.to_string();
            assert!(
                message.contains("invalid input syntax for type timestamp with time zone"),
                "case {case:?}: expected PostgreSQL's own sentence, got {message:?}"
            );
        }
    }

    /// RULE: the span between two instants is the TIME between them, whichever offset each was
    /// written at, and it carries days and time rather than months — the form PostgreSQL
    /// prints the difference of two timestamps in.
    ///
    /// The rows span what the rule generalises over: the sign, a difference of hours alone, one
    /// of whole days, one of days and hours, a difference across offsets, a fraction of a
    /// second, and two equal instants.
    #[test]
    fn the_span_between_two_instants_is_the_time_between_them() {
        let rows: &[(&str, &str, &str, &str)] = &[
            (
                "a day and six hours later",
                "2024-01-02 06:00:00+00",
                "2024-01-01 00:00:00+00",
                "1 day 06:00:00",
            ),
            (
                "the same pair the other way round",
                "2024-01-01 00:00:00+00",
                "2024-01-02 06:00:00+00",
                "-1 days -06:00:00",
            ),
            (
                "hours alone",
                "2024-01-01 09:30:00+00",
                "2024-01-01 06:00:00+00",
                "03:30:00",
            ),
            (
                "whole days",
                "2024-03-01 00:00:00+00",
                "2024-02-01 00:00:00+00",
                "29 days",
            ),
            (
                // The offset each instant states is what its calendar value is read against.
                "two instants written at different offsets",
                "2024-01-01 06:00:00+00",
                "2024-01-01 00:00:00-03:30",
                "02:30:00",
            ),
            (
                "a fraction of a second",
                "2024-01-01 00:00:01.5+00",
                "2024-01-01 00:00:00+00",
                "00:00:01.5",
            ),
            (
                "two equal instants",
                "2024-01-01 00:00:00+00",
                "2024-01-01 00:00:00+00",
                "00:00:00",
            ),
        ];
        for (case, later, earlier, expected) in rows {
            let answered = difference(later, earlier)
                .unwrap_or_else(|error| panic!("case {case:?}: must answer, got {error}"));
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
        let error = difference("2024-01-01 00:00:00+00", "not-a-timestamp")
            .expect_err("a value that is no instant must be refused");
        assert!(
            error
                .to_string()
                .contains("invalid input syntax for type timestamp with time zone"),
            "a value that is no instant carries PostgreSQL's own sentence, got {error}"
        );
    }

    /// RULE: the interval forms of the grammar are rewritten into the calls the engine
    /// computes them with, and a form PostgreSQL does not define is left for the engine.
    #[test]
    fn the_interval_forms_become_the_calls_the_engine_computes() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "an interval added to an instant",
                "SELECT '2024-01-31 00:00:00+00'::timestamptz + interval '1 month'",
                Some(
                    "SELECT pg_interval_shift(pg_timestamptz('2024-01-31 00:00:00+00'), \
                     '1 mon', 1)",
                ),
            ),
            (
                "an instant taken from an instant, which is the span between them",
                "SELECT '2024-01-02 06:00:00+00'::timestamptz - '2024-01-01'::timestamptz",
                Some(
                    "SELECT pg_instant_difference(pg_timestamptz('2024-01-02 06:00:00+00'), \
                     pg_timestamptz('2024-01-01'))",
                ),
            ),
            (
                "an instant taken from the reading of a clock function",
                "SELECT now() - '2024-01-01'::timestamptz",
                Some("SELECT pg_instant_difference(now(), pg_timestamptz('2024-01-01'))"),
            ),
            (
                "an interval subtracted from an instant",
                "SELECT now() - interval '2 days'",
                Some("SELECT pg_interval_shift(now(), '-2 days', 1)"),
            ),
            (
                "the interval written on the left",
                "SELECT interval '1 month' + now()",
                Some("SELECT pg_interval_shift(now(), '1 mon', 1)"),
            ),
            (
                "the field named outside the quotes",
                "SELECT now() + INTERVAL '1' MONTH",
                Some("SELECT pg_interval_shift(now(), '1 mon', 1)"),
            ),
            (
                "an interval on its own",
                "SELECT interval '90 minutes'",
                Some("SELECT pg_interval('01:30:00')"),
            ),
            (
                "an interval added to an interval, which is a span of its own",
                "SELECT interval '1 day' + interval '2 hours'",
                Some("SELECT pg_interval('1 day 02:00:00')"),
            ),
            (
                "an interval taken from an interval",
                "SELECT interval '1 day' - interval '2 hours'",
                Some("SELECT pg_interval('1 day -02:00:00')"),
            ),
            // An instant taken from an interval is no form of PostgreSQL's: the operand keeps
            // its own reading and the operator is left for the engine, which is what makes
            // the shift a form of the GRAMMAR rather than of any pair of operands.
            (
                "an instant subtracted from an interval",
                "SELECT interval '1 month' - now()",
                Some("SELECT pg_interval('1 mon') - now()"),
            ),
            ("a statement with no interval", "SELECT now() + 1", None),
            // A subtraction neither of whose operands the statement types as an instant is
            // arithmetic, which is the engine's own.
            ("a subtraction of two numbers", "SELECT 7 - 2", None),
        ];
        for (case, sql, expected) in rows {
            let rewritten = super::super::postgres_expressions(
                super::super::super::EngineWire::Postgres,
                sql,
            );
            assert_eq!(
                rewritten.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {rewritten:?}"
            );
        }
    }
}
