// SPDX-License-Identifier: CC0-1.0

//! The `$util.time` helper family — the clock half of the `$util` library the registry in
//! [`super::utilities`] dispatches to, reached by an APPSYNC_JS resolver under the same names
//! (`util.time.*`).
//!
//! Two kinds of helper: the ones that READ the one clock this process has (`nowISO8601`,
//! `nowEpochSeconds`, `nowEpochMilliSeconds`, `nowFormatted`) and the ones that CONVERT an
//! instant a caller already holds between the representations the family publishes — the
//! epoch reading in milliseconds and in seconds, the ISO 8601 text, and the text a
//! date-and-time PATTERN lays an instant out as — which compute from their arguments
//! and read no clock at all.
//!
//! One instant is written one way wherever this family writes one: the ISO 8601 text is UTC
//! to the millisecond ([`ISO8601_LAYOUT`]), so `nowISO8601` and `epochMilliSecondsToISO8601`
//! cannot drift apart, and parsing is that rendering read back;
//! the patterned text is laid out by the maintained calendar implementation this crate already
//! writes its other calendar values with. A conversion it cannot make — text that is no
//! instant, a number that is no epoch reading, a pattern that lays out a field this does not
//! publish — is a FAULT naming the value, as every other helper of this library states one,
//! publish — is a FAULT naming the value, as every other helper of this library states one,
//! rather than a value nothing computed.

use ::serde_json::Value as Json;

use super::values;

/// What one `$util.time.<helper>` call came to, or `None` when `helper` names no helper of
/// this family — which the registry reports as the fault naming it.
pub fn time_call(helper: &str, args: &[Json]) -> Result<Option<Json>, String> {
    let produced = match helper {
        // "Returns a String representation of UTC in ISO8601 format."
        "nowISO8601" => Json::String(iso8601(now_millis())),
        // The epoch SECOND, which is a whole number of seconds rather than the millisecond
        // reading divided down.
        "nowEpochSeconds" => values::number(seconds_of(now_millis()) as f64),
        "nowEpochMilliSeconds" => values::number(now_millis() as f64),
        // "Converts an epoch milliseconds timestamp to an epoch seconds timestamp."
        "epochMilliSecondsToSeconds" => {
            values::number(seconds_of(millis_at(args, 0)?) as f64)
        }
        // "Converts an epoch milliseconds timestamp to an ISO8601 timestamp."
        "epochMilliSecondsToISO8601" => Json::String(iso8601(millis_at(args, 0)?)),
        // "Parses an ISO8601 timestamp, passed as a String, and returns the timestamp as
        // epoch milliseconds."
        "parseISO8601ToEpochMilliSeconds" => {
            values::number(parsed_iso8601(&text_at(args, 0))? as f64)
        }
        // "Returns a string of the current timestamp in UTC using the specified format",
        // optionally in the time zone the second argument names.
        "nowFormatted" => Json::String(formatted(
            now_millis(),
            &text_at(args, 0),
            args.get(1).map(|_| text_at(args, 1)).as_deref(),
        )?),
        // The same formatting of an instant the caller already holds.
        "epochMilliSecondsToFormatted" => Json::String(formatted(
            millis_at(args, 0)?,
            &text_at(args, 1),
            args.get(2).map(|_| text_at(args, 2)).as_deref(),
        )?),
        // And its inverse: "parses a timestamp passed as a String … and returns the timestamp
        // as epoch milliseconds".
        "parseFormattedToEpochMilliSeconds" => values::number(parsed_formatted(
            &text_at(args, 0),
            &text_at(args, 1),
            args.get(2).map(|_| text_at(args, 2)).as_deref(),
        )? as f64),
        _ => return Ok(None),
    };
    Ok(Some(produced))
}

