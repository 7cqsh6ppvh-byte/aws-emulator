// SPDX-License-Identifier: CC0-1.0

//! The DATE/TIME readings of Athena's own SQL library that the engine under [`super`] has no
//! implementation of: the ISO 8601 text of an instant, read as the instant it names, and an
//! instant rendered by a format.
//!
//! Athena's SQL is Trino's, whose date and time functions chapter carries
//! `from_iso8601_timestamp`, `from_iso8601_date` and `date_format`. The engine under
//! [`super`] (SQLite) carries none of those names and resolves a call of one as no function
//! at all, so a statement AWS answers — the daily rollup of an event log whose timestamp
//! column holds ISO 8601 text is the standard one — was refused as naming a function that
//! does not exist.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates beside it are ([`super::trino_aggregates`]): a
//! statement that writes the call is planned and run by the engine like any other call, and
//! nothing rewrites or matches on the submitted text.
//!
//! A value of a date/time type is carried as the CALENDAR TEXT of the instant it names, which
//! is how every date/time value in this engine is carried ([`super::typed_literals`]) and
//! what Athena renders such a value as. The ZONE an ISO 8601 text may carry is read and the
//! value is carried at the calendar fields that text states, because this crate carries no
//! zone database — the same line the typed literals beside it draw.

use ::chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};

/// `from_iso8601_timestamp(string)`: "Parses the ISO 8601 formatted date string, optionally
/// with time and ZONE, into a timestamp."
pub(super) const FROM_ISO8601_TIMESTAMP: &str = "from_iso8601_timestamp";

/// `from_iso8601_date(string)`: "Parses the ISO 8601 formatted date string into a date."
pub(super) const FROM_ISO8601_DATE: &str = "from_iso8601_date";

/// `date_format(timestamp, format)`: "Formats timestamp as a string using format."
pub(super) const DATE_FORMAT: &str = "date_format";

/// `date_parse(string, format)`: "Parses string into a timestamp using format."
pub(super) const DATE_PARSE: &str = "date_parse";

/// `from_unixtime(unixtime)`: "Returns the UNIX timestamp unixtime as a timestamp."
pub(super) const FROM_UNIXTIME: &str = "from_unixtime";

/// How many digits after the point a timestamp this reading answers carries.
///
/// Source: Trino's own signature for the function, `from_iso8601_timestamp(string) →
/// timestamp(3)`: a value of that type carries three fractional digits, so the calendar text
/// of one carries three whatever the text it was read from wrote.
const TIMESTAMP_FRACTIONAL_DIGITS: usize = 3;

/// What Athena's message for a text it cannot read as a value opens with: the class of a text
/// that names no value of the type the reading answers.
///
/// The same class the typed-literal reading beside this one reports
/// ([`super::typed_literals`]), because it is the same mistake: a text that names no value.
const INVALID_LITERAL: &str = "INVALID_LITERAL";

/// Register every date/time reading of this module on `connection`.
pub(super) fn register_trino_datetime(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function(FROM_ISO8601_TIMESTAMP, 1, flags, |context| {
        read_iso8601(context, Read::Timestamp)
    })?;
    connection.create_scalar_function(FROM_ISO8601_DATE, 1, flags, |context| {
        read_iso8601(context, Read::Date)
    })?;
    connection.create_scalar_function(DATE_FORMAT, 2, flags, formatted_value)?;
    connection.create_scalar_function(DATE_PARSE, 2, flags, parsed_value)?;
    connection.create_scalar_function(FROM_UNIXTIME, 1, flags, unix_instant)
}

/// `date_parse(string, format)`: the instant the text names under the format it was written
/// in, answered as the calendar text Athena renders a timestamp as.
fn parsed_value(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let text = match context.get_raw(0) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
    };
    let format = match context.get_raw(1) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => {
            return Err(refused(format!(
                "{DATE_PARSE} takes a text and the format it is written in"
            )))
        }
    };
    match parsed_by(&text, &format) {
        Some(instant) => Ok(Value::Text(timestamp_text(instant))),
        None => Err(refused(not_a_value(&text, Read::Timestamp))),
    }
}

