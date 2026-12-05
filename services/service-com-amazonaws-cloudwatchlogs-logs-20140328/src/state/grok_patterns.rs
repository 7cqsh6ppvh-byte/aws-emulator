// SPDX-License-Identifier: CC0-1.0

//! The `grok` processor's PATTERN LIBRARY: which pattern names a `matchPattern` may name, how
//! often it may name each of them, and the fields one match of it reads off a log event.
//!
//! A `grok` processor is configured with a `matchPattern` written in the grok pattern language
//! — "`%{PATTERN_NAME:field_name}`" — against the PUBLISHED grok pattern library, so what the
//! processor can name is that library's set of patterns and nothing else, and what one match
//! produces is one field per named capture the pattern states. Both are properties of the
//! grok language rather than of this service, so the library and the matching are the
//! maintained `grok` crate's: this module holds only what CloudWatch Logs adds on top of it —
//! how many times one match pattern may use each pattern, and the values a capture is written
//! into the event as.
//!
//! ## What a put is judged by
//!
//! A match pattern may name at most [`MAX_PATTERNS`] patterns in all, and each of the
//! high-cardinality patterns — the ones whose definition matches a run of arbitrary text, and so
//! cost the most to match — at most [`HIGH_CARDINALITY_PATTERN_USES`] times
//! ([`HIGH_CARDINALITY_PATTERNS`]). A name the library does not define, and a name used past the
//! maximum that applies to it, are both a parameter specified incorrectly, so the put that would
//! store such a transformer is refused and whatever transformer was already stored stays as it
//! was.
//!
//! ## What a match produces
//!
//! A match pattern is matched against the WHOLE of the text it is applied to, so a pattern that
//! describes only part of that text matches nothing and reads no field — what the pattern states
//! is what the field has to hold, not something the field has to contain somewhere.
//!
//! One match adds one field per named capture — `%{PATTERN:field}` writes the matched text at
//! the key path `field`, and a capture carrying a conversion (`%{NUMBER:bytes:int}`) writes it
//! as that type. A pattern the processor names without a field name captures nothing: it only
//! has to match. A named capture that matched no character writes the empty value, which is what
//! it captured, and a field the pattern captures several times holds the LIST of what each of
//! its captures matched.
//!
//! ## What one match costs
//!
//! Bounded by the configuration the put already admitted and by the engine the library is read
//! with. The pattern library is built ONCE for the process, and judging a match pattern resolves
//! at most [`MAX_PATTERNS`] names of a pattern of at most [`MAX_MATCH_PATTERN_CHARS`]
//! characters, whatever the caller wrote. The expression is COMPILED once where the transformer
//! is prepared for a batch ([`crate::state::transformer::Pipeline`]) rather than once per event
//! — a batch carries up to 10,000 of them. Matching itself runs on the workspace's linear-time
//! regular expression engine, so what one match costs is linear in the length of the event's
//! text, whatever pattern the caller wrote.

use serde_json::Value;

/// How many patterns ONE match pattern may name in total, whichever patterns they are.
pub const MAX_PATTERNS: usize = 20;

/// How long one match pattern may be: `Grok$match` is `@length(min: 1, max: 512)`, so a longer
/// one is no match pattern this processor takes. A request's own `matchPattern` is held to this
/// by the modelled constraint before a handler sees it; a transformer configured by an
/// account-level policy DOCUMENT carries the same member without that walk, so [`check`] holds
/// it to the same bound — which is also what bounds the work of judging one document.
pub const MAX_MATCH_PATTERN_CHARS: usize = 512;

/// How many times one match pattern may use one HIGH-CARDINALITY pattern
/// ([`HIGH_CARDINALITY_PATTERNS`]), which is fewer than the total it may name.
pub const HIGH_CARDINALITY_PATTERN_USES: usize = 5;

/// The patterns one match pattern may use only [`HIGH_CARDINALITY_PATTERN_USES`] times rather
/// than as many as [`MAX_PATTERNS`]: the ones defined to match a run of arbitrary text, or an
/// alternation of such runs, which is what makes each additional use of one multiply the work
/// of matching the whole pattern.
///
/// Written out here, as the library spells each name, because which patterns carry the lower
/// limit is a published property of the processor rather than anything derivable from a
/// pattern's definition.
pub const HIGH_CARDINALITY_PATTERNS: &[&str] = &[
    "DATA",
    "GREEDYDATA",
    "GREEDYDATA_MULTILINE",
    "HOST",
    "HOSTPORT",
    "IPORHOST",
    "NOTSPACE",
    "PATH",
    "SPACE",
    "WINPATH",
];