/// Now, in milliseconds since the epoch, which is the one clock reading this family answers
/// from.
fn now_millis() -> i64 {
    ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// The epoch SECOND an epoch millisecond reading stands at, which is the reading divided down
/// — the whole second the instant falls in.
fn seconds_of(millis: i64) -> i64 {
    millis.div_euclid(1_000)
}

/// How this family lays an instant out as ISO 8601 text: UTC to the MILLISECOND, with the
/// fractional second always three digits — `%.3f` writes `.000` as readily as `.749`, so the
/// text of an instant is the same length whatever millisecond it stands at, which is what
/// `nowISO8601` answers ("a String representation of UTC in ISO8601 format") and what
/// `parseISO8601ToEpochMilliSeconds` reads back.
const ISO8601_LAYOUT: &str = "%Y-%m-%dT%H:%M:%S%.3fZ";

/// The instant `millis` stands at as that text ([`ISO8601_LAYOUT`]), laid out by the
/// maintained calendar implementation this crate writes its other calendar values with.
fn iso8601(millis: i64) -> String {
    ::chrono::DateTime::from_timestamp_millis(millis)
        .map(|at| at.format(ISO8601_LAYOUT).to_string())
        .unwrap_or_default()
}

/// The epoch millisecond reading the ISO 8601 text `stated` stands at — the inverse of
/// [`iso8601`] — or the fault naming text that is no instant.
///
/// Read through the maintained calendar implementation, so an instant written at an OFFSET
/// from UTC (`…T20:28:24.123-03:00`) is the instant that offset names rather than text this
/// cannot read: ISO 8601 states an instant either way.
fn parsed_iso8601(stated: &str) -> Result<i64, String> {
    ::chrono::DateTime::parse_from_rfc3339(stated.trim())
        .ok()
        .map(|at| at.timestamp_millis())
        .ok_or_else(|| format!("{NOT_AN_INSTANT} {stated}"))
}

/// The epoch MILLISECOND reading the argument at `index` carries: a number is its own whole
/// reading, text that reads as one is that reading — the form an argument built out of
/// template text arrives in — and anything else is nothing a conversion can be made from.
fn millis_at(args: &[Json], index: usize) -> Result<i64, String> {
    let stated = match args.get(index) {
        Some(Json::Number(held)) => held.to_string(),
        Some(Json::String(held)) => held.trim().to_string(),
        Some(other) => values::rendered(other),
        None => return Err(NO_INSTANT.to_string()),
    };
    stated
        .parse::<i64>()
        // A reading written with a fractional part is the whole millisecond it stands in.
        .or_else(|_| {
            stated
                .parse::<f64>()
                .ok()
                .filter(|reading| reading.is_finite())
                .map(|reading| reading.trunc() as i64)
                .ok_or(())
        })
        .map_err(|()| format!("{NOT_AN_EPOCH_READING} {stated}"))
}

/// The TEXT the argument at `index` carries, read as every other helper of this language
/// reads a text argument ([`super::strings_math`]): a string is its own content, an absent
/// value and a null are the empty string, and every other value is the text this language
/// renders it as.
fn text_at(args: &[Json], index: usize) -> String {
    match args.get(index) {
        Some(Json::String(held)) => held.clone(),
        Some(Json::Null) | None => String::new(),
        Some(other) => values::rendered(other),
    }
}

/// The instant `millis` written as the DATE AND TIME PATTERN `pattern` lays it out, in the
/// zone `zone` names — UTC where it names none, which is the zone the helper's own
/// documentation states ("the current timestamp in UTC").
///
/// The pattern is the one the helpers publish: the letters a date-and-time pattern is written
/// with, as `layout` reads them ([`layout`]). What it lays out is READ before anything is
/// written ([`laid_out`]) and written FALLIBLY, so a pattern the calendar implementation
/// cannot lay an instant out by is the fault naming it rather than a failure of the run.
fn formatted(millis: i64, pattern: &str, zone: Option<&str>) -> Result<String, String> {
    use ::std::fmt::Write as _;

    let layout = layout(pattern)?;
    let fields = laid_out(&layout, pattern)?;
    let at = ::chrono::DateTime::from_timestamp_millis(millis)
        .ok_or_else(|| format!("{NOT_AN_EPOCH_READING} {millis}"))?;
    let mut written = String::new();
    let laid = match zone_of(zone)? {
        Zone::Offset(offset) => write!(
            &mut written,
            "{}",
            at.with_timezone(&offset).format_with_items(fields.iter())
        ),
        Zone::Region(region) => write!(
            &mut written,
            "{}",
            at.with_timezone(&region).format_with_items(fields.iter())
        ),
    };
    match laid {
        Ok(()) => Ok(written),
        Err(_) => Err(format!("{NOT_A_LAYOUT} {pattern}")),
    }
}

/// The epoch millisecond reading the text `stated` stands at, read as `pattern` lays an
/// instant out and in the zone `zone` names — the inverse of [`formatted`].
///
/// A pattern that lays out no TIME of day states a day rather than an instant, which is that
/// day's first instant in the zone the call named; one that lays out no zone of its own is
/// read in that zone too.
fn parsed_formatted(stated: &str, pattern: &str, zone: Option<&str>) -> Result<i64, String> {
    let zone = zone_of(zone)?;
    let layout = layout(pattern)?;
    let _fields = laid_out(&layout, pattern)?;
    let read = stated.trim();
    // Text that states the zone it is written in states the instant itself.
    if let Ok(at) = ::chrono::DateTime::parse_from_str(read, &layout) {
        return Ok(at.timestamp_millis());
    }
    if let Ok(civil) = ::chrono::NaiveDateTime::parse_from_str(read, &layout) {
        return in_zone(civil, &zone);
    }
    let day = ::chrono::NaiveDate::parse_from_str(read, &layout)
        .map_err(|_| format!("{NOT_THE_PATTERN} {stated}"))?;
    in_zone(
        day.and_hms_opt(0, 0, 0)
            .ok_or_else(|| format!("{NOT_THE_PATTERN} {stated}"))?,
        &zone,
    )
}

/// The epoch millisecond reading the CIVIL instant `civil` stands at in `zone`.
///
/// A civil instant a zone skips (the hour a daylight change moves past) and one it holds
/// twice name no single instant, which is a fault naming the zone rather than a guess at
/// which of them the caller meant.
fn in_zone(civil: ::chrono::NaiveDateTime, zone: &Zone) -> Result<i64, String> {
    use ::chrono::offset::TimeZone as _;
    match zone {
        Zone::Offset(offset) => offset
            .from_local_datetime(&civil)
            .single()
            .map(|at| at.timestamp_millis()),
        Zone::Region(region) => region
            .from_local_datetime(&civil)
            .single()
            .map(|at| at.timestamp_millis()),
    }
    .ok_or_else(|| format!("{NOT_AN_INSTANT_THERE} {civil}"))
}

/// The FIELDS `layout` lays an instant out by, as the calendar implementation reads them, or
/// the fault naming the pattern it cannot read.
///
/// Read once, before anything is written: the implementation's own writer reports a layout it
/// cannot read as a formatting failure, which the caller would have to turn into a panic to
/// ignore, so a layout carrying any field it could not read is refused here instead.
fn laid_out<'a>(
    layout: &'a str,
    pattern: &str,
) -> Result<Vec<::chrono::format::Item<'a>>, String> {
    let fields: Vec<::chrono::format::Item<'a>> =
        ::chrono::format::StrftimeItems::new(layout).collect();
    match fields
        .iter()
        .any(|field| matches!(field, ::chrono::format::Item::Error))
    {
        true => Err(format!("{NOT_A_LAYOUT} {pattern}")),
        false => Ok(fields),
    }
}