/// `from_unixtime(unixtime)`: the instant that many seconds after the epoch, answered as the
/// calendar text Athena renders a timestamp as.
///
/// The count may carry a fraction of a second, which is a part of the instant it names, and
/// the instant is the one on the UTC calendar — the zone this engine carries every date/time
/// value in (see the module docs).
fn unix_instant(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let seconds = match context.get_raw(0) {
        ValueRef::Null => return Ok(Value::Null),
        #[allow(clippy::cast_precision_loss)]
        ValueRef::Integer(number) => number as f64,
        ValueRef::Real(number) => number,
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes)
            .trim()
            .parse::<f64>()
            .map_err(|_| {
                refused(not_a_value(&String::from_utf8_lossy(bytes), Read::Timestamp))
            })?,
        ValueRef::Blob(..) => {
            return Err(refused(format!(
                "{FROM_UNIXTIME} takes a count of seconds since the epoch"
            )))
        }
    };
    let whole = seconds.floor();
    #[allow(clippy::cast_possible_truncation)]
    let nanos = ((seconds - whole) * 1e9).round() as u32;
    #[allow(clippy::cast_possible_truncation)]
    let whole = whole as i64;
    let instant = ::chrono::DateTime::from_timestamp(whole, nanos.min(999_999_999))
        .ok_or_else(|| refused(not_a_value(&seconds.to_string(), Read::Timestamp)))?;
    Ok(Value::Text(timestamp_text(instant.naive_utc())))
}

/// Which value an ISO 8601 reading answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// A calendar day with a time of day.
    Timestamp,
    /// A calendar day.
    Date,
}

impl Read {
    /// The name a refusal names this reading's type by.
    fn named(self) -> &'static str {
        match self {
            Self::Timestamp => "timestamp",
            Self::Date => "date",
        }
    }
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

/// Athena's message for a text that names no value of the type the reading answers: the class
/// it belongs to, then fixed text either side of the text as it reads and the type it was
/// read at.
fn not_a_value(text: &str, read: Read) -> String {
    format!(
        "{INVALID_LITERAL}: '{text}' is not a valid {} literal",
        read.named()
    )
}

/// One ISO 8601 text as the value it names, answered as the calendar text Athena renders that
/// value as — and refused in Athena's own words where the text names no such value.
fn read_iso8601(context: &Context<'_>, read: Read) -> ::rusqlite::Result<Value> {
    let text = match context.get_raw(0) {
        // NULL is a value of every type, and the reading of one is NULL.
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
    };
    let Some(instant) = iso8601_instant(&text) else {
        return Err(refused(not_a_value(&text, read)));
    };
    Ok(Value::Text(match read {
        Read::Timestamp => timestamp_text(instant),
        // A date reading answers the calendar DAY the text names, with no time of day at
        // all: a value of that type carries none.
        Read::Date => day_text(instant.date()),
    }))
}

/// The instant an ISO 8601 text names, or `None` for a text that names none.
///
/// ISO 8601 writes the calendar day, and optionally a time of day after a `T` (or a space,
/// which Trino's own reading takes as well), and optionally a zone after that. The zone is
/// READ — a text carrying one is a text of this form — and the instant is the calendar fields
/// the text states (see the module docs). A text that states only the day names the start of
/// that day, which is the instant a timestamp of a date is.
fn iso8601_instant(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    let (dated, timed) = match text.split_once(['T', 't', ' ']) {
        Some((dated, timed)) => (dated, Some(timed)),
        None => (text, None),
    };
    let day = NaiveDate::parse_from_str(dated.trim(), "%Y-%m-%d").ok()?;
    let Some(timed) = timed else {
        return Some(day.and_time(NaiveTime::MIN));
    };
    let timed = without_zone(timed.trim())?;
    let time = NaiveTime::parse_from_str(timed, "%H:%M:%S%.f")
        .or_else(|_| NaiveTime::parse_from_str(timed, "%H:%M"))
        .or_else(|_| NaiveTime::parse_from_str(timed, "%H"))
        .ok()?;
    Some(day.and_time(time))
}