/// The patterns this module DEFINES beside the library's own, each as the grok language writes
/// a definition: a pattern CloudWatch Logs publishes as supported whose definition the pattern
/// library this module reads either does not carry or spells differently, so a match pattern
/// naming one captures what the published definition captures rather than being refused as
/// unsupported or matching without its named parts.
const PUBLISHED_DEFINITIONS: &[(&str, &str)] = &[
    // A host: the hostname form, which is what the published pattern of this name matches.
    ("HOST", "%{HOSTNAME}"),
    // Arbitrary text, newlines included — the multi-line counterpart of `GREEDYDATA`.
    ("GREEDYDATA_MULTILINE", "(.|\n)*"),
    // A host with its port, whose port is a capture of its own: the published definition names
    // `PORT`, so a match pattern that names this pattern reads the port as a field without
    // naming the port itself — the same way `URIHOST` carries its own `port` capture.
    ("HOSTPORT", "%{IPORHOST}:%{POSINT:PORT}"),
    // A path of a Unix-like filesystem or of a request, WITH the query string a request path
    // carries: the published definition matches a path that states parameters, which is what
    // tells it apart from `URIPATH`, the path alone.
    ("UNIXPATH", "%{URIPATH}(?:%{URIPARAM})?"),
];

/// The definitions the library states that this module RESTATES, each matching the same text
/// linearly.
///
/// A grok pattern library is written for a backtracking engine, so some of its definitions
/// state constructs a LINEAR-TIME engine does not take: an atomic group (`(?>…)`), which only
/// tells a backtracking engine not to reconsider what it consumed, and a digit-adjacency
/// look-around, which only keeps an UNANCHORED match from starting or ending inside a longer
/// run of the same characters. Neither changes which text the definition describes once the
/// match pattern is matched against the whole of the text ([`Matcher::of`]), so each is restated
/// here without it — and matching an untrusted log event against a caller's pattern stays linear
/// in the length of that event.
const LINEAR_DEFINITIONS: &[(&str, &str)] = &[
    ("YEAR", r"(?:\d\d){1,2}"),
    ("TIME", "%{HOUR}:%{MINUTE}(?::%{SECOND})"),
    ("IPV4", concat!(
        "(?:(?:[0-1]?[0-9]{1,2}|2[0-4][0-9]|25[0-5])[.]",
        "(?:[0-1]?[0-9]{1,2}|2[0-4][0-9]|25[0-5])[.]",
        "(?:[0-1]?[0-9]{1,2}|2[0-4][0-9]|25[0-5])[.]",
        "(?:[0-1]?[0-9]{1,2}|2[0-4][0-9]|25[0-5]))",
    )),
    ("BASE10NUM", r"(?:[+-]?(?:(?:[0-9]+(?:\.[0-9]+)?)|(?:\.[0-9]+)))"),
    ("BASE16NUM", "(?:[+-]?(?:0x)?(?:[0-9A-Fa-f]+))"),
    (
        "BASE16FLOAT",
        r"\b(?:[+-]?(?:0x)?(?:(?:[0-9A-Fa-f]+(?:\.[0-9A-Fa-f]*)?)|(?:\.[0-9A-Fa-f]+)))\b",
    ),
    ("WINPATH", r"(?:[A-Za-z]+:|\\)(?:\\[^\\?*]*)+"),
    (
        "QUOTEDSTRING",
        r#"(?:"(?:\\.|[^\\"])*"|'(?:\\.|[^\\'])*'|`(?:\\.|[^\\`])*`)"#,
    ),
];

/// The conversions a capture may name after its field name, as the grok language spells them:
/// `%{NUMBER:bytes:int}` writes a number rather than the text it matched.
const CONVERSION_INT: [&str; 3] = ["int", "integer", "long"];
const CONVERSION_FLOAT: [&str; 3] = ["float", "double", "number"];
const CONVERSION_BOOLEAN: [&str; 2] = ["bool", "boolean"];