/// The zone an instant is written in, as the call names one.
enum Zone {
    /// A fixed offset from UTC, written as the pattern letters write one (`+02:00`, `-0300`,
    /// `Z`).
    Offset(::chrono::FixedOffset),
    /// A REGION of the IANA database (`Asia/Kolkata`), whose offset is the one that region
    /// stood at in the instant being written — which is what makes a daylight change show in
    /// the text.
    Region(::chrono_tz::Tz),
}

/// The zone `stated` names: UTC for a call that named none or named UTC itself, the offset it
/// states, or the region of the IANA database it names.
fn zone_of(stated: Option<&str>) -> Result<Zone, String> {
    let Some(utc) = ::chrono::FixedOffset::east_opt(0) else {
        return Err(NO_UTC.to_string());
    };
    let Some(stated) = stated.map(str::trim).filter(|named| !named.is_empty()) else {
        return Ok(Zone::Offset(utc));
    };
    if UTC_ZONES.contains(&stated.to_ascii_uppercase().as_str()) {
        return Ok(Zone::Offset(utc));
    }
    // The offset is read the way an instant's own is, by reading one at that offset.
    if let Ok(at) = ::chrono::DateTime::parse_from_str(
        &format!("1970-01-01T00:00:00{stated}"),
        "%Y-%m-%dT%H:%M:%S%:z",
    ) {
        return Ok(Zone::Offset(*at.offset()));
    }
    stated
        .parse::<::chrono_tz::Tz>()
        .map(Zone::Region)
        .map_err(|_| format!("{NOT_A_ZONE} {stated}"))
}