/// The time of day with the ZONE a text may close with split off, or `None` where what
/// follows the time is no zone at all.
///
/// A zone is written as `Z`, or as a sign and an offset; everything else after the time of
/// day belongs to no text of this form.
fn without_zone(timed: &str) -> Option<&str> {
    if let Some(zoneless) = timed.strip_suffix(['Z', 'z']) {
        return Some(zoneless.trim_end());
    }
    // The sign is looked for after the first character, so the `-` of a negative hour is
    // never read as the start of an offset.
    let signed = timed
        .char_indices()
        .skip(1)
        .find(|(_, character)| *character == '+' || *character == '-');
    let Some((at, _)) = signed else {
        return Some(timed);
    };
    let (zoneless, zone) = timed.split_at(at);
    let offset = zone.get(1..)?;
    let readable = !offset.is_empty()
        && offset
            .chars()
            .all(|character| character.is_ascii_digit() || character == ':');
    readable.then(|| zoneless.trim_end())
}

/// One instant as the calendar text Athena renders a timestamp as: the day, the time of day
/// and the fractional digits a value of that type carries, zero-padded.
fn timestamp_text(instant: NaiveDateTime) -> String {
    let fraction = instant.nanosecond() / 1_000_000;
    format!(
        "{} {}.{:0width$}",
        day_text(instant.date()),
        time_text(instant.time()),
        fraction,
        width = TIMESTAMP_FRACTIONAL_DIGITS
    )
}

/// One calendar day as Athena renders a `date`: the year, month and day, zero-padded.
///
/// Rendered from the day's own parts rather than through a format of the date library, which
/// writes a year outside four digits with a sign in front of it.
fn day_text(day: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}", day.year(), day.month(), day.day())
}

/// One time of day as Athena renders the whole-second part of it; see [`day_text`].
fn time_text(time: NaiveTime) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

/// `date_format(timestamp, format)`: the instant rendered by the format it was called with.
fn formatted_value(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let instant = match context.get_raw(0) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes).into_owned();
            match calendar_instant(&text) {
                Some(instant) => instant,
                None => return Err(refused(not_a_value(&text, Read::Timestamp))),
            }
        }
        other => {
            let text = match other {
                ValueRef::Integer(number) => number.to_string(),
                ValueRef::Real(number) => number.to_string(),
                ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                ValueRef::Null | ValueRef::Text(..) => String::new(),
            };
            return Err(refused(not_a_value(&text, Read::Timestamp)));
        }
    };
    let format = match context.get_raw(1) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => {
            return Err(refused(format!(
                "{DATE_FORMAT} takes an instant and the format to render it by"
            )))
        }
    };
    Ok(Value::Text(rendered_by(instant, &format)))
}

/// The instant a CALENDAR TEXT names: the text this engine carries a date/time value as,
/// which is the ISO 8601 form with the day and the time of day separated by a space.
fn calendar_instant(text: &str) -> Option<NaiveDateTime> {
    iso8601_instant(text)
}

/// `instant` rendered by `format`, one directive at a time.
///
/// The directives are the ones Athena's own reference lists for this function — MySQL's, which
/// Trino's `date_format` takes: `%a`, `%b`, `%c`, `%d`, `%e`, `%f`, `%H`, `%h`, `%I`, `%i`,
/// `%j`, `%k`, `%l`, `%M`, `%m`, `%p`, `%r`, `%S`, `%s`, `%T`, `%v`, `%W`, `%Y`, `%y` and
/// `%%`. Any other character is written as itself, and so is a character after a `%` that
/// names no directive of that list.
fn rendered_by(instant: NaiveDateTime, format: &str) -> String {
    let mut rendered = String::with_capacity(format.len());
    let mut characters = format.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            rendered.push(character);
            continue;
        }
        let Some(directive) = characters.next() else {
            rendered.push('%');
            break;
        };
        match directive_of(instant, directive) {
            Some(text) => rendered.push_str(&text),
            None => {
                rendered.push('%');
                rendered.push(directive);
            }
        }
    }
    rendered
}

