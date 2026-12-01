// SPDX-License-Identifier: CC0-1.0

//! The DATE/TIME VALUE this engine carries, and the calendar text it is carried as.
//!
//! Every date/time value in this engine is carried as the CALENDAR TEXT of the value it names
//! — which is also what Athena renders such a value as — because the engine under [`super`]
//! (SQLite) has no date/time type of its own. Three readings need the same text to mean the
//! same thing: the typed literal a statement writes a value as ([`super::typed_literals`]),
//! the cast that reads a character value to one of those types ([`super::temporal_casts`]),
//! and the date/time functions of Athena's own SQL library that compute over one
//! ([`super::trino_datetime`]). So the reading and the rendering live here, once, and each of
//! those three uses it.
//!
//! The forms read are the ones Athena's own SQL writes and renders a value of these types as:
//! a calendar day (`2024-03-05`), a time of day (`06:07:08.123`), an instant written as both
//! (`2024-03-05 06:07:08.123`, with the `T` of ISO 8601 taken for the space), and an instant
//! carrying the ZONE it is stated in (`2012-10-31 01:00 UTC`,
//! `2024-03-05 06:07:08 America/Los_Angeles`, `2024-03-05T06:07:08+01:00`). A zone named by
//! the IANA database is resolved through [`::chrono_tz`], so an instant can be re-stated in
//! another zone at that zone's own offset — which is what the standing-time conversions of
//! this library answer.

use ::std::str::FromStr;

use ::chrono::{
    Datelike, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Timelike,
};
use ::chrono_tz::Tz;

use super::ColumnType;

/// How many digits a `TIME` or `TIMESTAMP` value carries after the point at most.
///
/// Source: Athena's data-type reference, whose SQL is Trino's — a `time(p)` and a
/// `timestamp(p)` carry a precision `p` of up to 12 digits, and the precision of a LITERAL is
/// the number of fractional digits it was written with. Text with more digits than that names
/// a value of no such type.
pub(super) const MAX_FRACTIONAL_DIGITS: usize = 12;

/// How many digits after the point a value of these types carries where the TYPE declares no
/// precision of its own.
///
/// Source: Athena's data-type reference, whose SQL is Trino's — `timestamp` and `time` written
/// without a precision are `timestamp(3)` and `time(3)`, so a cast to one, and a reading whose
/// signature answers one, carries three digits after the point. A LITERAL's precision is not
/// this: it is the digits that literal's own text was written with.
pub(super) const DEFAULT_FRACTIONAL_DIGITS: usize = 3;

/// How many digits a NANOSECOND count has, which is the field the calendar holds a fraction of
/// a second in.
const NANOSECOND_DIGITS: usize = 9;

/// The separator between the calendar day and the time of day of an instant: Trino's own
/// date-time literal takes the space and the `T` of ISO 8601 alike.
const TIMESTAMP_SEPARATORS: [char; 2] = [' ', 'T'];

/// The date/time types a value of which is read here, each under the name Athena's own result
/// metadata reports it by.
///
/// Source: Athena's data-type reference — `date` is a calendar day, `time` a time of day,
/// `timestamp` an instant written as a day and a time of day, and `timestamp with time zone`
/// that instant together with the zone it is stated in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A calendar day.
    Date,
    /// A time of day.
    Time,
    /// A calendar day with a time of day.
    Timestamp,
    /// The same, together with the zone it is stated in.
    ZonedTimestamp,
}

impl Kind {
    /// Every type read here, in the order a text of an unknown type is tried against them:
    /// most specific first, so an instant stating a zone is not read as one stating none.
    const EVERY: [Self; 4] = [
        Self::ZonedTimestamp,
        Self::Timestamp,
        Self::Date,
        Self::Time,
    ];

