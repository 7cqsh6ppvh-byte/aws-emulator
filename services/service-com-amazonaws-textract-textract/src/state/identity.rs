// SPDX-License-Identifier: CC0-1.0

//! What an IDENTITY document says, read off the same text every other read path reads.
//!
//! `AnalyzeID` "[a]nalyzes identity documents for relevant information. This information is
//! extracted and returned as IdentityDocumentFields, which records both the normalized field
//! and value of the extracted text. Unlike other Amazon Textract operations, AnalyzeID
//! doesn't return any Geometry data." So this module adds exactly one derivation over the
//! document text [`super::read_content`] produced:
//!
//! * the NORMALIZED FIELDS are the whole catalog an identity document is read for
//!   ([`NORMALIZED_IDENTITY_FIELDS`]) — every one of them is reported for every page, so a
//!   caller reads a field by its own `Type` rather than by searching for it;
//! * the VALUE of each is what the page really says: the labelled lines of the page
//!   ([`super::labelled_split`], the ONE reader of a labelled line, shared with the `FORMS`
//!   KEY/VALUE pairs, the `QUERIES` field index and `AnalyzeExpense`'s summary fields) are
//!   read under the normalized field their label names ([`IDENTITY_FIELD_TYPES`]), and a
//!   field the page shows nothing for carries EMPTY text scored at the floor of the
//!   confidence range ([`NO_DETECTION_CONFIDENCE`]), since a value detection always states
//!   how confidently its text was read;
//! * a date field's value also carries the date it states as a `NormalizedValue`, and a
//!   value stating no date carries none.
//!
//! Nothing here invents a value: a page that labels nothing carries the catalog with every
//! value empty, and a label outside the catalog contributes no value at all. The `Blocks` of
//! an identity document are the blocks of that page — "[i]ndividual word recognition, as
//! returned by document detection" — so `AnalyzeID` and `DetectDocumentText` describe the
//! same text for the same document.

use crate::ops::types::{AnalyzeIDDetections, IdentityDocument, IdentityDocumentField, NormalizedValue};

use super::DocumentContent;

/// The value Textract reports as `AnalyzeIDModelVersion`.
///
/// Beside the other model versions this service reports
/// (`super::DETECT_DOCUMENT_TEXT_MODEL_VERSION`, `super::ANALYZE_DOCUMENT_MODEL_VERSION`):
/// the version of the model that read the document, which is this emulator's one reader.
pub const ANALYZE_ID_MODEL_VERSION: &str = "1.0";

/// Every normalized `IdentityDocumentField.Type` an identity document is read for, in the
/// order they are reported.
///
/// Source: AWS's Textract documentation for `AnalyzeID` — the normalized identity-document
/// field names the Developer Guide lists ("Analyzing Identity Documents"). The WHOLE catalog
/// is reported for every page, each field carrying the value the page shows for it or no
/// value at all, which is what `AnalyzeID` answers a page with: the operation "records both
/// the normalized field and value of the extracted text", so the fields are the catalog's
/// and only the values are the document's.
pub const NORMALIZED_IDENTITY_FIELDS: &[&str] = &[
    "FIRST_NAME",
    "LAST_NAME",
    "MIDDLE_NAME",
    "SUFFIX",
    "CITY_IN_ADDRESS",
    "ZIP_CODE_IN_ADDRESS",
    "STATE_IN_ADDRESS",
    "STATE_NAME",
    "DOCUMENT_NUMBER",
    "EXPIRATION_DATE",
    "DATE_OF_BIRTH",
    "DATE_OF_ISSUE",
    "ID_TYPE",
    "ENDORSEMENTS",
    "VETERAN",
    "RESTRICTIONS",
    "CLASS",
    "ADDRESS",
    "COUNTY",
    "PLACE_OF_BIRTH",
    "MRZ_CODE",
];