/// The text one directive renders, or `None` for a character that names no directive.
fn directive_of(instant: NaiveDateTime, directive: char) -> Option<String> {
    let day = instant.date();
    let time = instant.time();
    let twelve_hour = match time.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    Some(match directive {
        'a' => day.format("%a").to_string(),
        'b' => day.format("%b").to_string(),
        'c' => day.month().to_string(),
        'd' => format!("{:02}", day.day()),
        'e' => day.day().to_string(),
        // The fraction of a second, as the six digits a microsecond precision writes.
        'f' => format!("{:06}", instant.nanosecond() / 1_000),
        'H' => format!("{:02}", time.hour()),
        'h' | 'I' => format!("{twelve_hour:02}"),
        'i' => format!("{:02}", time.minute()),
        'j' => format!("{:03}", day.ordinal()),
        'k' => time.hour().to_string(),
        'l' => twelve_hour.to_string(),
        'M' => day.format("%B").to_string(),
        'm' => format!("{:02}", day.month()),
        'p' => meridiem(time).to_string(),
        'r' => format!(
            "{twelve_hour:02}:{:02}:{:02} {}",
            time.minute(),
            time.second(),
            meridiem(time)
        ),
        'S' | 's' => format!("{:02}", time.second()),
        'T' => time_text(time),
        // The ISO week of the year, which is the week Monday opens.
        'v' => format!("{:02}", day.iso_week().week()),
        'W' => day.format("%A").to_string(),
        'Y' => format!("{:04}", day.year()),
        'y' => format!("{:02}", day.year().rem_euclid(100)),
        '%' => "%".to_string(),
        _ => return None,
    })
}

/// Which half of the day a time of day is in, as this rendering writes it.
fn meridiem(time: NaiveTime) -> &'static str {
    if time.hour() < 12 {
        "AM"
    } else {
        "PM"
    }
}

/// The fields one format-directed parse has read off a text; see [`parsed_by`].
#[derive(Debug, Clone, Default)]
struct Fields {
    /// The year, four digits or two.
    year: Option<i32>,
    /// The month of the year.
    month: Option<u32>,
    /// The day of the month.
    day: Option<u32>,
    /// The hour, on whichever clock the directive named.
    hour: Option<u32>,
    /// The minute.
    minute: Option<u32>,
    /// The second.
    second: Option<u32>,
    /// The fraction of the second, in nanoseconds.
    nanosecond: Option<u32>,
    /// Which half of the day a 12-hour clock named, where the format named one.
    afternoon: Option<bool>,
}

impl Fields {
    /// The instant these fields state, or `None` when they state no instant on the calendar.
    ///
    /// A field the format did not name takes the value the start of the epoch's first day has
    /// for it, which is what a format-directed parse of a text carrying only some of an
    /// instant's fields answers.
    fn instant(&self) -> Option<NaiveDateTime> {
        let mut hour = self.hour.unwrap_or(0);
        if let Some(afternoon) = self.afternoon {
            // A 12-hour clock names the hour inside its half of the day, so the half decides
            // which hour of the day it is: twelve is the hour the half opens with.
            hour = hour % 12 + if afternoon { 12 } else { 0 };
        }
        NaiveDate::from_ymd_opt(
            self.year.unwrap_or(1970),
            self.month.unwrap_or(1),
            self.day.unwrap_or(1),
        )?
        .and_hms_nano_opt(
            hour,
            self.minute.unwrap_or(0),
            self.second.unwrap_or(0),
            self.nanosecond.unwrap_or(0),
        )
    }
}

/// How many digits of a fraction of a second a format-directed parse reads.
///
/// The nanosecond is the finest field an instant carries here, so nine digits is every digit
/// such a fraction can state; a text carrying more of them in that field names no instant.
const MAX_FRACTION_DIGITS: usize = 9;

/// The MONTH names a parse reads, in month order: the full name and the abbreviation each
/// month is written by, which are the names [`rendered_by`]'s `%M` and `%b` write.
const MONTH_NAMES: [(&str, &str); 12] = [
    ("January", "Jan"),
    ("February", "Feb"),
    ("March", "Mar"),
    ("April", "Apr"),
    ("May", "May"),
    ("June", "Jun"),
    ("July", "Jul"),
    ("August", "Aug"),
    ("September", "Sep"),
    ("October", "Oct"),
    ("November", "Nov"),
    ("December", "Dec"),
];

/// The WEEKDAY names a parse reads: the full name and the abbreviation each day is written
/// by. A weekday is read and discarded — the day of the month and the month decide which day
/// it is.
const WEEKDAY_NAMES: [(&str, &str); 7] = [
    ("Monday", "Mon"),
    ("Tuesday", "Tue"),
    ("Wednesday", "Wed"),
    ("Thursday", "Thu"),
    ("Friday", "Fri"),
    ("Saturday", "Sat"),
    ("Sunday", "Sun"),
];