    /// The name a result set and a refusal name this type by.
    pub(super) fn named(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Time => "time",
            Self::Timestamp => "timestamp",
            Self::ZonedTimestamp => "timestamp with time zone",
        }
    }

    /// The same, read back off the name a rewriting wrote into a statement.
    pub(super) fn by_name(named: &str) -> Option<Self> {
        Self::EVERY
            .into_iter()
            .find(|target| target.named() == named)
    }

    /// The type a result set reports for a column a value of this type stands in.
    pub(super) fn reported(self) -> ColumnType {
        match self {
            Self::Date => ColumnType::Date,
            Self::Time => ColumnType::Time,
            Self::Timestamp => ColumnType::Timestamp,
            Self::ZonedTimestamp => ColumnType::ZonedTimestamp,
        }
    }

    /// The VALUE `text` names at this type, as the calendar text Athena renders it as — and
    /// `None` where it names no value of this type at all.
    ///
    /// `digits` is how many digits after the point the value is rendered with; `None` renders
    /// it with the digits its own text carried, which is the precision a LITERAL has.
    pub(super) fn value_of(self, text: &str, digits: Option<usize>) -> Option<String> {
        Some(self.read(text)?.rendered(digits))
    }

    /// The MOMENT `text` names at this type, and `None` where it names no value of it.
    pub(super) fn read(self, text: &str) -> Option<Moment> {
        let text = text.trim();
        match self {
            Self::Date => {
                let day = calendar_day(text)?;
                Some(Moment {
                    at: day.and_time(NaiveTime::MIN),
                    zone: None,
                    fraction: String::new(),
                    kind: self,
                })
            }
            // A time of day carries no zone here: a zoned time is a value this engine holds
            // no standing time for, so the whole text has to read as a time of day.
            Self::Time => {
                let (base, fraction, nanos) = split_fraction(text)?;
                let time = time_of_day(base)?.with_nanosecond(nanos)?;
                Some(Moment {
                    at: epoch_day().and_time(time),
                    zone: None,
                    fraction: fraction.to_string(),
                    kind: self,
                })
            }
            Self::Timestamp | Self::ZonedTimestamp => {
                let (rest, zone) = split_zone(text);
                // A text stating a zone names no unzoned instant, and one stating none names
                // no zoned instant: the two forms are told apart by the text itself.
                if zone.is_some() != matches!(self, Self::ZonedTimestamp) {
                    return None;
                }
                let (base, fraction, nanos) = split_fraction(rest.trim_end())?;
                let (day, time) = base
                    .split_once(TIMESTAMP_SEPARATORS)
                    .map(|(day, time)| (day.trim_end(), time.trim_start()))?;
                let day = calendar_day(day)?;
                let time = time_of_day(time)?.with_nanosecond(nanos)?;
                Some(Moment {
                    at: day.and_time(time),
                    zone,
                    fraction: fraction.to_string(),
                    kind: self,
                })
            }
        }
    }
}

/// The day a time of day alone stands on, which no rendering of a `time` writes: the epoch, so
/// arithmetic over a time of day is arithmetic inside one calendar day.
fn epoch_day() -> NaiveDate {
    NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or(NaiveDate::MIN)
}

/// One date/time value, read off the calendar text it is carried as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Moment {
    /// The calendar fields the text stated, in the zone it stated them in.
    pub(super) at: NaiveDateTime,
    /// The zone the text stated, for a value that carries one.
    pub(super) zone: Option<Zone>,
    /// The digits after the point the text carried, exactly as it wrote them — which is the
    /// value's own precision, and which the calendar fields cannot hold past the nine digits a
    /// nanosecond count has.
    fraction: String,
    /// Which of the date/time types the text reads as.
    pub(super) kind: Kind,
}

impl Moment {
    /// How many digits after the point this value's own text carried, which is its precision.
    pub(super) fn digits(&self) -> usize {
        self.fraction.len()
    }