/// The normalized field of [`NORMALIZED_IDENTITY_FIELDS`] each recognised label names.
///
/// The left column is the label AS WRITTEN ON THE DOCUMENT, put through
/// [`super::normalize_label`] — the same reading of a label the expense catalogs use, so a
/// label spelled with punctuation, in lower case or across two words keys the same entry;
/// the right column is the normalized field its value is reported under. Listed
/// alphabetically for readability; the lookup is a scan, so the order carries no meaning.
///
/// The ABBREVIATIONS are the ones an identity card prints its fields under — `DL`, `LN`,
/// `FN`, `DOB`, `EXP`, `ISS`, `END`, `RSTR`, `CLS` — from the driver licence and
/// identification card design standard the cards of the United States are set by, which is
/// how a card labels its fields when it does not spell them out.
pub const IDENTITY_FIELD_TYPES: &[(&str, &str)] = &[
    ("ADDRESS", "ADDRESS"),
    ("BIRTH_DATE", "DATE_OF_BIRTH"),
    ("BIRTH_PLACE", "PLACE_OF_BIRTH"),
    ("CITY", "CITY_IN_ADDRESS"),
    ("CLASS", "CLASS"),
    ("CLS", "CLASS"),
    ("COUNTY", "COUNTY"),
    ("DATE_OF_BIRTH", "DATE_OF_BIRTH"),
    ("DATE_OF_EXPIRATION", "EXPIRATION_DATE"),
    ("DATE_OF_ISSUE", "DATE_OF_ISSUE"),
    ("DL", "DOCUMENT_NUMBER"),
    ("DLN", "DOCUMENT_NUMBER"),
    ("DOB", "DATE_OF_BIRTH"),
    ("DOCUMENT_NO", "DOCUMENT_NUMBER"),
    ("DOCUMENT_NUMBER", "DOCUMENT_NUMBER"),
    ("DOCUMENT_TYPE", "ID_TYPE"),
    ("DOC_NO", "DOCUMENT_NUMBER"),
    ("END", "ENDORSEMENTS"),
    ("ENDORSEMENTS", "ENDORSEMENTS"),
    ("EXP", "EXPIRATION_DATE"),
    ("EXPIRATION_DATE", "EXPIRATION_DATE"),
    ("EXPIRES", "EXPIRATION_DATE"),
    ("EXPIRY_DATE", "EXPIRATION_DATE"),
    ("FAMILY_NAME", "LAST_NAME"),
    ("FIRST_NAME", "FIRST_NAME"),
    ("FN", "FIRST_NAME"),
    ("GIVEN_NAME", "FIRST_NAME"),
    ("GIVEN_NAMES", "FIRST_NAME"),
    ("ID_NO", "DOCUMENT_NUMBER"),
    ("ID_NUMBER", "DOCUMENT_NUMBER"),
    ("ID_TYPE", "ID_TYPE"),
    ("ISS", "DATE_OF_ISSUE"),
    ("ISSUED", "DATE_OF_ISSUE"),
    ("ISSUE_DATE", "DATE_OF_ISSUE"),
    ("ISSUING_STATE", "STATE_NAME"),
    ("LAST_NAME", "LAST_NAME"),
    ("LICENSE_NO", "DOCUMENT_NUMBER"),
    ("LICENSE_NUMBER", "DOCUMENT_NUMBER"),
    ("LN", "LAST_NAME"),
    ("MIDDLE_NAME", "MIDDLE_NAME"),
    ("MN", "MIDDLE_NAME"),
    ("MRZ", "MRZ_CODE"),
    ("MRZ_CODE", "MRZ_CODE"),
    ("PASSPORT_NO", "DOCUMENT_NUMBER"),
    ("PASSPORT_NUMBER", "DOCUMENT_NUMBER"),
    ("PLACE_OF_BIRTH", "PLACE_OF_BIRTH"),
    ("POSTAL_CODE", "ZIP_CODE_IN_ADDRESS"),
    ("RESIDENCE_ADDRESS", "ADDRESS"),
    ("REST", "RESTRICTIONS"),
    ("RESTRICTIONS", "RESTRICTIONS"),
    ("RSTR", "RESTRICTIONS"),
    ("STATE", "STATE_IN_ADDRESS"),
    ("STATE_NAME", "STATE_NAME"),
    ("SUFFIX", "SUFFIX"),
    ("SURNAME", "LAST_NAME"),
    ("VET", "VETERAN"),
    ("VETERAN", "VETERAN"),
    ("ZIP", "ZIP_CODE_IN_ADDRESS"),
    ("ZIP_CODE", "ZIP_CODE_IN_ADDRESS"),
];

/// The normalized fields whose value is a DATE, so a value this emulator can read as one
/// carries it as a `NormalizedValue`.
///
/// `NormalizedValue$ValueType` has exactly one value in the model — `DATE`
/// (`smithy_query(query="shape", shape="ValueType")`) — so these are the only fields a
/// normalized value is reported for at all.
pub const IDENTITY_DATE_FIELD_TYPES: &[&str] = &["DATE_OF_BIRTH", "DATE_OF_ISSUE", "EXPIRATION_DATE"];

/// The one `NormalizedValue$ValueType` the model declares.
pub const DATE_VALUE_TYPE: &str = "DATE";

/// The `AnalyzeIDDetections$Confidence` a value detection with no detected text states.
///
/// `Confidence` is "[t]he confidence score of the detected text", targeting `Percent`, whose
/// `@range` is `min 0, max 100` (`smithy_query(query="shape", shape="Percent")`). A value
/// detection is reported for every normalized field of the catalog, including the fields a
/// page shows nothing for, and the score of text that was not read is the FLOOR of that
/// range: no confidence at all, stated as a number inside the modelled range rather than as
/// an absent member.
pub const NO_DETECTION_CONFIDENCE: f32 = 0.0;