/// The instant `text` names under `format`, or `None` when the text does not read as that
/// format at all.
///
/// The directives are the ones [`rendered_by`] writes — the same list, read the other way —
/// so a text this crate rendered by a format is read back by that format. A character of the
/// format that is not a directive must stand in the text where the format puts it, and a run
/// of whitespace matches any run of it.
fn parsed_by(text: &str, format: &str) -> Option<NaiveDateTime> {
    let mut fields = Fields::default();
    let mut rest = text;
    let mut directives = format.chars();
    while let Some(character) = directives.next() {
        if character != '%' {
            if character.is_whitespace() {
                rest = rest.trim_start();
                continue;
            }
            rest = rest.strip_prefix(character)?;
            continue;
        }
        let directive = directives.next()?;
        rest = read_directive(rest, directive, &mut fields)?;
    }
    // A text carrying more than the format accounts for names no instant under it.
    if !rest.trim().is_empty() {
        return None;
    }
    fields.instant()
}

/// Read what one directive names off the front of `rest`, into `fields`, and answer what is
/// left — `None` where the text carries no such field there.
fn read_directive<'t>(
    rest: &'t str,
    directive: char,
    fields: &mut Fields,
) -> Option<&'t str> {
    match directive {
        'Y' => {
            let (year, rest) = number(rest, 4)?;
            fields.year = Some(i32::try_from(year).ok()?);
            Some(rest)
        }
        'y' => {
            let (year, rest) = number(rest, 2)?;
            // A two-digit year names a year of this century, which is how a parse of such a
            // text reads one.
            fields.year = Some(i32::try_from(year).ok()? + 2_000);
            Some(rest)
        }
        'm' | 'c' => {
            let (month, rest) = number(rest, 2)?;
            fields.month = Some(u32::try_from(month).ok()?);
            Some(rest)
        }
        'd' | 'e' => {
            let (day, rest) = number(rest, 2)?;
            fields.day = Some(u32::try_from(day).ok()?);
            Some(rest)
        }
        'H' | 'k' | 'h' | 'I' | 'l' => {
            let (hour, rest) = number(rest, 2)?;
            fields.hour = Some(u32::try_from(hour).ok()?);
            Some(rest)
        }
        'i' => {
            let (minute, rest) = number(rest, 2)?;
            fields.minute = Some(u32::try_from(minute).ok()?);
            Some(rest)
        }
        'S' | 's' => {
            let (second, rest) = number(rest, 2)?;
            fields.second = Some(u32::try_from(second).ok()?);
            Some(rest)
        }
        'f' => {
            // Bounded at the digits a fraction of a second carries: a text with more of them
            // than that names no value of the type, and the read is capped whatever the text
            // holds.
            let digits: String = rest
                .chars()
                .take_while(char::is_ascii_digit)
                .take(MAX_FRACTION_DIGITS + 1)
                .collect();
            if digits.is_empty() || digits.len() > MAX_FRACTION_DIGITS {
                return None;
            }
            // The digits are a fraction of a second, so they are read at the scale they were
            // written at: one digit is a tenth, six are microseconds.
            let scaled = format!("{digits:0<9}");
            fields.nanosecond = scaled.get(..9)?.parse().ok();
            rest.get(digits.len()..)
        }
        'p' => {
            let (afternoon, rest) = half_of_the_day(rest)?;
            fields.afternoon = Some(afternoon);
            Some(rest)
        }
        'T' => {
            let rest = read_clock(rest, fields)?;
            Some(rest)
        }
        'r' => {
            let rest = read_clock(rest, fields)?;
            let rest = rest.trim_start();
            let (afternoon, rest) = half_of_the_day(rest)?;
            fields.afternoon = Some(afternoon);
            Some(rest)
        }
        'M' | 'b' => {
            let (month, rest) = named(rest, &MONTH_NAMES)?;
            fields.month = Some(u32::try_from(month).ok()? + 1);
            Some(rest)
        }
        'W' | 'a' => named(rest, &WEEKDAY_NAMES).map(|(_, rest)| rest),
        'j' => {
            let (ordinal, rest) = number(rest, 3)?;
            let day = NaiveDate::from_yo_opt(
                fields.year.unwrap_or(1970),
                u32::try_from(ordinal).ok()?,
            )?;
            fields.month = Some(day.month());
            fields.day = Some(day.day());
            Some(rest)
        }
        '%' => rest.strip_prefix('%'),
        _ => None,
    }
}

