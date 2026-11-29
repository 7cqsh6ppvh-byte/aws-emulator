// SPDX-License-Identifier: CC0-1.0

//! The languages this service translates between, and the codes they are named
//! by.
//!
//! One table answers every question about a language code: whether Amazon
//! Translate translates it at all, which supported code a declared one resolves
//! to, and which code the statistical language detector's own identifier stands
//! for. `ListLanguages`, the two synchronous translate operations, the batch
//! submission and the terminology import all read it, so no two of them can
//! disagree about what this service's languages are.

/// Every language Amazon Translate translates between, as
/// `(language code, detector code)`.
///
/// The first column is the `LanguageCodeString` a request names; its source is
/// the Supported languages table the model links to from
/// `smithy_query shape=TranslateTextRequest member=SourceLanguageCode`
/// (<https://docs.aws.amazon.com/translate/latest/dg/what-is-languages.html>).
/// The second column is the ISO 639-3 code the language detector reports for
/// that same language, and is empty for a regional variant the detector cannot
/// distinguish from its base language (it is never auto-detected, only named).
pub const SUPPORTED_LANGUAGES: &[(&str, &str)] = &[
    ("af", "afr"),
    ("sq", "sqi"),
    ("am", "amh"),
    ("ar", "ara"),
    ("hy", "hye"),
    ("az", "aze"),
    ("bn", "ben"),
    ("bs", "bos"),
    ("bg", "bul"),
    ("ca", "cat"),
    ("zh", "cmn"),
    ("zh-TW", ""),
    ("hr", "hrv"),
    ("cs", "ces"),
    ("da", "dan"),
    ("fa-AF", "prs"),
    ("nl", "nld"),
    ("en", "eng"),
    ("et", "est"),
    ("fa", "pes"),
    ("tl", "tgl"),
    ("fi", "fin"),
    ("fr", "fra"),
    ("fr-CA", ""),
    ("ka", "kat"),
    ("de", "deu"),
    ("el", "ell"),
    ("gu", "guj"),
    ("ht", "hat"),
    ("ha", "hau"),
    ("he", "heb"),
    ("hi", "hin"),
    ("hu", "hun"),
    ("is", "isl"),
    ("id", "ind"),
    ("ga", "gle"),
    ("it", "ita"),
    ("ja", "jpn"),
    ("kn", "kan"),
    ("kk", "kaz"),
    ("ko", "kor"),
    ("lv", "lav"),
    ("lt", "lit"),
    ("mk", "mkd"),
    ("ms", "msa"),
    ("ml", "mal"),
    ("mt", "mlt"),
    ("mr", "mar"),
    ("mn", "mon"),
    ("no", "nob"),
    ("ps", "pus"),
    ("pl", "pol"),
    ("pt", "por"),
    ("pt-PT", ""),
    ("pa", "pan"),
    ("ro", "ron"),
    ("ru", "rus"),
    ("sr", "srp"),
    ("si", "sin"),
    ("sk", "slk"),
    ("sl", "slv"),
    ("so", "som"),
    ("es", "spa"),
    ("es-MX", ""),
    ("sw", "swa"),
    ("sv", "swe"),
    ("ta", "tam"),
    ("te", "tel"),
    ("th", "tha"),
    ("tr", "tur"),
    ("uk", "ukr"),
    ("ur", "urd"),
    ("uz", "uzb"),
    ("vi", "vie"),
    ("cy", "cym"),
];

/// Whether Amazon Translate translates this language at all.
pub fn is_supported_language(code: &str) -> bool {
    SUPPORTED_LANGUAGES.iter().any(|(known, _)| *known == code)
}

/// The language code a terminology file's column or a TMX `xml:lang` names,
/// resolved against [`SUPPORTED_LANGUAGES`].
///
/// A file may carry a regional subtag the service has no separate code for
/// (`en-US`), so the primary subtag is tried second: the column still names a
/// language this service translates.
pub fn canonical_language(declared: &str) -> Option<&'static str> {
    let declared = declared.trim();
    if let Some((code, _)) = SUPPORTED_LANGUAGES
        .iter()
        .find(|(code, _)| code.eq_ignore_ascii_case(declared))
    {
        return Some(code);
    }
    let primary = declared.split('-').next()?;
    SUPPORTED_LANGUAGES
        .iter()
        .find(|(code, _)| code.eq_ignore_ascii_case(primary))
        .map(|(code, _)| *code)
}

/// The `LanguageCodeString` for a language the detector reported, or `None` when
/// Amazon Translate does not translate it.
pub fn language_for_detector_code(detected: &str) -> Option<&'static str> {
    SUPPORTED_LANGUAGES
        .iter()
        .find(|(_, detector)| !detector.is_empty() && *detector == detected)
        .map(|(code, _)| *code)
}