/// How many times one match pattern may use the pattern `name`, where that pattern carries a
/// limit of its own on top of [`MAX_PATTERNS`].
pub fn pattern_uses_allowed(name: &str) -> Option<usize> {
    HIGH_CARDINALITY_PATTERNS
        .contains(&name)
        .then_some(HIGH_CARDINALITY_PATTERN_USES)
}

/// One `%{...}` reference as a match pattern writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The library pattern it names.
    pub name: String,
    /// The field the matched text is written to, where the reference names one.
    pub field: Option<String>,
    /// The conversion the field is written under, where the reference names one.
    pub conversion: Option<String>,
}

/// Every `%{...}` reference `match_pattern` writes, in the order it writes them.
///
/// A reference is `%{NAME}`, `%{NAME:field}` or `%{NAME:field:conversion}`; text outside one is
/// matched literally and names no pattern. A `%{` that is never closed references nothing.
pub fn references(match_pattern: &str) -> Vec<Reference> {
    let mut found = Vec::new();
    let mut rest = match_pattern;
    while let Some(opened) = rest.find("%{") {
        rest = &rest[opened + 2..];
        let Some(closed) = rest.find('}') else {
            break;
        };
        let body = &rest[..closed];
        rest = &rest[closed + 1..];
        let mut parts = body.split(':');
        let Some(name) = parts.next().map(str::trim).filter(|name| !name.is_empty()) else {
            continue;
        };
        let field = parts.next().map(str::to_string);
        let conversion = parts.next().map(str::to_string);
        found.push(Reference {
            name: name.to_string(),
            field,
            conversion,
        });
    }
    found
}

/// The refusal a transformer TEST answers for a log event whose `grok` processor read no field
/// off it: the match pattern captures nothing from that event, so the configuration does not
/// apply to it and there is no transformed version of it to report.
pub const NO_CAPTURE_MESSAGE: &str = "Grok pattern was unable to capture any fields";

/// The refusal for a match pattern naming a pattern the library does not define. Its one
/// variable part is the name the request wrote, which is the key the library was asked for.
pub fn unknown_pattern_message(name: &str) -> String {
    format!("No definition for key '{name}' found")
}

/// The refusal for a match pattern using one pattern more often than that pattern may be used.
/// Its variable parts are the pattern the request over-used and the limit it carries.
pub fn pattern_uses_message(name: &str, allowed: usize) -> String {
    format!("Pattern '{name}' is used more than the allowed limit of {allowed} times")
}

/// The refusal for a match pattern naming more patterns than one may name at all. Its variable
/// part is that total ([`MAX_PATTERNS`]).
pub fn max_patterns_message() -> String {
    format!("Grok parser supports a maximum of {MAX_PATTERNS} patterns")
}

/// The member a match pattern is carried at, as a refusal of it names the position: both
/// operations that take a transformer carry the pipeline at `transformerConfig`.
const GROK_MATCH_MEMBER: &str = "transformerConfig";

/// The refusal for a match pattern longer than one may be: the sentence this service words
/// EVERY constraint violation with ([`crate::state::validation_message`]), stating the `@length`
/// maximum `Grok$match` declares, so a bound this module judges itself reads exactly as the
/// modelled walk's refusal of the same bound does.
pub fn max_match_pattern_message() -> String {
    super::validation_message(
        GROK_MATCH_MEMBER,
        &format!("Member must have length less than or equal to {MAX_MATCH_PATTERN_CHARS}"),
    )
}