/// Read an `hh:mm:ss` clock off the front of `rest` into `fields`.
fn read_clock<'t>(rest: &'t str, fields: &mut Fields) -> Option<&'t str> {
    let (hour, rest) = number(rest, 2)?;
    let rest = rest.strip_prefix(':')?;
    let (minute, rest) = number(rest, 2)?;
    let rest = rest.strip_prefix(':')?;
    let (second, rest) = number(rest, 2)?;
    fields.hour = Some(u32::try_from(hour).ok()?);
    fields.minute = Some(u32::try_from(minute).ok()?);
    fields.second = Some(u32::try_from(second).ok()?);
    Some(rest)
}

/// Read which half of the day the front of `rest` names, and what is left.
fn half_of_the_day(rest: &str) -> Option<(bool, &str)> {
    let opening = rest.get(..2)?;
    if opening.eq_ignore_ascii_case("AM") {
        return Some((false, rest.get(2..)?));
    }
    if opening.eq_ignore_ascii_case("PM") {
        return Some((true, rest.get(2..)?));
    }
    None
}

/// Read one of the `names` off the front of `rest`: its position in the list, and what is
/// left. The full name is looked for first, so the abbreviation never matches half of it.
fn named<'t>(rest: &'t str, names: &[(&str, &str)]) -> Option<(usize, &'t str)> {
    for (position, (full, short)) in names.iter().enumerate() {
        for name in [full, short] {
            if rest
                .get(..name.len())
                .is_some_and(|opening| opening.eq_ignore_ascii_case(name))
            {
                return Some((position, rest.get(name.len()..)?));
            }
        }
    }
    None
}

