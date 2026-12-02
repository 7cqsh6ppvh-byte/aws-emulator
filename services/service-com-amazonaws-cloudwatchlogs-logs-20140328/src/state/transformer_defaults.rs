// SPDX-License-Identifier: CC0-1.0

//! The values CloudWatch Logs FILLS IN on a transformer's processors when the request that
//! configured them omitted one, so a read of the transformer reports the configuration the
//! service actually runs rather than only the members the request happened to carry.
//!
//! A `PutTransformer` stores the pipeline it accepted ([`crate::state::TransformerRecord`]),
//! and `GetTransformer` reports what is stored — so the defaults belong to the WRITE: they
//! are materialised once, where the pipeline is accepted, and every later read of that
//! transformer carries them.
//!
//! The members materialised here are the ones a stored processor is observed to carry when
//! the request omitted them: the two characters a `csv` processor reads its columns with, and
//! the OCSF mapping release a `parseToOCSF` processor is parsed under. The other members
//! whose absence the model gives a meaning to — a `dateTimeConverter`'s target format, zones
//! and locale, a `csv`'s column names, a `parseKeyValue`'s delimiters — are read when the
//! pipeline RUNS ([`super::transformer`]) and are not stored: a read of a transformer reports
//! them exactly as absent as the put left them.

use crate::ops::types::Processor;

/// The column separator a `csv` processor reads when the request names none, which the stored
/// processor then carries: `CSV$delimiter` — "The character used to separate each column in
/// the original comma-separated value log event. If you omit this, the processor looks for the
/// comma `,` character as the delimiter."
pub const CSV_DELIMITER: &str = ",";

/// The text qualifier a `csv` processor reads when the request names none, which the stored
/// processor then carries: `CSV$quoteCharacter` — "The character used used as a text qualifier
/// for a single column of data. If you omit this, the double quotation mark `"` character is
/// used."
pub const CSV_QUOTE_CHARACTER: &str = "\"";

/// The pipeline as the service STORES it: `processors` with every default it fills in
/// materialised, which is what a read of the transformer reports.
///
/// Called by every operation that stores a log-group level transformer, so one put and one
/// update materialise the same values.
pub fn stored(processors: Vec<Processor>) -> Vec<Processor> {
    processors.into_iter().map(materialized).collect()
}

/// One processor as the service stores it.
fn materialized(mut processor: Processor) -> Processor {
    if let Some(csv) = processor.csv.as_mut() {
        csv.delimiter
            .get_or_insert_with(|| CSV_DELIMITER.to_string());
        csv.quote_character
            .get_or_insert_with(|| CSV_QUOTE_CHARACTER.to_string());
    }
    if let Some(parse_to_ocsf) = processor.parse_to_ocsf.as_mut() {
        if parse_to_ocsf.mapping_version.is_none() {
            parse_to_ocsf.mapping_version = mapping_release(&parse_to_ocsf.ocsf_version);
        }
    }
    processor
}

/// The OCSF mapping release a `parseToOCSF` processor is parsed under, for the schema version
/// it asks for: `ParseToOCSF$ocsfVersion` is "which version of the OCSF schema to use for the
/// transformed log events" (the model's `OCSFVersion` enum, `V1.1` | `V1.5`) and
/// `ParseToOCSF$mappingVersion` is "the version of the OCSF mapping to use for parsing log
/// data" — the release of the mapping for that schema version, which is the schema version
/// itself at its initial patch level.
///
/// Derived from the requested version rather than from a table of versions, so a schema
/// version the enum gains is mapped the same way; a value naming no `major.minor` schema
/// version maps to no release, and the member stays as absent as the request left it.
fn mapping_release(ocsf_version: &str) -> Option<String> {
    let version = ocsf_version.trim().to_ascii_lowercase();
    let digits = version.strip_prefix('v').unwrap_or(&version);
    let components = digits.split('.').collect::<Vec<&str>>();
    if components.len() < 2
        || components
            .iter()
            .any(|component| component.is_empty() || !component.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    // A schema version names a major and a minor; the mapping release for it adds the patch
    // level a release carries, and one that already names its patch level is that release.
    match components.len() {
        2 => Some(format!("v{digits}.0")),
        _ => Some(format!("v{digits}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schema_version_maps_to_the_release_of_its_mapping() {
        // Both values the model's `OCSFVersion` enum names, and the forms around them.
        let cases = [
            ("V1.1", Some("v1.1.0")),
            ("V1.5", Some("v1.5.0")),
            ("v2.0.3", Some("v2.0.3")),
            ("V9", None),
            ("", None),
            ("latest", None),
        ];
        for (version, expected) in cases {
            let release = mapping_release(version);
            assert_eq!(
                release.as_deref(),
                expected,
                "case {version:?}: expected {expected:?}, got {release:?}"
            );
        }
    }
}
