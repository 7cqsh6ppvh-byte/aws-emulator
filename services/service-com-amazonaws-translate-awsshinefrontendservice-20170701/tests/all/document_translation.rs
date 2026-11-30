// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `TranslateDocument`: the document a translation
//! answers with, in each format a document may arrive in, and the rules a
//! document translation is refused by.
//!
//! Every test drives the service the way the router does, through the harness
//! `terminology_lifecycle` already builds (`router`, `call`, `error_code`,
//! `message`, `import`), so the wire protocol (`awsJson1_1`, with the document
//! content as a base64 blob), the boundary constraint validation and the
//! handlers are all exercised.
//!
//! Each test asserts a RULE over a set of inputs rather than one recorded
//! request: every content type the model documents, both directions of the
//! pivot language and the pairs outside it, the detection of the source
//! language from documents in several languages, the settings a document
//! translation can and cannot apply, and the document limit on both sides.

use std::io::{Cursor, Read, Write};

use serde_json::{json, Value};

use crate::terminology_lifecycle::{
    call, error_code, import, message, number_at, router, string_at, ACCOUNT, EN_FR_CSV,
};

/// Unformatted text (`smithy_query shape=Document member=ContentType`).
pub(crate) const CONTENT_TYPE_PLAIN: &str = "text/plain";

/// HTML content (same member).
pub(crate) const CONTENT_TYPE_HTML: &str = "text/html";

/// A Word document (same member).
pub(crate) const CONTENT_TYPE_WORD: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

/// The documented size limit on one synchronous translation's document, in
/// BYTES: "The document size must not exceed 100 KB"
/// (`smithy_query shape=TranslateDocumentRequest member=Document`).
const MAX_DOCUMENT_BYTES: usize = 100 * 1024;

/// A paragraph of English, long enough for the statistical detector the service
/// resolves `auto` with to place it.
pub(crate) const ENGLISH_TEXT: &str = "The quick brown fox jumps over the lazy dog while the \
                                      gardener waters the roses in the early morning light.";

/// The same, in French.
pub(crate) const FRENCH_TEXT: &str = "Le rapide renard brun saute par-dessus le chien paresseux \
                                     pendant que le jardinier arrose les roses tôt le matin.";

/// The name the tests import [`EN_FR_CSV`] under.
const TERMS: &str = "doc-terms";

/// A document's content as `awsJson1_1` carries a blob, using the codec the
/// wire serializer itself uses (`aws_smithy_types::base64`).
fn blob(content: &[u8]) -> String {
    aws_smithy_types::base64::encode(content)
}

pub(crate) fn document_body(
    content: &[u8],
    content_type: &str,
    source: &str,
    target: &str,
    terminologies: &[&str],
) -> Value {
    let mut body = json!({
        "Document": {"Content": blob(content), "ContentType": content_type},
        "SourceLanguageCode": source,
        "TargetLanguageCode": target,
    });
    if !terminologies.is_empty() {
        body["TerminologyNames"] = json!(terminologies);
    }
    body
}

/// The bytes of the document a translation answered with.
fn translated_document(body: &Value) -> Vec<u8> {
    aws_smithy_types::base64::decode(string_at(body, "/TranslatedDocument/Content"))
        .expect("the answer carries the translated document as a base64 blob")
}

/// The translated document as text, for the formats whose content is text.
fn translated_text(body: &Value) -> String {
    String::from_utf8(translated_document(body))
        .expect("a text document's translation is UTF-8 text")
}

/// The text this service answers a translation of `source_text` with.
///
/// No translation model runs in this emulator, so the answer says so and then
/// states the facts of the request that was served — the size of the text and
/// the resolved pair — and the terms of the custom terminology the request named
/// that occur in that text, which are the one real translation the emulator
/// holds. The request's own words are never answered back, which is what each
/// row below checks the wire answer against.
pub(crate) fn untranslated(
    source_text: &str,
    source: &str,
    target: &str,
    terminology: Option<&str>,
    applied: &[(&str, &str)],
) -> String {
    let mut text = format!(
        "No translation model runs in this emulator. The {} character(s) of {source} text \
         this request carried were not translated into {target}.",
        source_text.chars().count()
    );
    if let Some(name) = terminology.filter(|_| !applied.is_empty()) {
        text.push_str(&format!(
            " The custom terminology {name} translates {} term(s) of this text:",
            applied.len()
        ));
        for (from, into) in applied {
            text.push_str(&format!(" {from} -> {into};"));
        }
    }
    text
}

/// The tags of a markup document, in the order they occur, which is the markup
/// a translation has to leave exactly as it found it.
pub(crate) fn tags(document: &str) -> Vec<String> {
    document
        .split('<')
        .skip(1)
        .filter_map(|rest| rest.split_once('>').map(|(tag, _)| format!("<{tag}>")))
        .collect()
}

/// The `[Content_Types].xml` part of a minimal Office Open XML package, which
/// carries no run text and so is copied through unchanged.
const CONTENT_TYPES_PART: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"xml\" ContentType=\"application/xml\"/></Types>";