/// The value a page SHOWS for one normalized field: the text of it, and the confidence that
/// text's own characters were read with.
struct Detected {
    text: String,
    confidence: f32,
}

/// The normalized field of [`NORMALIZED_IDENTITY_FIELDS`] `label` names, or `None` when it
/// names none of them.
#[must_use]
pub fn identity_field_type(label: &str) -> Option<&'static str> {
    let normalized = super::normalize_label(label);
    IDENTITY_FIELD_TYPES
        .iter()
        .find(|(alias, _)| *alias == normalized)
        .map(|(_, kind)| *kind)
}

/// The `IdentityDocument` for one submitted page of an identity document.
///
/// `content` is the text of THAT page: each entry of `DocumentPages` is read on its own
/// ([`super::read_submitted_document`]) and a synchronous read takes a document of one page
/// ([`super::synchronously_readable`]), so the fields and the blocks below describe the page
/// this identity document stands for and no other. `DocumentIndex` "[d]enotes the placement
/// of a document in the IdentityDocument list", counting from 1, so it is the page's place
/// in `DocumentPages` and is passed in rather than derived here.
///
/// Every normalized field is reported ([`NORMALIZED_IDENTITY_FIELDS`]), carrying the value
/// the page shows for it: the labelled line whose label names that field, read from the text
/// really read off the page, with the confidence its own characters were read with. A field
/// the page shows nothing for carries empty text scored at [`NO_DETECTION_CONFIDENCE`], and
/// a field the page labels TWICE — `DOB` and `Date of Birth` on one page — carries the FIRST
/// of them, since one field is reported once.
#[must_use]
pub fn identity_document(
    key: &str,
    content: &DocumentContent,
    document_index: i32,
) -> IdentityDocument {
    // The value each normalized field is shown with, in the order the page shows them: the
    // page is read ONCE here and the catalog is filled from what it said.
    let mut shown: Vec<(&'static str, Detected)> = Vec::new();
    for (page_index, page_text) in content.pages.iter().enumerate() {
        for line in super::layout_page(key, page_index, page_text, content) {
            let Some(labelled) = super::labelled_split(&line) else {
                continue;
            };
            let Some(kind) = identity_field_type(&labelled.label_text) else {
                continue;
            };
            if shown.iter().any(|(held, _)| *held == kind) {
                continue;
            }
            shown.push((
                kind,
                Detected {
                    text: labelled.value_text.clone(),
                    confidence: super::words_confidence(&line, &labelled.value),
                },
            ));
        }
    }
    let fields = NORMALIZED_IDENTITY_FIELDS
        .iter()
        .map(|kind| {
            let detected = shown
                .iter()
                .find(|(held, _)| held == kind)
                .map(|(_, detected)| detected);
            IdentityDocumentField {
                // The TYPE is the normalized field itself, which the document did not have
                // to spell for it to be reported, so it carries no confidence of its own.
                r#type: Some(AnalyzeIDDetections {
                    text: (*kind).to_string(),
                    normalized_value: None,
                    confidence: None,
                }),
                value_detection: Some(AnalyzeIDDetections {
                    text: detected.map(|detected| detected.text.clone()).unwrap_or_default(),
                    normalized_value: detected
                        .and_then(|detected| normalized_date(kind, &detected.text)),
                    // Every value detection states how confidently its text was read: the
                    // score of the characters this field was read from, and the floor of the
                    // modelled range for a field the page shows nothing for, whose empty
                    // text was read with no confidence at all.
                    confidence: Some(
                        detected.map_or(NO_DETECTION_CONFIDENCE, |detected| detected.confidence),
                    ),
                }),
            }
        })
        .collect();
    IdentityDocument {
        document_index: Some(document_index),
        identity_document_fields: Some(fields),
        // `IdentityDocument$Blocks` is "[i]ndividual word recognition, as returned by
        // document detection", so it is exactly the block set `DetectDocumentText` reports
        // for this page's own content: the default feature set, derived from the same text.
        blocks: Some(super::blocks(
            key,
            content,
            super::FeatureSet::default(),
        )),
    }
}

/// The `NormalizedValue` a field of type `kind` carries for the value `text`, when that
/// field is a date field and `text` really states a date.
///
/// A value whose characters state no date this reader can place carries no normalized value
/// at all: nothing is normalized that was not read.
#[must_use]
pub fn normalized_date(kind: &str, text: &str) -> Option<NormalizedValue> {
    if !IDENTITY_DATE_FIELD_TYPES.contains(&kind) {
        return None;
    }
    Some(NormalizedValue {
        value: Some(iso_8601_date(text)?),
        value_type: Some(DATE_VALUE_TYPE.to_string()),
    })
}