/// Read a number of up to `width` digits off the front of `rest`: the number, and what is
/// left. At least one digit, so a field the text does not carry reads as nothing.
fn number(rest: &str, width: usize) -> Option<(u64, &str)> {
    let digits: String = rest
        .chars()
        .take_while(char::is_ascii_digit)
        .take(width)
        .collect();
    if digits.is_empty() {
        return None;
    }
    Some((digits.parse().ok()?, rest.get(digits.len()..)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a text is read by the directives of its format, so a text this rendering wrote
    /// by a format is read back by that same format, and a text the format does not account
    /// for names no instant at all.
    ///
    /// The rows span the numeric and the named directives, the composite clock directives,
    /// the half of the day a 12-hour clock names, the fraction of a second at several scales,
    /// a literal in the format, and the texts that do not read as their format.
    #[test]
    fn a_text_is_read_by_the_directives_of_its_format() {
        // (the text, the format, the instant it names: `None` where it names none)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            ("2024-03-02", "%Y-%m-%d", Some("2024-03-02 00:00:00.000")),
            ("2024/03/02", "%Y/%m/%d", Some("2024-03-02 00:00:00.000")),
            (
                "2024-03-02 06:07:08",
                "%Y-%m-%d %H:%i:%S",
                Some("2024-03-02 06:07:08.000"),
            ),
            (
                "2024-03-02 06:07:08",
                "%Y-%m-%d %T",
                Some("2024-03-02 06:07:08.000"),
            ),
            (
                "2024-03-02 06:07:08 PM",
                "%Y-%m-%d %r",
                Some("2024-03-02 18:07:08.000"),
            ),
            (
                "2024-03-02 12:00:00 AM",
                "%Y-%m-%d %r",
                Some("2024-03-02 00:00:00.000"),
            ),
            (
                "2024-03-02 06:07:08.123",
                "%Y-%m-%d %H:%i:%S.%f",
                Some("2024-03-02 06:07:08.123"),
            ),
            (
                "2024-03-02 06:07:08.5",
                "%Y-%m-%d %H:%i:%S.%f",
                Some("2024-03-02 06:07:08.500"),
            ),
            ("2 March 2024", "%e %M %Y", Some("2024-03-02 00:00:00.000")),
            ("2 Mar 2024", "%e %b %Y", Some("2024-03-02 00:00:00.000")),
            (
                "Saturday 2 March 2024",
                "%W %e %M %Y",
                Some("2024-03-02 00:00:00.000"),
            ),
            ("24-03-02", "%y-%m-%d", Some("2024-03-02 00:00:00.000")),
            ("2024 062", "%Y %j", Some("2024-03-02 00:00:00.000")),
            ("2024%", "%Y%%", Some("2024-01-01 00:00:00.000")),
            // The text does not read as the format: a separator the format does not write, a
            // field it does not account for, a day on no calendar, and no digits at all.
            ("2024-03-02", "%Y/%m/%d", None),
            ("2024-03-02 06:07:08", "%Y-%m-%d", None),
            ("2023-02-29", "%Y-%m-%d", None),
            ("not a date", "%Y-%m-%d", None),
        ];

        for (text, format, expected) in &cases {
            let actual = parsed_by(text, format).map(timestamp_text);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case ({text:?}, {format:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: an ISO 8601 text names the instant its calendar fields state, whichever of the
    /// optional parts it writes, and every other text names no instant at all.
    ///
    /// The rows span the forms the standard writes — day alone, day and time either side of a
    /// `T` or a space, with and without seconds and fractional digits, with a `Z` and with a
    /// signed offset — and the texts that name no instant.
    #[test]
    fn an_iso8601_text_names_the_instant_its_fields_state() {
        // (the text, the timestamp it names: `None` where it names none)
        let cases: Vec<(&str, Option<&str>)> = vec![
            ("2024-01-02", Some("2024-01-02 00:00:00.000")),
            ("2024-01-02T03:04:05", Some("2024-01-02 03:04:05.000")),
            ("2024-01-02 03:04:05", Some("2024-01-02 03:04:05.000")),
            ("2024-01-02T03:04", Some("2024-01-02 03:04:00.000")),
            ("2024-01-02T03:04:05.123", Some("2024-01-02 03:04:05.123")),
            // The digits past the precision of the type are dropped, as a value of it
            // carries three.
            ("2024-01-02T03:04:05.123456", Some("2024-01-02 03:04:05.123")),
            ("2024-01-02T03:04:05Z", Some("2024-01-02 03:04:05.000")),
            ("2024-01-02T03:04:05+02:00", Some("2024-01-02 03:04:05.000")),
            ("2024-01-02T03:04:05-05:30", Some("2024-01-02 03:04:05.000")),
            ("  2024-01-02T03:04:05  ", Some("2024-01-02 03:04:05.000")),
            ("2024-02-29T00:00:00", Some("2024-02-29 00:00:00.000")),
            // 2023 is no leap year, so that day is on no calendar.
            ("2023-02-29", None),
            ("2024-13-02", None),
            ("2024-01-02T25:00:00", None),
            ("2024-01-02T03:04:05 somewhere", None),
            ("yesterday", None),
            ("", None),
        ];

        for (text, expected) in &cases {
            let actual = iso8601_instant(text).map(timestamp_text);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {text:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: each directive of the format renders the field of the instant it names, and a
    /// character that names no directive is written as itself.
    ///
    /// The rows span the directives Athena's reference lists for this function, an instant in
    /// each half of the day, and the formats that carry no directive at all.
    #[test]
    fn a_format_renders_the_fields_of_the_instant_it_names() {
        let morning = iso8601_instant("2024-01-02T03:04:05.123456").expect("an instant");
        let evening = iso8601_instant("2024-12-31T18:07:08").expect("an instant");

        // (the instant, the format, the text it renders)
        let cases: Vec<(NaiveDateTime, &str, &str)> = vec![
            (morning, "%Y-%m-%d", "2024-01-02"),
            (morning, "%Y", "2024"),
            (morning, "%y", "24"),
            (morning, "%c/%e", "1/2"),
            (morning, "%H:%i:%S", "03:04:05"),
            (morning, "%k:%i", "3:04"),
            (morning, "%h:%i %p", "03:04 AM"),
            (morning, "%l", "3"),
            (morning, "%r", "03:04:05 AM"),
            (morning, "%T", "03:04:05"),
            (morning, "%f", "123456"),
            (morning, "%j", "002"),
            (morning, "%M %b", "January Jan"),
            (morning, "%W %a", "Tuesday Tue"),
            (morning, "100%%", "100%"),
            (morning, "no directive at all", "no directive at all"),
            (evening, "%Y-%m-%d %H:%i:%S", "2024-12-31 18:07:08"),
            (evening, "%h:%i %p", "06:07 PM"),
            (evening, "%r", "06:07:08 PM"),
            (evening, "%j", "366"),
            (evening, "%v", "01"),
        ];

        for (instant, format, expected) in &cases {
            let actual = rendered_by(*instant, format);
            assert_eq!(
                actual, *expected,
                "case ({instant}, {format:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }
}