/// The `word/document.xml` part carrying `paragraphs`, one run each: inside a
/// Word document the run text (`w:t`) is the document's own text.
fn word_document_part(paragraphs: &[&str]) -> String {
    let body: String = paragraphs
        .iter()
        .map(|text| format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>"))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:body>{body}</w:body></w:document>"
    )
}

/// A Word document carrying `paragraphs`, as a real Office Open XML package:
/// the archive format is the `zip` crate's, here and in the handler that reads
/// it back.
pub(crate) fn word_document(paragraphs: &[&str]) -> Vec<u8> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for (name, part) in [
            ("[Content_Types].xml", CONTENT_TYPES_PART.to_string()),
            ("word/document.xml", word_document_part(paragraphs)),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .expect("the part starts");
            writer
                .write_all(part.as_bytes())
                .expect("the part is written");
        }
        writer.finish().expect("the package is written");
    }
    buffer.into_inner()
}

/// One part of a package, as text.
fn package_part(package: &[u8], name: &str) -> String {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(package)).expect("the answer is a readable package");
    let mut part = archive
        .by_name(name)
        .unwrap_or_else(|error| panic!("the package carries {name}: {error}"));
    let mut text = String::new();
    part.read_to_string(&mut text).expect("the part is text");
    text
}

/// The document a translation answers with is in the format the request's
/// document was in: the text of unformatted text is answered whole, an HTML
/// document keeps its markup and only the text in its elements is answered, and
/// a Word document comes back as a package of the same parts with its run text
/// answered.
///
/// The rows span every content type the model documents, and inside HTML the
/// forms that decide WHICH text is the document's own: indentation between
/// elements (which carries no text and comes back as it came), a script
/// element, and entity references both XML and HTML declare.
#[tokio::test]
async fn a_document_is_translated_in_the_format_it_arrived_in() {
    struct Row {
        case: &'static str,
        content_type: &'static str,
        content: Vec<u8>,
        /// The document the translation must answer with, as text.
        expected: String,
        /// The terms the answer must report as applied.
        applied: Value,
    }

    let hello_world = untranslated("hello world", "en", "fr", Some(TERMS), &[("hello", "bonjour")]);
    let goodbye = untranslated("goodbye", "en", "fr", Some(TERMS), &[("goodbye", "au revoir")]);
    let hello = untranslated("hello", "en", "fr", Some(TERMS), &[("hello", "bonjour")]);
    // An entity reference splits a text node in two, so each of the two halves
    // is answered on its own and the reference between them is written back as
    // it came.
    let before_entity = untranslated("hello ", "en", "fr", Some(TERMS), &[("hello", "bonjour")]);
    let after_entity = untranslated(
        " goodbye",
        "en",
        "fr",
        Some(TERMS),
        &[("goodbye", "au revoir")],
    );
    let before_html_entity = untranslated("hello", "en", "fr", Some(TERMS), &[("hello", "bonjour")]);
    let after_html_entity = untranslated(
        "goodbye",
        "en",
        "fr",
        Some(TERMS),
        &[("goodbye", "au revoir")],
    );

    let rows = vec![
        Row {
            case: "unformatted text",
            content_type: CONTENT_TYPE_PLAIN,
            content: b"hello world".to_vec(),
            expected: hello_world.clone(),
            applied: json!([{
                "Name": TERMS,
                "Terms": [{"SourceText": "hello", "TargetText": "bonjour"}],
            }]),
        },
        Row {
            case: "unformatted text carrying no stored term",
            content_type: CONTENT_TYPE_PLAIN,
            content: b"a sentence of plain text".to_vec(),
            expected: untranslated("a sentence of plain text", "en", "fr", Some(TERMS), &[]),
            applied: Value::Null,
        },
        Row {
            case: "an HTML document",
            content_type: CONTENT_TYPE_HTML,
            content: b"<html><body><p>hello world</p></body></html>".to_vec(),
            expected: format!("<html><body><p>{hello_world}</p></body></html>"),
            applied: json!([{
                "Name": TERMS,
                "Terms": [{"SourceText": "hello", "TargetText": "bonjour"}],
            }]),
        },
        Row {
            case: "an indented HTML document of two paragraphs",
            content_type: CONTENT_TYPE_HTML,
            content: b"<html>\n  <body>\n    <p>hello world</p>\n    <p>goodbye</p>\n  </body>\n</html>"
                .to_vec(),
            expected: format!(
                "<html>\n  <body>\n    <p>{hello_world}</p>\n    <p>{goodbye}</p>\n  </body>\n</html>"
            ),
            applied: json!([{
                "Name": TERMS,
                "Terms": [
                    {"SourceText": "hello", "TargetText": "bonjour"},
                    {"SourceText": "goodbye", "TargetText": "au revoir"},
                ],
            }]),
        },
        Row {
            case: "an HTML document carrying a script",
            content_type: CONTENT_TYPE_HTML,
            content: b"<html><body><p>hello</p><script>var hello = 1;</script></body></html>"
                .to_vec(),
            expected: format!(
                "<html><body><p>{hello}</p><script>var hello = 1;</script></body></html>"
            ),
            applied: json!([{
                "Name": TERMS,
                "Terms": [{"SourceText": "hello", "TargetText": "bonjour"}],
            }]),
        },
        Row {
            case: "an HTML document carrying an XML entity reference",
            content_type: CONTENT_TYPE_HTML,
            content: b"<p>hello &amp; goodbye</p>".to_vec(),
            expected: format!("<p>{before_entity}&amp;{after_entity}</p>"),
            applied: json!([{
                "Name": TERMS,
                "Terms": [
                    {"SourceText": "hello", "TargetText": "bonjour"},
                    {"SourceText": "goodbye", "TargetText": "au revoir"},
                ],
            }]),
        },
        Row {
            case: "an HTML document carrying an entity only HTML declares",
            content_type: CONTENT_TYPE_HTML,
            content: b"<p>hello&nbsp;goodbye</p>".to_vec(),
            expected: format!("<p>{before_html_entity}&nbsp;{after_html_entity}</p>"),
            applied: json!([{
                "Name": TERMS,
                "Terms": [
                    {"SourceText": "hello", "TargetText": "bonjour"},
                    {"SourceText": "goodbye", "TargetText": "au revoir"},
                ],
            }]),
        },
    ];

    let router = router();
    let (status, imported) = import(&router, TERMS, EN_FR_CSV, "CSV", Some("UNI")).await;
    assert_eq!(status, 200, "ImportTerminology answered {imported}");

    for row in &rows {
        let (status, answered) = call(
            &router,
            "TranslateDocument",
            &document_body(&row.content, row.content_type, "en", "fr", &[TERMS]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: TranslateDocument answered {answered}",
            row.case
        );
        let translated = translated_text(&answered);
        assert_eq!(
            translated, row.expected,
            "case {:?}: expected {:?}, got {translated:?}",
            row.case, row.expected
        );
        assert_eq!(
            answered.get("AppliedTerminologies"),
            row.applied.as_array().map(|_| &row.applied),
            "case {:?}: the answer must report the terms that matched, got {answered}",
            row.case
        );
        assert_eq!(
            string_at(&answered, "/SourceLanguageCode"),
            "en",
            "case {:?}: got {answered}",
            row.case
        );
        assert_eq!(
            string_at(&answered, "/TargetLanguageCode"),
            "fr",
            "case {:?}: got {answered}",
            row.case
        );
    }

    // A Word document is the same rule over a package: the answer is a package
    // of the same parts, its run text translated and every other part the
    // bytes it came in as.
    let document = word_document(&["hello world", "goodbye"]);
    let (status, answered) = call(
        &router,
        "TranslateDocument",
        &document_body(&document, CONTENT_TYPE_WORD, "en", "fr", &[TERMS]),
    )
    .await;
    assert_eq!(status, 200, "TranslateDocument answered {answered}");
    let package = translated_document(&answered);
    assert_eq!(
        package_part(&package, "word/document.xml"),
        word_document_part(&[&hello_world, &goodbye]),
        "the run text must be translated in place, got {answered}"
    );
    assert_eq!(
        package_part(&package, "[Content_Types].xml"),
        CONTENT_TYPES_PART,
        "a part carrying no run text must come back as it went in, got {answered}"
    );
    assert_eq!(
        answered.pointer("/AppliedTerminologies"),
        Some(&json!([{
            "Name": TERMS,
            "Terms": [
                {"SourceText": "hello", "TargetText": "bonjour"},
                {"SourceText": "goodbye", "TargetText": "au revoir"},
            ],
        }])),
        "got {answered}"
    );
}

/// One text translates the same way whether it arrives as text or inside a
/// plain-text document: both operations resolve the same stored terminology and
/// apply the same transform, so the document path is not a second translation
/// rule.
#[tokio::test]
async fn a_plain_text_document_translates_as_the_same_text_does() {
    let router = router();
    let (status, imported) = import(&router, TERMS, EN_FR_CSV, "CSV", Some("UNI")).await;
    assert_eq!(status, 200, "ImportTerminology answered {imported}");

    for case in [
        "hello world",
        "goodbye",
        "hello and goodbye, in one sentence",
        "nothing stored matches this sentence",
    ] {
        let (status, as_text) = call(
            &router,
            "TranslateText",
            &json!({
                "Text": case,
                "SourceLanguageCode": "en",
                "TargetLanguageCode": "fr",
                "TerminologyNames": [TERMS],
            }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: TranslateText answered {as_text}");
        let (status, as_document) = call(
            &router,
            "TranslateDocument",
            &document_body(case.as_bytes(), CONTENT_TYPE_PLAIN, "en", "fr", &[TERMS]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: TranslateDocument answered {as_document}"
        );
        let document = translated_text(&as_document);
        assert_eq!(
            document,
            string_at(&as_text, "/TranslatedText"),
            "case {case:?}: the document must carry the translation of that text, got \
             {document:?}"
        );
        assert_eq!(
            as_document.get("AppliedTerminologies"),
            as_text.get("AppliedTerminologies"),
            "case {case:?}: both paths report the same applied terms, got {as_document}"
        );
    }
}

/// A document translation is from English into a supported language or from a
/// supported language into English, so a pair with English on neither side — and
/// a pair naming a language this service does not translate, or one language
/// twice — is refused with the modelled pair error, which names the pair in its
/// message and in its own members.
#[tokio::test]
async fn a_document_translation_has_english_on_one_side_of_its_pair() {
    struct Row {
        case: &'static str,
        source: &'static str,
        target: &'static str,
        status: u16,
    }

    let rows = [
        Row {
            case: "English into a supported language",
            source: "en",
            target: "fr",
            status: 200,
        },
        Row {
            case: "a supported language into English",
            source: "de",
            target: "en",
            status: 200,
        },
        Row {
            case: "English into a regional variant",
            source: "en",
            target: "pt-PT",
            status: 200,
        },
        Row {
            case: "a regional variant into English",
            source: "zh-TW",
            target: "en",
            status: 200,
        },
        Row {
            case: "two supported languages, neither English",
            source: "fr",
            target: "de",
            status: 400,
        },
        Row {
            case: "English into English",
            source: "en",
            target: "en",
            status: 400,
        },
        Row {
            case: "a language this service does not translate, into English",
            source: "xh",
            target: "en",
            status: 400,
        },
        Row {
            case: "English into a language this service does not translate",
            source: "en",
            target: "xh",
            status: 400,
        },
    ];

    let router = router();
    for row in &rows {
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(
                ENGLISH_TEXT.as_bytes(),
                CONTENT_TYPE_PLAIN,
                row.source,
                row.target,
                &[],
            ),
        )
        .await;
        assert_eq!(
            status, row.status,
            "case {:?}: expected HTTP {}, got {status} {body}",
            row.case, row.status
        );
        if row.status != 200 {
            assert_eq!(
                error_code(&body),
                "UnsupportedLanguagePairException",
                "case {:?}: got {body}",
                row.case
            );
            assert_eq!(
                message(&body),
                format!(
                    "Unsupported language pair: {} to {}.",
                    row.source, row.target
                ),
                "case {:?}: the refusal names the pair it rejected, got {body}",
                row.case
            );
            assert_eq!(
                string_at(&body, "/SourceLanguageCode"),
                row.source,
                "case {:?}: got {body}",
                row.case
            );
            assert_eq!(
                string_at(&body, "/TargetLanguageCode"),
                row.target,
                "case {:?}: got {body}",
                row.case
            );
        }
    }
}

/// The refusal every document format outside the documented three is answered
/// with: one fixed sentence, carrying nothing of the request.
const UNSUPPORTED_CONTENT_TYPE_MESSAGE: &str = "The provided ContentType is not supported.";

/// A document is translated in one of the three formats the model documents,
/// whatever case its media type is written in; any other format is refused as
/// an invalid request, with the one fixed sentence for that rejection whatever
/// format was declared.
#[tokio::test]
async fn only_the_documented_content_types_are_translated() {
    // The accepted formats are the three `smithy_query shape=Document
    // member=ContentType` documents; the rejected rows are media types outside
    // that set, each a different shape of value (a document format, another
    // markup type, a structured data format, another Office Open XML package,
    // a binary type).
    let rows: [(&str, &str, u16); 10] = [
        ("unformatted text", CONTENT_TYPE_PLAIN, 200),
        ("HTML", CONTENT_TYPE_HTML, 200),
        ("a Word document", CONTENT_TYPE_WORD, 200),
        ("a media type in upper case", "TEXT/PLAIN", 200),
        ("a document format of its own", "application/pdf", 400),
        ("another text format", "text/xml", 400),
        ("an image", "image/png", 400),
        ("a structured data format", "application/json", 400),
        (
            "a spreadsheet in the same package format as Word",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            400,
        ),
        ("an unnamed binary", "application/octet-stream", 400),
    ];

    let router = router();
    for (case, content_type, expected) in rows {
        let content = if content_type == CONTENT_TYPE_WORD {
            word_document(&["hello world"])
        } else {
            b"hello world".to_vec()
        };
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(&content, content_type, "en", "fr", &[]),
        )
        .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected}, got {status} {body}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&body),
                "InvalidRequestException",
                "case {case:?}: got {body}"
            );
            assert_eq!(
                message(&body),
                UNSUPPORTED_CONTENT_TYPE_MESSAGE,
                "case {case:?}: expected the fixed unsupported-content-type sentence, \
                 got {body}"
            );
            assert!(
                !message(&body).contains(content_type)
                    && !message(&body).contains(CONTENT_TYPE_PLAIN)
                    && !message(&body).contains(CONTENT_TYPE_HTML)
                    && !message(&body).contains(CONTENT_TYPE_WORD),
                "case {case:?}: the refusal interpolates no media type, got {:?}",
                message(&body)
            );
        }
    }
}