/// Judge the `matchPattern` of a `grok` processor: it is no longer than one may be, it names no
/// more patterns than one match pattern may, no pattern carrying a limit of its own is used past
/// that limit, and every pattern it names is one the library defines. `Err` carries the sentence
/// the refusal states.
///
/// The counts are over the references the match pattern WRITES, which is what a client states
/// and what the limits are published against; a library pattern's own definition is not
/// re-counted through the patterns it is built from.
///
/// The checks that cost nothing but a pass over the pattern come FIRST, and the library is asked
/// only about the DISTINCT names of a match pattern those admitted — so one request resolves at
/// most [`MAX_PATTERNS`] names, however long the text it wrote them in.
pub fn check(match_pattern: &str) -> Result<(), String> {
    if match_pattern.chars().count() > MAX_MATCH_PATTERN_CHARS {
        return Err(max_match_pattern_message());
    }
    let references = references(match_pattern);
    if references.len() > MAX_PATTERNS {
        return Err(max_patterns_message());
    }
    let mut used: Vec<(&str, usize)> = Vec::new();
    for reference in &references {
        let counted = match used
            .iter_mut()
            .find(|(name, _)| *name == reference.name.as_str())
        {
            Some((_, counted)) => {
                *counted += 1;
                *counted
            }
            None => {
                used.push((&reference.name, 1));
                1
            }
        };
        // A pattern the limits treat on its own is refused the moment it is used past its own
        // maximum; every other pattern is bounded only by the total above.
        let over = pattern_uses_allowed(&reference.name).filter(|allowed| counted > *allowed);
        if let Some(allowed) = over {
            return Err(pattern_uses_message(&reference.name, allowed));
        }
    }
    // The names, each asked about once, in the order the match pattern first writes them.
    for (name, _) in used {
        if !defined(name) {
            return Err(unknown_pattern_message(name));
        }
    }
    Ok(())
}

/// Whether the library defines the pattern `name`, asked of the library itself so this module
/// keeps no second list of the patterns grok publishes.
///
/// A pattern name is a word — letters, digits and underscores — so text that is no name at all
/// names no pattern, and the library is asked only about the names it could hold.
pub fn defined(name: &str) -> bool {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return false;
    }
    !matches!(
        library().compile(&format!("%{{{name}}}"), false),
        Err(::grok::Error::DefinitionNotFound(_))
    )
}

/// The pattern library: the patterns grok publishes, with the definitions CloudWatch Logs
/// publishes differently ([`PUBLISHED_DEFINITIONS`]) and the ones restated for the linear-time
/// engine ([`LINEAR_DEFINITIONS`]).
///
/// Built ONCE for the process: the library is the published set of definitions and nothing of
/// any request, so neither resolving a name nor compiling a match pattern may be made to
/// re-parse it.
fn library() -> &'static ::grok::Grok {
    static LIBRARY: ::std::sync::OnceLock<::grok::Grok> = ::std::sync::OnceLock::new();
    LIBRARY.get_or_init(|| {
        let mut library = ::grok::Grok::with_default_patterns();
        for (name, definition) in PUBLISHED_DEFINITIONS.iter().chain(LINEAR_DEFINITIONS) {
            library.add_pattern(*name, *definition);
        }
        library
    })
}

/// What one field's captures matched, each keyed by WHICH of that field's captures it was
/// ([`Matcher::captures`]).
type FieldCaptures = Vec<(usize, String)>;

/// One `matchPattern`, COMPILED: what reads the fields of an event the processor is applied to.
///
/// Compiled once where the transformer is prepared for a batch rather than once per event
/// ([`crate::state::transformer::Pipeline`]), because the expression is a property of the
/// stored processor and a batch carries up to 10,000 events.
#[derive(Debug)]
pub struct Matcher {
    pattern: ::grok::Pattern,
    /// The conversion each field the match pattern names states, where it states one: the
    /// library's own nested captures state none, and a field is written as the text it matched.
    conversions: Vec<(String, String)>,
}

impl Matcher {
    /// The match pattern `match_pattern`, compiled, or `None` for one that does not compile —
    /// which then reads no field off any event.
    pub fn of(match_pattern: &str) -> Option<Self> {
        // A match pattern is matched against the WHOLE text: a pattern that describes only part
        // of what the field holds does not match it, so text carrying more than the pattern
        // states reads no field at all rather than the part of it the pattern happens to cover.
        // Only a capture that names a field produces one, so the patterns a match pattern names
        // without a field name are compiled as plain matches.
        let pattern = library()
            .compile(&format!("^(?:{match_pattern})$"), true)
            .ok()?;
        let conversions = references(match_pattern)
            .into_iter()
            .filter_map(|reference| Some((reference.field?, reference.conversion?)))
            .collect();
        Some(Self {
            pattern,
            conversions,
        })
    }