/// The date `text` states, as the ISO 8601 instant a normalized date is reported as
/// (`YYYY-MM-DDTHH:MM:SS`, at the start of that day).
///
/// What this reader decides is the document-specific part: which separator a card prints its
/// dates with (`/`, `-` or `.`) and in which order it writes their fields — the year-first
/// `YYYY-MM-DD`, and the month-first `MM/DD/YYYY` an identity document of the United States,
/// whose fields this operation's catalog names, is written in. Whether the date those fields
/// name EXISTS is the calendar's own question, so it is `chrono`'s: a day no month of that
/// year holds is no date, and the instant is rendered by the same calendar.
/// `None` for characters that state no date at all, so nothing is normalized out of text
/// that does not carry it.
#[must_use]
pub fn iso_8601_date(text: &str) -> Option<String> {
    let parts: Vec<&str> = text.trim().split(['/', '-', '.']).map(str::trim).collect();
    let [first, second, third] = parts[..] else {
        return None;
    };
    if !parts
        .iter()
        .all(|part| !part.is_empty() && part.chars().all(|character| character.is_ascii_digit()))
    {
        return None;
    }
    // A four-digit leading field is the YEAR, which puts the parts in year-month-day order;
    // otherwise the date is written month-first, with its year last.
    let (year, month, day) = if first.len() == 4 {
        (first, second, third)
    } else if third.len() == 4 {
        (third, first, second)
    } else {
        return None;
    };
    let date = ::chrono::NaiveDate::from_ymd_opt(
        year.parse().ok()?,
        month.parse().ok()?,
        day.parse().ok()?,
    )?;
    Some(
        date.and_time(::chrono::NaiveTime::MIN)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a label is read as the normalized field it names, however the document spells
    /// it, and a label the catalog does not name is read as no field at all.
    #[test]
    fn a_label_names_the_normalized_field_of_the_catalog() {
        // (the label as written, the normalized type it names)
        let rows: &[(&str, Option<&str>)] = &[
            ("First Name", Some("FIRST_NAME")),
            ("GIVEN NAMES", Some("FIRST_NAME")),
            ("last-name", Some("LAST_NAME")),
            ("Surname", Some("LAST_NAME")),
            ("DOB", Some("DATE_OF_BIRTH")),
            ("Date of Birth", Some("DATE_OF_BIRTH")),
            // An entry the issue did not cite, from the same catalog.
            ("County", Some("COUNTY")),
            ("MRZ", Some("MRZ_CODE")),
            ("Expires", Some("EXPIRATION_DATE")),
            ("Vendor Name", None),
            ("Total", None),
        ];
        for (label, expected) in rows {
            let read = identity_field_type(label);
            assert_eq!(
                read, *expected,
                "case {label:?}: expected the label to name {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: a date field's value carries the date it states as an ISO 8601 instant, and a
    /// value stating no date carries no normalized value.
    #[test]
    fn a_date_value_is_normalized_to_the_instant_it_states() {
        // (the value as written, the instant it states)
        let rows: &[(&str, Option<&str>)] = &[
            ("01/15/2031", Some("2031-01-15T00:00:00")),
            ("1/5/2031", Some("2031-01-05T00:00:00")),
            ("2031-01-15", Some("2031-01-15T00:00:00")),
            ("12.31.1999", Some("1999-12-31T00:00:00")),
            // A leap day exists in a leap year and nowhere else.
            ("02/29/2024", Some("2024-02-29T00:00:00")),
            ("02/29/2023", None),
            ("02/29/1900", None),
            ("02/29/2000", Some("2000-02-29T00:00:00")),
            ("13/01/2031", None),
            ("04/31/2031", None),
            ("JAN 15 2031", None),
            ("", None),
        ];
        for (value, expected) in rows {
            let read = iso_8601_date(value);
            assert_eq!(
                read.as_deref(),
                *expected,
                "case {value:?}: expected {expected:?}, got {read:?}"
            );
            let normalized = normalized_date("DATE_OF_BIRTH", value);
            assert_eq!(
                normalized.as_ref().and_then(|v| v.value.as_deref()),
                *expected,
                "case {value:?}: the normalized value of a date field must be {expected:?}, \
                 got {normalized:?}"
            );
            assert!(
                normalized_date("DOCUMENT_NUMBER", value).is_none(),
                "case {value:?}: a field that is not a date field carries no normalized \
                 value, got {:?}",
                normalized_date("DOCUMENT_NUMBER", value)
            );
        }
    }
}