/// Content that is not the format its content type declares is an invalid
/// request, not a translation of whatever bytes it carried.
#[tokio::test]
async fn content_that_is_not_its_declared_format_is_refused() {
    let rows: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "text that is not UTF-8",
            CONTENT_TYPE_PLAIN,
            vec![0x68, 0x69, 0xff, 0xfe],
        ),
        (
            "a Word content type over text",
            CONTENT_TYPE_WORD,
            b"hello world".to_vec(),
        ),
        (
            "a Word content type over a truncated package",
            CONTENT_TYPE_WORD,
            word_document(&["hello world"])[..20].to_vec(),
        ),
    ];

    let router = router();
    for (case, content_type, content) in &rows {
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(content, content_type, "en", "fr", &[]),
        )
        .await;
        assert_eq!(status, 400, "case {case:?}: TranslateDocument answered {body}");
        assert_eq!(
            error_code(&body),
            "InvalidRequestException",
            "case {case:?}: got {body}"
        );
        assert!(
            message(&body).starts_with(&format!(
                "The document content is not valid {content_type} content ("
            )),
            "case {case:?}: the refusal must name the format it could not read, got {body}"
        );
    }
}

/// `auto` asks the service to determine the source language of the document, so
/// the code the answer reports is computed from the document's own text — the
/// text a translation would translate, not the markup or the package around it
/// — and the same document always resolves the same way.
#[tokio::test]
async fn the_source_language_of_a_document_is_detected_from_its_text() {
    let rows: Vec<(&str, &str, Vec<u8>, &str, &str)> = vec![
        (
            "an English plain-text document",
            CONTENT_TYPE_PLAIN,
            ENGLISH_TEXT.as_bytes().to_vec(),
            "fr",
            "en",
        ),
        (
            "a French plain-text document",
            CONTENT_TYPE_PLAIN,
            FRENCH_TEXT.as_bytes().to_vec(),
            "en",
            "fr",
        ),
        (
            "a French HTML document, whose markup is not its text",
            CONTENT_TYPE_HTML,
            format!("<html><body><p>{FRENCH_TEXT}</p></body></html>")
                .into_bytes(),
            "en",
            "fr",
        ),
        (
            "a French Word document",
            CONTENT_TYPE_WORD,
            word_document(&[FRENCH_TEXT]),
            "en",
            "fr",
        ),
    ];

    let router = router();
    for (case, content_type, content, target, expected) in &rows {
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(content, content_type, "auto", target, &[]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: TranslateDocument answered {body}"
        );
        assert_eq!(
            string_at(&body, "/SourceLanguageCode"),
            *expected,
            "case {case:?}: expected the detected source language {expected:?}, got {body}"
        );
        let (_, repeated) = call(
            &router,
            "TranslateDocument",
            &document_body(content, content_type, "auto", target, &[]),
        )
        .await;
        assert_eq!(
            repeated.pointer("/SourceLanguageCode"),
            body.pointer("/SourceLanguageCode"),
            "case {case:?}: the same document must resolve the same way, got {repeated}"
        );
    }

    // A document whose text no language can be read off is a pair the service
    // cannot translate, and the refusal reports the source as what the request
    // asked for.
    let (status, body) = call(
        &router,
        "TranslateDocument",
        &document_body(b"...", CONTENT_TYPE_PLAIN, "auto", "fr", &[]),
    )
    .await;
    assert_eq!(status, 400, "TranslateDocument answered {body}");
    assert_eq!(
        error_code(&body),
        "UnsupportedLanguagePairException",
        "got {body}"
    );
    assert_eq!(
        string_at(&body, "/SourceLanguageCode"),
        "auto",
        "got {body}"
    );
}