    /// This value as the calendar text Athena renders it as, with `digits` digits after the
    /// point — or, for `None`, the digits its own text carried.
    pub(super) fn rendered(&self, digits: Option<usize>) -> String {
        let held = digits.unwrap_or_else(|| self.digits());
        match self.kind {
            Kind::Date => rendered_day(self.at.date()),
            Kind::Time => format!("{}{}", rendered_time(self.at.time()), self.fraction(held)),
            Kind::Timestamp => format!(
                "{} {}{}",
                rendered_day(self.at.date()),
                rendered_time(self.at.time()),
                self.fraction(held)
            ),
            Kind::ZonedTimestamp => format!(
                "{} {}{} {}",
                rendered_day(self.at.date()),
                rendered_time(self.at.time()),
                self.fraction(held),
                self.zone
                    .map_or_else(|| Zone::UTC_NAME.to_string(), Zone::named)
            ),
        }
    }

    /// The fraction of a second this value is rendered with at `held` digits: its own digits,
    /// cut to that many or padded out to it with zeros, and nothing at all for no digits.
    ///
    /// The count is held to [`MAX_FRACTIONAL_DIGITS`] whatever it is asked for — no value of
    /// these types carries more — so what this builds is bounded by the type and never by the
    /// number a caller wrote.
    fn fraction(&self, held: usize) -> String {
        if held == 0 {
            return String::new();
        }
        let digits: String = self
            .fraction
            .chars()
            .chain(::std::iter::repeat('0'))
            .take(held.min(MAX_FRACTIONAL_DIGITS))
            .collect();
        format!(".{digits}")
    }

    /// The INSTANT this value names, as the count of nanoseconds since the epoch: the calendar
    /// fields read in the zone they were stated in, or in UTC where the value states none —
    /// the zone every unzoned date/time value in this engine stands in.
    pub(super) fn instant(&self) -> Option<i64> {
        let offset = match self.zone {
            Some(zone) => zone.offset_at(self.at)?,
            None => FixedOffset::east_opt(0)?,
        };
        self.at
            .and_local_timezone(offset)
            .single()?
            .timestamp_nanos_opt()
    }

    /// This value re-stated in `zone`: the SAME instant, with its calendar fields written as
    /// that zone writes them.
    pub(super) fn at_zone(&self, zone: Zone) -> Option<Self> {
        let utc = ::chrono::DateTime::from_timestamp_nanos(self.instant()?).naive_utc();
        Some(Self {
            at: zone.local_of(utc),
            zone: Some(zone),
            fraction: self.fraction.clone(),
            kind: Kind::ZonedTimestamp,
        })
    }

    /// This value with its calendar fields replaced by `at`, which is what a date/time
    /// computation over it answers: the type and the zone are the ones it already had, and the
    /// digits after the point are the new fields' own, at the precision this value carries.
    pub(super) fn with_fields(&self, at: NaiveDateTime) -> Self {
        let all = format!("{:09}", at.nanosecond());
        let fraction: String = all
            .chars()
            .chain(::std::iter::repeat('0'))
            .take(self.digits())
            .collect();
        Self {
            at,
            zone: self.zone,
            fraction,
            kind: self.kind,
        }
    }

    /// This value read as a value of `kind` instead, which is what a conversion between the
    /// date/time types answers: the same calendar fields, reported and rendered as that type.
    pub(super) fn with_kind(&self, kind: Kind) -> Self {
        Self {
            kind,
            ..self.clone()
        }
    }
}

/// The ZONE a date/time value states: a zone of the IANA database, or a fixed offset from UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Zone {
    /// A zone named by the IANA database, whose offset depends on the instant.
    Named(Tz),
    /// A fixed offset from UTC, which a text may state instead of a name.
    Offset(FixedOffset),
}

impl Zone {
    /// The name UTC is written under, which is the zone a value stating none stands in.
    pub(super) const UTC_NAME: &'static str = "UTC";