    /// The fields one match of this pattern over `text` reads: the key path each named capture
    /// writes to, and the value it writes there. Empty for text the pattern does not match; a
    /// capture that matched no character names the empty value, which is what it captured.
    ///
    /// A field name the match pattern captures SEVERAL times — the same pattern used again under
    /// the same name, or a pattern whose own definition carries a named capture used several
    /// times — holds the LIST of what its captures matched, in the order the pattern captures
    /// them, because the field has to hold every one of them and not only the last.
    pub fn captures(&self, text: &str) -> Vec<(String, Value)> {
        let Some(matched) = self.pattern.match_against(text) else {
            return Vec::new();
        };
        // One entry per field name, holding what each of that name's captures matched, keyed by
        // which of them it was.
        let mut found: Vec<(String, FieldCaptures)> = Vec::new();
        for (name, captured) in matched.iter() {
            if name.is_empty() {
                continue;
            }
            let (field, at) = repeated_capture(name);
            match found.iter_mut().find(|(named, _)| named == field) {
                Some((_, captures)) => captures.push((at, captured.to_string())),
                None => found.push((field.to_string(), vec![(at, captured.to_string())])),
            }
        }
        found
            .into_iter()
            .map(|(field, mut captures)| {
                captures.sort_by_key(|(at, _)| *at);
                // A capture is written under the conversion its reference stated, where it
                // stated one.
                let conversion = self
                    .conversions
                    .iter()
                    .find(|(named, _)| *named == field)
                    .map(|(_, conversion)| conversion.as_str());
                let value = match captures.as_slice() {
                    [(_, only)] => converted(only, conversion),
                    several => Value::Array(
                        several
                            .iter()
                            .map(|(_, captured)| converted(captured, conversion))
                            .collect(),
                    ),
                };
                (field, value)
            })
            .collect()
    }
}

/// The field name one capture of a match belongs to, and WHICH of that name's captures it is:
/// the matcher names the second and later captures of one field `field[1]`, `field[2]`, so a
/// field captured several times is read back as the list of its captures
/// ([`Matcher::captures`]).
fn repeated_capture(name: &str) -> (&str, usize) {
    let Some(opened) = name.strip_suffix(']').and_then(|name| name.rfind('[')) else {
        return (name, 0);
    };
    let at = name[opened + 1..name.len() - 1].parse::<usize>();
    match at {
        Ok(at) => (&name[..opened], at),
        Err(_) => (name, 0),
    }
}