/// `AppliedSettings` reports the settings the translation really applied: a
/// setting the answer differs by is reported, and brevity — which this
/// operation does not support — is dropped, so the translation proceeds with it
/// turned off rather than being refused and the document is the one an unset
/// request gets.
#[tokio::test]
async fn brevity_is_not_applied_to_a_document_translation() {
    let rows: [(&str, Value, Value); 5] = [
        ("no settings", Value::Null, Value::Null),
        (
            "formality",
            json!({"Formality": "FORMAL"}),
            json!({"Formality": "FORMAL"}),
        ),
        (
            "profanity",
            json!({"Profanity": "MASK"}),
            json!({"Profanity": "MASK"}),
        ),
        ("brevity alone", json!({"Brevity": "ON"}), Value::Null),
        (
            "brevity beside formality",
            json!({"Brevity": "ON", "Formality": "INFORMAL"}),
            json!({"Formality": "INFORMAL"}),
        ),
    ];

    let router = router();
    let mut rendered: Vec<(&str, String)> = Vec::new();
    for (case, settings, expected) in &rows {
        let mut body = document_body(b"hello world", CONTENT_TYPE_PLAIN, "en", "fr", &[]);
        if !settings.is_null() {
            body["Settings"] = settings.clone();
        }
        let (status, answered) = call(&router, "TranslateDocument", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: TranslateDocument answered {answered}"
        );
        assert_eq!(
            answered.get("AppliedSettings"),
            if expected.is_null() {
                None
            } else {
                Some(expected)
            },
            "case {case:?}: AppliedSettings must report the settings applied, got {answered}"
        );
        rendered.push((case, translated_text(&answered)));
    }

    // A setting the translation applies changes the document; brevity, which it
    // does not apply, leaves the document the one an unset request gets.
    let unset = rendered
        .iter()
        .find(|(case, _)| *case == "no settings")
        .map(|(_, document)| document.clone())
        .expect("the unset row ran");
    for (case, document) in &rendered {
        let same = *document == unset;
        let expected_same = *case == "no settings" || *case == "brevity alone";
        assert_eq!(
            same, expected_same,
            "case {case:?}: expected the document to {} the unset one, got {document:?}",
            if expected_same { "match" } else { "differ from" }
        );
    }
}