    /// The zone `text` names, and `None` for text that names none.
    pub(super) fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if let Ok(zone) = Tz::from_str(text) {
            return Some(Self::Named(zone));
        }
        // A `Z` is how ISO 8601 writes no offset at all; an offset is written with a sign and
        // the hours and minutes it stands away from UTC.
        if text.eq_ignore_ascii_case("Z") {
            return FixedOffset::east_opt(0).map(Self::Offset);
        }
        if !text.starts_with('+') && !text.starts_with('-') {
            return None;
        }
        ::chrono::DateTime::parse_from_str(
            &format!("1970-01-01 00:00:00 {text}"),
            "%Y-%m-%d %H:%M:%S %#z",
        )
        .ok()
        .map(|parsed| Self::Offset(*parsed.offset()))
    }

    /// The name this zone is rendered under: a named zone its IANA name, an offset the offset
    /// itself.
    pub(super) fn named(self) -> String {
        match self {
            Self::Named(zone) => zone.name().to_string(),
            Self::Offset(offset) => offset.to_string(),
        }
    }

    /// This zone's offset from UTC at the LOCAL calendar fields `at`, which is what reads those
    /// fields as an instant.
    fn offset_at(self, at: NaiveDateTime) -> Option<FixedOffset> {
        match self {
            // A local time that stands twice names the earlier of the two, and one that stands
            // not at all names no instant.
            Self::Named(zone) => zone
                .from_local_datetime(&at)
                .earliest()
                .map(|moved| *moved.offset())
                .map(|offset| offset.fix()),
            Self::Offset(offset) => Some(offset),
        }
    }

    /// The LOCAL calendar fields this zone writes the instant `utc` as.
    fn local_of(self, utc: NaiveDateTime) -> NaiveDateTime {
        match self {
            Self::Named(zone) => zone.from_utc_datetime(&utc).naive_local(),
            Self::Offset(offset) => offset.from_utc_datetime(&utc).naive_local(),
        }
    }
}

/// The ZONE `text` ends with, split off from the rest of it — `(the rest, the zone)`, with no
/// zone where the text ends with none.
///
/// Three forms end a text with a zone: a name after whitespace (`… 01:00 UTC`), an offset
/// written against the time of day (`…T06:07:08+01:00`), and the `Z` of ISO 8601. The dashes
/// of the calendar day are no offset sign, so an offset is read only past the time of day.
fn split_zone(text: &str) -> (&str, Option<Zone>) {
    let trimmed = text.trim_end();
    if let Some(rest) = trimmed.strip_suffix(['Z', 'z']) {
        if rest.contains(':') {
            if let Some(zone) = Zone::read("Z") {
                return (rest, Some(zone));
            }
        }
    }
    let signed = trimmed
        .char_indices()
        .filter(|(index, character)| *index > 0 && matches!(character, '+' | '-'))
        .map(|(index, _)| index)
        .next_back();
    if let Some(at) = signed {
        if trimmed[..at].contains(':') {
            if let Some(zone) = Zone::read(&trimmed[at..]) {
                return (&trimmed[..at], Some(zone));
            }
        }
    }
    match trimmed.rsplit_once(char::is_whitespace) {
        Some((rest, last)) => Zone::read(last).map_or((trimmed, None), |zone| (rest, Some(zone))),
        None => (trimmed, None),
    }
}

/// The FRACTIONAL digits `text` ends with, split off from the rest of it: the text in front of
/// the point, those digits as they were written, and the nanosecond count they name.
///
/// `None` where the text carries a point that is followed by something other than digits, or
/// by more of them than a value of these types holds ([`MAX_FRACTIONAL_DIGITS`]): both name no
/// value.
fn split_fraction(text: &str) -> Option<(&str, &str, u32)> {
    let Some((base, digits)) = text.rsplit_once('.') else {
        return Some((text, "", 0));
    };
    let held = !digits.is_empty()
        && digits.len() <= MAX_FRACTIONAL_DIGITS
        && digits.chars().all(|digit| digit.is_ascii_digit());
    if !held {
        return None;
    }
    // The digits name a fraction of a second, which the calendar holds as a count of
    // nanoseconds: padded out to nine digits, and cut to nine where more were written.
    let padded: String = digits
        .chars()
        .chain(::std::iter::repeat('0'))
        .take(NANOSECOND_DIGITS)
        .collect();
    Some((base, digits, padded.parse::<u32>().ok()?))
}