/// The names a zone of no offset at all is written under.
const UTC_ZONES: &[&str] = &["Z", "UTC", "GMT", "UT", "ZULU"];

/// The date-and-time pattern `pattern` as the calendar implementation lays one out: the
/// pattern letters the helpers publish, each taken as the field it stands for, and text in
/// single quotes written out as it stands.
///
/// The letters are the ones a date-and-time pattern of this family is written with: `y` the
/// year, `M` the month (three or more letters naming it), `d` the day of the month, `E` the
/// day of the week, `H`/`h` the hour of the day in the 24- and 12-hour readings, `m` the
/// minute, `s` the second, `S` the fraction of it, `a` the half of the day, and `Z`/`X`/`z`
/// the zone. A letter this does not publish is a fault naming the pattern, so a call asking
/// for a field this cannot write is reported rather than answered with text that drops it.
fn layout(pattern: &str) -> Result<String, String> {
    let mut written = String::with_capacity(pattern.len());
    let mut read = pattern.chars().peekable();
    while let Some(letter) = read.next() {
        if letter == '\'' {
            // Text in single quotes is the pattern's own, and two of them are one quote. Each
            // character of it is written as a LITERAL, so one that the calendar
            // implementation's own layout reads as an escape is escaped on the way out.
            while let Some(quoted) = read.next() {
                if quoted != '\'' {
                    written.push_str(&literal(quoted));
                    continue;
                }
                if read.peek() == Some(&'\'') {
                    read.next();
                    written.push('\'');
                    continue;
                }
                break;
            }
            continue;
        }
        if !letter.is_ascii_alphabetic() {
            written.push_str(&literal(letter));
            continue;
        }
        let mut letters = 1_usize;
        while read.peek() == Some(&letter) {
            read.next();
            letters = letters.saturating_add(1);
        }
        written.push_str(field(letter, letters)?.as_str());
    }
    Ok(written)
}

/// One character of a pattern written out as a LITERAL: the character itself, with the one
/// the calendar implementation's own layout reads as an escape doubled so it stands for
/// itself. Text a pattern carries is its own, whether it was quoted or simply not a field
/// letter, so neither route can hand the implementation a field nobody wrote.
fn literal(written: char) -> String {
    match written {
        '%' => "%%".to_string(),
        held => held.to_string(),
    }
}

/// How the field `letter`, written `letters` times, is laid out: the width a pattern states by
/// repeating a letter decides the form the field takes.
fn field(letter: char, letters: usize) -> Result<String, String> {
    let laid_out = match (letter, letters) {
        ('y' | 'u', 2) => "%y",
        ('y' | 'u', _) => "%Y",
        ('M' | 'L', 1 | 2) => "%m",
        ('M' | 'L', 3) => "%b",
        ('M' | 'L', _) => "%B",
        ('d', _) => "%d",
        ('D', _) => "%j",
        ('E', 1..=3) => "%a",
        ('E', _) => "%A",
        ('H' | 'k', _) => "%H",
        ('h' | 'K', _) => "%I",
        ('m', _) => "%M",
        ('s', _) => "%S",
        ('S', _) => "%3f",
        ('a', _) => "%p",
        ('Z', _) => "%z",
        ('X' | 'x', 1 | 2) => "%z",
        ('X' | 'x', _) => "%:z",
        ('z' | 'O' | 'V', _) => "%Z",
        ('G', _) => "%C",
        (named, _) => return Err(format!("{NOT_A_PATTERN_LETTER} {named}")),
    };
    Ok(laid_out.to_string())
}

/// The sentences a fault of this family states.
const NOT_AN_INSTANT: &str = "This value is not an ISO8601 timestamp:";
const NOT_AN_EPOCH_READING: &str = "This value is not an epoch millisecond reading:";
const NO_INSTANT: &str = "This helper converts an instant, and none was given.";
const NOT_THE_PATTERN: &str = "This value is not an instant written as the pattern lays one \
                               out:";
const NOT_A_ZONE: &str = "This value is not a time zone:";
const NOT_AN_INSTANT_THERE: &str =
    "This time of day does not name one instant in the zone it is read in:";
const NOT_A_PATTERN_LETTER: &str = "A date and time pattern does not lay out a field under \
                                    this letter:";
const NOT_A_LAYOUT: &str = "A date and time pattern does not lay out an instant this way:";
const NO_UTC: &str = "This evaluation could not read the zone an instant is written in.";