/// A terminology a document translation names is resolved against stored state:
/// a name nothing imported is a refusal naming it, a second terminology in one
/// request is refused, and a deleted terminology stops being resolvable.
#[tokio::test]
async fn a_document_translation_resolves_its_terminologies_from_state() {
    let router = router();
    let (status, body) = import(&router, TERMS, EN_FR_CSV, "CSV", Some("UNI")).await;
    assert_eq!(status, 200, "ImportTerminology answered {body}");
    let (status, body) = import(&router, "other-terms", EN_FR_CSV, "CSV", Some("UNI")).await;
    assert_eq!(status, 200, "ImportTerminology answered {body}");

    let (status, body) = call(
        &router,
        "TranslateDocument",
        &document_body(b"hello world", CONTENT_TYPE_PLAIN, "en", "fr", &["absent-terms"]),
    )
    .await;
    assert_eq!(status, 400, "TranslateDocument answered {body}");
    assert_eq!(error_code(&body), "ResourceNotFoundException", "got {body}");
    assert_eq!(
        message(&body),
        format!("The Terminology for {ACCOUNT} absent-terms was not found"),
        "the refusal names the terminology the request asked for, got {body}"
    );

    let (status, body) = call(
        &router,
        "TranslateDocument",
        &document_body(
            b"hello world",
            CONTENT_TYPE_PLAIN,
            "en",
            "fr",
            &[TERMS, "other-terms"],
        ),
    )
    .await;
    assert_eq!(status, 400, "TranslateDocument answered {body}");
    assert_eq!(error_code(&body), "InvalidRequestException", "got {body}");

    let (status, body) = call(&router, "DeleteTerminology", &json!({"Name": TERMS})).await;
    assert_eq!(status, 200, "DeleteTerminology answered {body}");
    let (status, body) = call(
        &router,
        "TranslateDocument",
        &document_body(b"hello world", CONTENT_TYPE_PLAIN, "en", "fr", &[TERMS]),
    )
    .await;
    assert_eq!(
        status, 400,
        "a translation naming a deleted terminology is refused, got {body}"
    );
}