/// The calendar day `text` names, read as the year, month and day of a date literal.
fn calendar_day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// The time of day `text` names, with the seconds a literal may leave out taken as none.
///
/// The fraction has already been split off ([`split_fraction`]), so what is read here is the
/// whole-second part alone.
fn time_of_day(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(text, "%H:%M"))
        .ok()
}

/// One calendar day as Athena renders a `date`: the year, month and day, zero-padded.
///
/// Rendered from the day's own parts rather than through a format of the date library, which
/// writes a year outside four digits with a sign in front of it.
fn rendered_day(day: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}", day.year(), day.month(), day.day())
}

/// One time of day as Athena renders the whole-second part of a `time`; see [`rendered_day`].
fn rendered_time(time: NaiveTime) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

/// The MOMENT `text` names, whichever date/time form it is written in — the reading the
/// date/time functions of Athena's library take, because the value one of them is handed is a
/// value of whichever of these types the expression that produced it had.
pub(super) fn read_any(text: &str) -> Option<Moment> {
    Kind::EVERY.into_iter().find_map(|kind| kind.read(text))
}

/// The MOMENT the instant `instant` names \u2014 a count of nanoseconds since the epoch \u2014 as a
/// value of `kind` whose calendar fields are the ones `zone` writes it with, carrying `digits`
/// digits after the point.
///
/// This is how a value this engine computes for ITSELF is built, rather than read off a text: the
/// current instant, and the answer of a calendar computation over another value.
pub(super) fn moment_of(
    instant: i64,
    zone: Option<Zone>,
    kind: Kind,
    digits: usize,
) -> Moment {
    let utc = ::chrono::DateTime::from_timestamp_nanos(instant).naive_utc();
    let at = zone.map_or(utc, |zone| zone.local_of(utc));
    let all = format!("{:09}", at.nanosecond());
    let fraction = all
        .get(..digits.min(NANOSECOND_DIGITS))
        .unwrap_or_default()
        .to_string();
    Moment {
        at,
        zone,
        fraction,
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the calendar text of a date/time value names a value of exactly the type whose
    /// form it is written in, and is rendered back zero-padded at the digits asked for.
    ///
    /// The rows span the four types, the separators and the zone forms a text may be written
    /// with, and the texts that name no value of the type they were read at.
    #[test]
    fn calendar_text_names_a_value_of_the_type_whose_form_it_is_written_in() {
        // (the type name, the text, the digits rendered at, the value it names)
        let cases: Vec<(&str, &str, Option<usize>, Option<&str>)> = vec![
            ("date", "2024-03-05", None, Some("2024-03-05")),
            ("date", "2024-3-5", None, Some("2024-03-05")),
            ("date", "2023-02-29", None, None),
            ("date", "2024-03-05 06:07:08", None, None),
            ("time", "06:07:08", None, Some("06:07:08")),
            ("time", "06:07:08.123", None, Some("06:07:08.123")),
            ("time", "06:07", Some(3), Some("06:07:00.000")),
            ("time", "24:00:00", None, None),
            (
                "timestamp",
                "2024-03-05 06:07:08.123",
                None,
                Some("2024-03-05 06:07:08.123"),
            ),
            (
                "timestamp",
                "2024-03-05T06:07:08",
                Some(3),
                Some("2024-03-05 06:07:08.000"),
            ),
            // A text stating a zone names no UNZONED instant, and one stating none names no
            // zoned instant: the two forms are told apart by the text.
            ("timestamp", "2024-03-05 06:07:08 UTC", None, None),
            ("timestamp with time zone", "2024-03-05 06:07:08", None, None),
            (
                "timestamp with time zone",
                "2012-10-31 01:00 UTC",
                None,
                Some("2012-10-31 01:00:00 UTC"),
            ),
            (
                "timestamp with time zone",
                "2024-03-05 06:07:08 America/Los_Angeles",
                None,
                Some("2024-03-05 06:07:08 America/Los_Angeles"),
            ),
            (
                "timestamp with time zone",
                "2024-03-05T06:07:08+01:00",
                Some(3),
                Some("2024-03-05 06:07:08.000 +01:00"),
            ),
            (
                "timestamp with time zone",
                "2024-03-05T06:07:08Z",
                None,
                Some("2024-03-05 06:07:08 +00:00"),
            ),
            (
                "timestamp with time zone",
                "2024-03-05 06:07:08 Mars/Olympus",
                None,
                None,
            ),
        ];

        for (named, text, digits, expected) in &cases {
            let kind = Kind::by_name(named)
                .unwrap_or_else(|| panic!("case {named:?}: the type must be one read here"));
            let actual = kind.value_of(text, *digits);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case ({named:?}, {text:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: an instant re-stated in another zone names the SAME instant, written as the
    /// calendar fields that zone writes it with.
    ///
    /// The rows differ along the zone converted to, the direction its offset moves the fields,
    /// and whether that zone stands at its daylight or its standard offset at the instant.
    #[test]
    fn an_instant_restated_in_another_zone_names_the_same_instant() {
        // (case, the text, the zone it is re-stated in, the value that names)
        let cases: Vec<(&str, &str, &str, &str)> = vec![
            (
                "the conversion Trino's own reference states",
                "2012-10-31 01:00 UTC",
                "America/Los_Angeles",
                "2012-10-30 18:00:00 America/Los_Angeles",
            ),
            (
                "the same zone at its standard offset, after the daylight change",
                "2012-11-30 01:00 UTC",
                "America/Los_Angeles",
                "2012-11-29 17:00:00 America/Los_Angeles",
            ),
            (
                "a zone ahead of UTC, which moves the day forward",
                "2024-03-05 23:30 UTC",
                "Asia/Tokyo",
                "2024-03-06 08:30:00 Asia/Tokyo",
            ),
            (
                "a fixed offset rather than a named zone",
                "2024-03-05 06:07:08.250 +02:00",
                "UTC",
                "2024-03-05 04:07:08.250 UTC",
            ),
        ];

        for (case, text, zone, expected) in &cases {
            let moment = Kind::ZonedTimestamp
                .read(text)
                .unwrap_or_else(|| panic!("case {case:?}: {text:?} must name a zoned instant"));
            let target = Zone::read(zone)
                .unwrap_or_else(|| panic!("case {case:?}: {zone:?} must name a zone"));
            let actual = moment
                .at_zone(target)
                .map(|moved| moved.rendered(None))
                .unwrap_or_default();
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// A value this engine builds for itself — one no caller's text named — carries the fields
    /// it is given and none of its own.
    #[test]
    fn a_moment_built_from_calendar_fields_renders_those_fields() {
        let moment = Kind::Timestamp
            .read("2024-03-05 06:07:08")
            .expect("the text must name an instant");
        let moved = moment.with_kind(Kind::Date);
        assert_eq!(
            moved.rendered(None),
            "2024-03-05",
            "case a timestamp read as a date: got {:?}",
            moved.rendered(None)
        );
    }

    /// RULE: a text of an unknown date/time type reads as the type whose form it is written
    /// in, which is what the library's own readings are handed.
    #[test]
    fn a_text_of_an_unknown_type_reads_as_the_form_it_is_written_in() {
        // (the text, the type it reads as)
        let cases: Vec<(&str, Option<Kind>)> = vec![
            ("2024-03-05", Some(Kind::Date)),
            ("2024-03-05 06:07:08", Some(Kind::Timestamp)),
            ("2024-03-05 06:07:08.123", Some(Kind::Timestamp)),
            ("2024-03-05 06:07:08 UTC", Some(Kind::ZonedTimestamp)),
            ("06:07:08", Some(Kind::Time)),
            ("not a moment", None),
            ("", None),
        ];

        for (text, expected) in &cases {
            let actual = read_any(text).map(|moment| moment.kind);
            assert_eq!(
                actual, *expected,
                "case {text:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