/// The value a capture is written into the event as: the text it matched, or that text read as
/// the type the reference's conversion names. Text the conversion cannot read is written as the
/// text it is.
fn converted(captured: &str, conversion: Option<&str>) -> Value {
    let read = |conversion: &str| -> Option<Value> {
        let conversion = conversion.to_ascii_lowercase();
        if CONVERSION_INT.contains(&conversion.as_str()) {
            return captured.trim().parse::<i64>().ok().map(Value::from);
        }
        if CONVERSION_FLOAT.contains(&conversion.as_str()) {
            return captured.trim().parse::<f64>().ok().map(Value::from);
        }
        if CONVERSION_BOOLEAN.contains(&conversion.as_str()) {
            return captured.trim().parse::<bool>().ok().map(Value::from);
        }
        None
    };
    conversion
        .and_then(read)
        .unwrap_or_else(|| Value::String(captured.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_pattern_names_the_patterns_it_writes() {
        let read = references("%{IP:client} - %{WORD} %{NUMBER:bytes:int} %{");
        assert_eq!(
            read,
            vec![
                Reference {
                    name: "IP".to_string(),
                    field: Some("client".to_string()),
                    conversion: None,
                },
                Reference {
                    name: "WORD".to_string(),
                    field: None,
                    conversion: None,
                },
                Reference {
                    name: "NUMBER".to_string(),
                    field: Some("bytes".to_string()),
                    conversion: Some("int".to_string()),
                },
            ],
            "expected the three references the pattern writes, got {read:?}"
        );
    }

    /// One row of the capture table: what it varies, the match pattern, the text matched, and
    /// the fields the match reads.
    type CaptureCase = (
        &'static str,
        &'static str,
        &'static str,
        Vec<(&'static str, Value)>,
    );

    #[test]
    fn a_match_reads_one_field_per_named_capture() {
        let cases: [CaptureCase; 6] = [
            (
                "a severity spelling, an identifier and a converted count",
                "%{LOGLEVEL:severity} %{NOTSPACE:id} %{NUMBER:count:int}",
                "Warning 7a3f 12",
                vec![
                    ("severity", Value::String("Warning".to_string())),
                    ("id", Value::String("7a3f".to_string())),
                    ("count", Value::from(12)),
                ],
            ),
            (
                "a host and its port, captured apart",
                "%{IPORHOST:host}:%{POSINT:port}",
                "db.example.com:5432",
                vec![
                    ("host", Value::String("db.example.com".to_string())),
                    ("port", Value::String("5432".to_string())),
                ],
            ),
            (
                "a capture that matched no character",
                "left%{SPACE:gap}right",
                "leftright",
                vec![("gap", Value::String(String::new()))],
            ),
            (
                "one field captured twice",
                "%{WORD:word} %{WORD:word}",
                "left right",
                vec![(
                    "word",
                    Value::Array(vec![
                        Value::String("left".to_string()),
                        Value::String("right".to_string()),
                    ]),
                )],
            ),
            (
                "text the pattern describes only the beginning of",
                "%{URIPATH:path}",
                "/search?q=logs",
                Vec::new(),
            ),
            (
                "text the pattern does not match",
                "%{UUID:id}",
                "not an identifier",
                Vec::new(),
            ),
        ];
        for (case, match_pattern, text, expected) in cases {
            let matcher = Matcher::of(match_pattern)
                .unwrap_or_else(|| panic!("case {case}: {match_pattern} compiles"));
            let mut read = matcher.captures(text);
            read.sort_by(|left, right| left.0.cmp(&right.0));
            let mut expected: Vec<(String, Value)> = expected
                .into_iter()
                .map(|(field, value)| (field.to_string(), value))
                .collect();
            expected.sort_by(|left, right| left.0.cmp(&right.0));
            assert_eq!(
                read, expected,
                "case {case}: expected {expected:?}, got {read:?}"
            );
        }
    }

    #[test]
    fn a_match_pattern_is_held_to_its_length_its_total_and_each_patterns_own_limit() {
        // (case, the match pattern, the sentence the refusal states, or None when accepted)
        let cases: Vec<(&str, String, Option<String>)> = vec![
            (
                "as many patterns as one may name",
                "%{WORD:w}".repeat(MAX_PATTERNS),
                None,
            ),
            (
                "one pattern past that total",
                "%{WORD:w}".repeat(MAX_PATTERNS + 1),
                Some("Grok parser supports a maximum of 20 patterns".to_string()),
            ),
            (
                "as many uses of a high-cardinality pattern as it allows",
                "%{DATA:d}".repeat(HIGH_CARDINALITY_PATTERN_USES),
                None,
            ),
            (
                "one use of it past that",
                "%{DATA:d}".repeat(HIGH_CARDINALITY_PATTERN_USES + 1),
                Some("Pattern 'DATA' is used more than the allowed limit of 5 times".to_string()),
            ),
            (
                "a pattern the library does not define",
                "%{NOT_A_PATTERN:field}".to_string(),
                Some("No definition for key 'NOT_A_PATTERN' found".to_string()),
            ),
            (
                "as long as a match pattern may be",
                "a".repeat(MAX_MATCH_PATTERN_CHARS),
                None,
            ),
            (
                "one character longer",
                "a".repeat(MAX_MATCH_PATTERN_CHARS + 1),
                Some(max_match_pattern_message()),
            ),
        ];
        for (case, match_pattern, says) in cases {
            let judged = check(&match_pattern);
            assert_eq!(
                judged.as_ref().err().cloned(),
                says,
                "case {case}: expected {says:?}, got {judged:?}"
            );
        }
    }

    #[test]
    fn the_library_defines_the_patterns_grok_publishes_and_no_others() {
        for name in ["DATA", "NOTSPACE", "SYSLOGTIMESTAMP", "UUID"] {
            assert!(
                defined(name),
                "case {name}: the library defines the pattern, got undefined"
            );
        }
        for name in ["NOT_A_PATTERN", "data", "", "%"] {
            assert!(
                !defined(name),
                "case {name:?}: the library defines no such pattern, got defined"
            );
        }
    }
}