/// The document limit is a BYTE limit on the document the request carries: a
/// document at the limit is translated and one past it is refused, in every
/// format and whatever the character width of its text.
#[tokio::test]
async fn a_document_past_the_size_limit_is_refused() {
    let plain_at_limit = vec![b'a'; MAX_DOCUMENT_BYTES];
    let plain_over_limit = vec![b'a'; MAX_DOCUMENT_BYTES + 1];
    // Two bytes per character, so the document is well inside any character
    // count and still past the byte limit.
    let wide_over_limit = "é".repeat(MAX_DOCUMENT_BYTES).into_bytes();
    let markup_over_limit = format!("<p>{}</p>", "a".repeat(MAX_DOCUMENT_BYTES)).into_bytes();

    let rows: Vec<(&str, &str, &[u8], u16)> = vec![
        (
            "unformatted text at the limit",
            CONTENT_TYPE_PLAIN,
            &plain_at_limit,
            200,
        ),
        (
            "unformatted text one byte past the limit",
            CONTENT_TYPE_PLAIN,
            &plain_over_limit,
            400,
        ),
        (
            "multi-byte text past the limit",
            CONTENT_TYPE_PLAIN,
            &wide_over_limit,
            400,
        ),
        (
            "HTML past the limit",
            CONTENT_TYPE_HTML,
            &markup_over_limit,
            400,
        ),
    ];

    let router = router();
    for (case, content_type, content, expected) in &rows {
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(content, content_type, "en", "fr", &[]),
        )
        .await;
        assert_eq!(
            status, *expected,
            "case {case:?}: expected HTTP {expected}, got {status} {body}"
        );
        if *expected == 400 {
            assert_eq!(
                error_code(&body),
                "LimitExceededException",
                "case {case:?}: got {body}"
            );
            assert_eq!(
                message(&body),
                "The specified limit has been exceeded. Review your request and retry it with \
                 a quantity below the stated limit.",
                "case {case:?}: got {body}"
            );
        }
    }
}

/// A translation whose stored terms would carry the document past the length
/// one answer holds is refused rather than answered with a document that states
/// less than it should.
#[tokio::test]
async fn a_translation_that_grows_past_the_output_ceiling_is_refused() {
    /// How long a document this emulator answers with, in characters: ten times
    /// the document limit the model states, which is the ceiling the handler
    /// composes an answer under.
    const MAX_TRANSLATED_DOCUMENT_CHARS: usize = 10 * MAX_DOCUMENT_BYTES;
    /// `Term$TargetText` is `length 0..10000`, so this is the longest target
    /// text one stored term may carry.
    const MAX_TERM_TEXT_CHARS: usize = 10_000;

    let router = router();
    // Terms whose target text is the longest a term may carry, each stated once
    // in the answer: a handful of them fits, enough of them does not.
    let long_target = "z".repeat(MAX_TERM_TEXT_CHARS);
    let terms = usize::div_ceil(MAX_TRANSLATED_DOCUMENT_CHARS, MAX_TERM_TEXT_CHARS) + 4;
    let mut glossary = String::from("en,fr\n");
    for index in 0..terms {
        glossary.push_str(&format!("w{index},{long_target}\n"));
    }
    let (status, body) = import(&router, "long-terms", glossary.as_bytes(), "CSV", Some("UNI")).await;
    assert_eq!(status, 200, "ImportTerminology answered {body}");

    for (case, matched, expected) in [
        ("a handful of long terms, within the ceiling", 4_usize, 200_u16),
        ("every long term, past the ceiling", terms, 400),
    ] {
        let text = (0..matched)
            .map(|index| format!("w{index}"))
            .collect::<Vec<String>>()
            .join(" ");
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(
                text.as_bytes(),
                CONTENT_TYPE_PLAIN,
                "en",
                "fr",
                &["long-terms"],
            ),
        )
        .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected}, got {status} {body}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&body),
                "LimitExceededException",
                "case {case:?}: got {body}"
            );
        } else {
            let translated = translated_text(&body);
            assert!(
                translated.contains(&long_target),
                "case {case:?}: the stored target term must appear in the document, got \
                 {} characters",
                translated.chars().count()
            );
        }
    }
}

/// An HTML document comes back as the markup it arrived in, with the text of
/// its elements answered — except where the markup itself says not to: the text
/// of an element carrying `translate="no"` is returned verbatim, and
/// `translate="yes"` inside such an element asks for that subtree to be
/// answered again.
///
/// The rows vary what the rule generalises over: whether the attribute is
/// stated at all, which value it states, the case it is written in, how deeply
/// the protected text is nested, and whether a nested element re-enables the
/// translation.
#[tokio::test]
async fn html_text_is_translated_except_where_the_markup_protects_it() {
    /// The sentence every answered text node of this service opens with, since
    /// no translation model runs in the emulator.
    const FLOOR: &str = "No translation model runs in this emulator.";

    struct Row {
        case: &'static str,
        document: &'static str,
        /// Text the answer must carry unchanged, because the markup protected
        /// it.
        verbatim: &'static [&'static str],
        /// Source text the answer must NOT carry, because that text node was
        /// answered rather than protected.
        answered: &'static [&'static str],
        /// How many text nodes of the document are answered, each of which says
        /// that no model translated it.
        answered_nodes: usize,
    }

    let rows = [
        Row {
            case: "a protected span inside an answered paragraph",
            document: "<html><body><p>The garden is beautiful \
                       <span translate=\"no\">the old bridge</span> near the river.\
                       </p></body></html>",
            verbatim: &["the old bridge"],
            answered: &["The garden", "the river"],
            answered_nodes: 2,
        },
        Row {
            case: "the same span without the attribute",
            document: "<html><body><p>The garden is beautiful \
                       <span>the old bridge</span> near the river.</p></body></html>",
            verbatim: &[],
            answered: &["The garden", "the river", "the old bridge"],
            answered_nodes: 3,
        },
        Row {
            case: "the attribute asking for the translation in so many words",
            document: "<html><body><p translate=\"yes\">the old bridge</p></body></html>",
            verbatim: &[],
            answered: &["the old bridge"],
            answered_nodes: 1,
        },
        Row {
            case: "the attribute value in upper case",
            document: "<p><span translate=\"NO\">the old bridge</span> and the river</p>",
            verbatim: &["the old bridge"],
            answered: &["the river"],
            answered_nodes: 1,
        },
        Row {
            case: "a protected element with the text nested below it",
            document: "<div translate=\"no\"><p>the old bridge</p><p>the river</p></div>",
            verbatim: &["the old bridge", "the river"],
            answered: &[],
            answered_nodes: 0,
        },
        Row {
            case: "a nested element re-enabling the translation",
            document: "<div translate=\"no\">the old bridge \
                       <span translate=\"yes\">the river</span></div>",
            verbatim: &["the old bridge"],
            answered: &["the river"],
            answered_nodes: 1,
        },
        Row {
            case: "text after a protected element closes",
            document: "<p><span translate=\"no\">the old bridge</span> near the river</p>",
            verbatim: &["the old bridge"],
            answered: &["the river"],
            answered_nodes: 1,
        },
        Row {
            // The common shape of real HTML: the child that closes inside the
            // protected element carries the SAME name as it does, so protection
            // that tracked the name rather than the nesting would end here and
            // answer the text that follows.
            case: "a child of the same name inside a protected element",
            document: "<div translate=\"no\">the old bridge <div>the river</div> \
                       and the market</div>",
            verbatim: &["the old bridge", "the river", "and the market"],
            answered: &[],
            answered_nodes: 0,
        },
        Row {
            case: "a child of the same name re-enabling the translation",
            document: "<div translate=\"no\">the old bridge \
                       <div translate=\"yes\">the river</div> and the market</div>",
            verbatim: &["the old bridge", "and the market"],
            answered: &["the river"],
            answered_nodes: 1,
        },
        Row {
            // A void element never closes, so the element it is written inside
            // is what its end tag closes: the protection holds across it.
            case: "an unclosed void element inside a protected element",
            document: "<div translate=\"no\">the old bridge<br>the river</div>",
            verbatim: &["the old bridge", "the river"],
            answered: &[],
            answered_nodes: 0,
        },
    ];

    let router = router();
    for row in &rows {
        let (status, answered) = call(
            &router,
            "TranslateDocument",
            &document_body(row.document.as_bytes(), CONTENT_TYPE_HTML, "en", "de", &[]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: TranslateDocument answered {answered}",
            row.case
        );
        let translated = translated_text(&answered);
        assert_eq!(
            tags(&translated),
            tags(row.document),
            "case {:?}: the markup must come back as it went in, got {translated:?}",
            row.case
        );
        for protected in row.verbatim {
            assert!(
                translated.contains(protected),
                "case {:?}: expected {protected:?} verbatim, got {translated:?}",
                row.case
            );
        }
        for source in row.answered {
            assert!(
                !translated.contains(source),
                "case {:?}: expected the text node carrying {source:?} to be answered, got \
                 {translated:?}",
                row.case
            );
        }
        assert_eq!(
            translated.matches(FLOOR).count(),
            row.answered_nodes,
            "case {:?}: expected {} answered text node(s), each saying no model \
             translated it, got {translated:?}",
            row.case,
            row.answered_nodes
        );
        assert_eq!(
            string_at(&answered, "/TargetLanguageCode"),
            "de",
            "case {:?}: got {answered}",
            row.case
        );
    }
}

/// How much comparison work one request may do against the stored terms is the
/// REQUEST's allowance, not each text node's: a document that exhausts it is
/// refused with the modelled size error whether its text sits in one node or is
/// split across many, so splitting a document cannot multiply the work one
/// request asks for.
///
/// The fixture is the shape that makes a comparison expensive — a terminology
/// whose terms all begin with the same byte and are the longest a term may
/// carry — and the two rows are the same text in one node and in ten.
#[tokio::test]
async fn the_comparison_allowance_belongs_to_the_request_not_the_text_node() {
    /// `Term$SourceText` is `length 0..10000`, so a term of this length is one
    /// the store holds.
    const TERM_TEXT_CHARS: usize = 9_000;
    /// "A terminology list can contain a maximum of 256 terms."
    const MAX_TERMS: usize = 256;
    /// How much text one paragraph of the split document carries, so ten of
    /// them stay inside the 100 KB a document may be.
    const PARAGRAPH_CHARS: usize = 10_000;

    let router = router();
    // Every term begins with the same byte and is as long as a term may be, so
    // one word start costs an attempt against each of them.
    let mut glossary = String::from("en,fr\n");
    for index in 0..MAX_TERMS {
        let filler = "q".repeat(TERM_TEXT_CHARS - 6);
        glossary.push_str(&format!("a{filler}{index:05},x\n"));
    }
    let (status, imported) =
        import(&router, "costly-terms", glossary.as_bytes(), "CSV", Some("UNI")).await;
    assert_eq!(status, 200, "ImportTerminology answered {imported}");
    assert_eq!(
        number_at(&imported, "/TerminologyProperties/TermCount"),
        i64::try_from(MAX_TERMS).expect("the term count fits"),
        "every term is stored, so every one of them is attempted, got {imported}"
    );

    // One paragraph's text: a few word starts at that byte, then enough text
    // after them for every attempt to compare a term's whole length.
    let paragraph = format!("a a a a a a {}", "z".repeat(PARAGRAPH_CHARS - 12));
    let split: String = (0..10)
        .map(|_| format!("<p>{paragraph}</p>"))
        .collect::<Vec<String>>()
        .concat();
    let single = format!("<p>{}</p>", paragraph.repeat(10));

    for (case, document) in [("one text node", &single), ("ten text nodes", &split)] {
        let (status, body) = call(
            &router,
            "TranslateDocument",
            &document_body(
                document.as_bytes(),
                CONTENT_TYPE_HTML,
                "en",
                "fr",
                &["costly-terms"],
            ),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a request past its comparison allowance is refused, got \
             {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "LimitExceededException",
            "case {case:?}: got {body}"
        );
    }
}
