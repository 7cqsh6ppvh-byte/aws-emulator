// SPDX-License-Identifier: CC0-1.0

//! The Lex Models V2 BOT import plane on the ASSEMBLED emulator, across the two services it
//! spans.
//!
//! RULE under test: **an import materialises everything the uploaded archive defines for the
//! locale it imports, including that locale's custom vocabulary.** An archive this service
//! writes carries the phrases of each exported locale, so a bot exported and imported again
//! holds the same vocabulary: `DescribeCustomVocabularyMetadata` on the imported bot's draft
//! locale serves it and reaches `Ready`, and `ListCustomVocabularyItems` serves the phrases
//! with the weights and display forms the document stated.
//!
//! Only a cross-service suite pins it on the assembled emulator: the archive an import reads
//! is the object store's, so the round trip is observable only where Amazon Lex and Amazon S3
//! are mounted on one engine by the same router the emulator serves on its socket and the
//! archive is really uploaded. The same rule is asserted in-crate, over the service's own
//! handlers, in `services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/tests/
//! all/export_archive.rs`, which is also where `ListImports` and `DeleteImport` are covered.
//!
//! The rows differ along what the rule generalises over: the form the archive's document
//! states the phrases in and the name it carries, how many phrases it states, whether each
//! states a weight and a display form, how its columns are named and ordered, whether it
//! repeats a phrase, and the merge strategy the import is started under. Beside them, one
//! case the classifier has to tell apart: a bot a caller NAMED after the custom vocabulary,
//! whose definition documents sit in a directory of that name and are still definitions.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, which is the Region an import reads its
/// archive in.
const REGION: &str = "us-east-1";

/// The host a Lex Models V2 request carries.
const LEX_HOST: &str = "models-v2-lex.us-east-1.amazonaws.com";

/// `CreateUploadUrl`'s URI (`POST /createuploadurl`).
const UPLOAD_URL_URI: &str = "/createuploadurl";

/// `StartImport`'s URI (`PUT /imports`); one import's own is `/imports/{importId}`.
const IMPORTS_URI: &str = "/imports";

/// `CreateExport`'s URI (`PUT /exports`); one export's own is `/exports/{exportId}`.
const EXPORTS_URI: &str = "/exports";

/// An IAM role ARN satisfying the modelled `RoleArn` (len 32..2048, pattern
/// `^arn:aws:iam::[0-9]{12}:role/.*$`).
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/lex-import-workbench";

/// The locale every bot below is created with.
const LOCALE: &str = "en_US";

/// How long a poll for a due status transition may run before the test gives up. Generous
/// on purpose: the loop waits for the CONDITION, and only a host that never applies the
/// transition at all runs it out.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// One emulator holding Lex Models V2 and the object store its imports read, on ONE shared
/// engine, exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are verified by the emulator, never by a service; these cases are about
    // what an import reads and what the reads then serve, so they sign with a fixed scope
    // and verify nothing.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 credential scope naming `signing_name`, which is how the router picks the
/// service that claims the request.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One Lex Models V2 call, answered with the status and the parsed body.
async fn lex(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |body| {
        bytes::Bytes::from(serde_json::to_vec(&body).expect("the test body serializes"))
    });
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", LEX_HOST)
        .header("authorization", authorization("lex"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One object-store write, as a caller uploading an archive makes it.
async fn s3_put(router: &MultiServiceRouter, path: &str, body: &[u8]) -> u16 {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .header("content-length", body.len().to_string())
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// Fetch one address this emulator handed out, exactly as it was handed out, and answer the
/// bytes it served.
async fn fetch(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<u8> {
    let host = url
        .parse::<http::Uri>()
        .ok()
        .and_then(|uri| uri.authority().map(ToString::to_string))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method("GET")
        .uri(url)
        .header("host", host)
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = response.into_body().to_vec();
    assert_eq!(
        status,
        200,
        "case {case:?}: expected the archive at {url:?} to be served, got {status} {:?}",
        String::from_utf8_lossy(&body)
    );
    body
}

/// A member of a JSON object, or `Null` where it carries none.
fn member(value: &Value, name: &str) -> Value {
    value.get(name).cloned().unwrap_or(Value::Null)
}

/// A string member of a JSON object, or the empty string where it carries none.
fn text(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create a bot under `name` and answer its id.
async fn create_bot(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = lex(
        router,
        "PUT",
        "/bots",
        Some(json!({
            "botName": name,
            "roleArn": ROLE_ARN,
            "dataPrivacy": { "childDirected": false },
            "idleSessionTTLInSeconds": 300,
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected CreateBot to answer 202, got {status} {created:?}"
    );
    text(&created, "botId")
}

/// Add `LOCALE` to the draft version of `bot_id`.
async fn create_locale(router: &MultiServiceRouter, case: &str, bot_id: &str) {
    let (status, created) = lex(
        router,
        "PUT",
        &format!("/bots/{bot_id}/botversions/DRAFT/botlocales"),
        Some(json!({ "localeId": LOCALE, "nluIntentConfidenceThreshold": 0.4 })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected CreateBotLocale to answer 202, got {status} {created:?}"
    );
}

/// The `importId` `CreateUploadUrl` issues, which `StartImport` is started under.
async fn issued_import_id(router: &MultiServiceRouter, case: &str) -> String {
    let (status, issued) = lex(router, "POST", UPLOAD_URL_URI, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateUploadUrl to answer 200, got {status} {issued:?}"
    );
    text(&issued, "importId")
}

/// Upload `archive` to the address the issued `import_id` was handed out with, as a caller
/// following that address does.
async fn upload_archive(router: &MultiServiceRouter, case: &str, import_id: &str, archive: &[u8]) {
    let path = format!(
        "/{bucket}/{key}",
        bucket = state::import_archive_bucket(REGION),
        key = state::import_archive_key(import_id),
    );
    let stored = s3_put(router, &path, archive).await;
    assert_eq!(
        stored, 200,
        "case {case:?}: expected the uploaded archive to be stored at {path:?}, got {stored}"
    );
}

/// Read the import back until it has reached a terminal status, or the deadline passes, and
/// answer the response that reported it.
///
/// The transition the clock owes is materialised by the next read, so this looks AGAIN
/// rather than waiting a fixed time for it.
async fn settled_import(router: &MultiServiceRouter, case: &str, import_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            lex(router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeImport to answer 200, got {status} {described:?}"
        );
        if text(&described, "importStatus") != state::IMPORT_STATUS_IN_PROGRESS {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected import {import_id} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Start an import, assert it was accepted and answer the completed job's record.
async fn completed_import(
    router: &MultiServiceRouter,
    case: &str,
    import_id: &str,
    specification: Value,
    merge_strategy: &str,
) -> Value {
    let (status, started) = lex(
        router,
        "PUT",
        IMPORTS_URI,
        Some(json!({
            "importId": import_id,
            "resourceSpecification": specification,
            "mergeStrategy": merge_strategy,
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected StartImport to answer 202, got {status} {started:?}"
    );
    let described = settled_import(router, case, import_id).await;
    assert_eq!(
        (
            text(&described, "importStatus"),
            member(&described, "failureReasons"),
        ),
        (state::IMPORT_STATUS_COMPLETED.to_string(), Value::Null),
        "case {case:?}: an import that was applied must complete without a reason for a \
         failure that did not happen, got {described:?}"
    );
    described
}

/// Export the draft version of `bot_id` and answer the archive bytes the completed job
/// serves at the address it announces.
async fn exported_archive(router: &MultiServiceRouter, case: &str, bot_id: &str) -> Vec<u8> {
    let (status, created) = lex(
        router,
        "PUT",
        EXPORTS_URI,
        Some(json!({
            "resourceSpecification": {
                "botExportSpecification": { "botId": bot_id, "botVersion": "DRAFT" },
            },
            "fileFormat": "LexJson",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected CreateExport to answer 202, got {status} {created:?}"
    );
    let export_id = text(&created, "exportId");
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            lex(router, "GET", &format!("{EXPORTS_URI}/{export_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeExport to answer 200, got {status} {described:?}"
        );
        let url = text(&described, "downloadUrl");
        if text(&described, "exportStatus") == state::EXPORT_STATUS_COMPLETED {
            assert!(
                url.starts_with("https://"),
                "case {case:?}: a completed export must announce an address for its archive, \
                 got {described:?}"
            );
            return fetch(router, case, &url).await;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected export {export_id} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The archive an import of ONE custom vocabulary reads: the document it carries, under the
/// name the row gives it, and nothing else.
fn vocabulary_archive(case: &str, file_name: &str, document: &str) -> Vec<u8> {
    let files = [state::ExportArchiveFile {
        path: file_name.to_string(),
        document: document.to_string(),
    }];
    state::export_archive_bytes(&files)
        .unwrap_or_else(|refused| {
            panic!("case {case:?}: the archive must be written ({refused:?})")
        })
        .to_vec()
}

/// Read the custom vocabulary of one locale back until it is no longer importing, and answer
/// what the read reported.
async fn ready_vocabulary(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
) -> Value {
    let uri = format!(
        "/bots/{bot_id}/botversions/DRAFT/botlocales/{locale_id}\
         /customvocabulary/DEFAULT/metadata"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) = lex(router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeCustomVocabularyMetadata on bot {bot_id} to \
             answer 200, got {status} {described:?}"
        );
        if text(&described, "customVocabularyStatus") != state::CUSTOM_VOCABULARY_STATUS_IMPORTING
        {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the custom vocabulary of {bot_id} to become ready, got \
             {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The phrases `ListCustomVocabularyItems` serves for one locale, as
/// `(phrase, weight, displayAs)`, in the order the listing returned them.
async fn listed_phrases(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
) -> Vec<(String, Option<i64>, Option<String>)> {
    let uri = format!(
        "/bots/{bot_id}/botversions/DRAFT/botlocales/{locale_id}/customvocabulary/DEFAULT/list"
    );
    let (status, listed) = lex(router, "POST", &uri, Some(json!({}))).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListCustomVocabularyItems to answer 200, got {status} \
         {listed:?}"
    );
    member(&listed, "customVocabularyItems")
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    (
                        text(item, "phrase"),
                        item.get("weight").and_then(Value::as_i64),
                        item.get("displayAs")
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the vocabulary table: the document a locale's vocabulary is prepared as, and
/// the phrases the locale must hold once an archive carrying it has been imported.
struct Vocabulary {
    case: &'static str,
    /// The name the document carries inside the archive.
    file_name: &'static str,
    /// The document itself, in whichever form it states the phrases.
    document: &'static str,
    /// The strategy the bot import of the exported archive is started under.
    merge_strategy: &'static str,
    /// One expectation per phrase: `(phrase, weight, displayAs)`.
    phrases: &'static [(&'static str, Option<i64>, Option<&'static str>)],
}

/// Every row of the vocabulary table. The rows differ in the FORM the document states the
/// phrases in — the JSON document the archives of this API carry, and the delimited file a
/// custom vocabulary is documented as prepared in — and in how that document's columns are
/// named: they are matched case-insensitively and ignoring anything that is not a letter or
/// a digit, so one file may write `displayAs` and another `Display-As`.
const VOCABULARIES: &[Vocabulary] = &[
    Vocabulary {
        case: "a JSON document stating every phrase with a weight and a display form",
        file_name: "CustomVocabulary.json",
        document: r#"{"customVocabularyItems": [
                       {"phrase": "tulip", "weight": 2, "displayAs": "Tulip"},
                       {"phrase": "peony", "weight": 3, "displayAs": "Peony"},
                       {"phrase": "freesia", "weight": 1, "displayAs": "Freesia"}
                     ]}"#,
        merge_strategy: "Overwrite",
        phrases: &[
            ("tulip", Some(2), Some("Tulip")),
            ("peony", Some(3), Some("Peony")),
            ("freesia", Some(1), Some("Freesia")),
        ],
    },
    Vocabulary {
        case: "a tab-separated file whose phrases state neither a weight nor a display form",
        file_name: "CustomVocabulary.tsv",
        document: "phrase\tweight\tdisplayAs\n\
                   amaryllis\t\t\n\
                   ranunculus\t\t\n",
        merge_strategy: "FailOnConflict",
        phrases: &[("amaryllis", None, None), ("ranunculus", None, None)],
    },
    Vocabulary {
        case: "a comma-separated file naming the columns in another order and spelling, with \
               a phrase repeated",
        file_name: "Custom_Vocabulary.CSV",
        document: "Display-As,Phrase,Weight\n\
                   Anemone,anemone,2\n\
                   Anemone,anemone,2\n\
                   ,statice,\n",
        merge_strategy: "Overwrite",
        phrases: &[("anemone", Some(2), Some("Anemone")), ("statice", None, None)],
    },
];

/// A bot exported and imported again holds the custom vocabulary of its locale: the archive
/// carries the phrases, so the import creates the vocabulary and the reads of the imported
/// bot serve it.
#[tokio::test]
async fn an_imported_bot_carries_the_archives_custom_vocabulary() {
    let router = emulator();
    for row in VOCABULARIES {
        let case = row.case;
        // A source bot whose locale holds the vocabulary the document states.
        let source = create_bot(&router, case, &format!("Source{}", source_suffix(case))).await;
        create_locale(&router, case, &source).await;
        let vocabulary_import = issued_import_id(&router, case).await;
        upload_archive(
            &router,
            case,
            &vocabulary_import,
            &vocabulary_archive(case, row.file_name, row.document),
        )
        .await;
        let imported = completed_import(
            &router,
            case,
            &vocabulary_import,
            json!({
                "customVocabularyImportSpecification": {
                    "botId": &source,
                    "botVersion": "DRAFT",
                    "localeId": LOCALE,
                },
            }),
            "Overwrite",
        )
        .await;
        assert_eq!(
            text(&imported, "importedResourceId"),
            source,
            "case {case:?}: an import of a custom vocabulary must report the bot it was \
             imported into, got {imported:?}"
        );
        let staged = listed_phrases(&router, case, &source, LOCALE).await;
        assert_eq!(
            staged,
            expected_phrases(row),
            "case {case:?}: the source locale must hold the phrases the document states"
        );

        // Exported, uploaded again and imported as a whole bot.
        let archive = exported_archive(&router, case, &source).await;
        let bot_import = issued_import_id(&router, case).await;
        upload_archive(&router, case, &bot_import, &archive).await;
        let described = completed_import(
            &router,
            case,
            &bot_import,
            json!({
                "botImportSpecification": {
                    "botName": format!("Target{}", source_suffix(case)),
                    "roleArn": ROLE_ARN,
                    "dataPrivacy": { "childDirected": false },
                },
            }),
            row.merge_strategy,
        )
        .await;
        let target = text(&described, "importedResourceId");
        assert_ne!(
            target, source,
            "case {case:?}: the import must create a bot of its own, got {described:?}"
        );

        // The imported bot's locale holds the vocabulary the archive carried, and it
        // reaches the status a vocabulary that can be used is in.
        let metadata = ready_vocabulary(&router, case, &target, LOCALE).await;
        assert_eq!(
            (
                text(&metadata, "botId"),
                text(&metadata, "botVersion"),
                text(&metadata, "localeId"),
                text(&metadata, "customVocabularyStatus"),
            ),
            (
                target.clone(),
                "DRAFT".to_string(),
                LOCALE.to_string(),
                state::CUSTOM_VOCABULARY_STATUS_READY.to_string(),
            ),
            "case {case:?}: the imported bot's vocabulary must be served as ready, got \
             {metadata:?}"
        );
        assert_eq!(
            listed_phrases(&router, case, &target, LOCALE).await,
            expected_phrases(row),
            "case {case:?}: the imported locale must hold the phrases the archive carried"
        );
    }
}

/// The name an archive gives a resource's directory is the resource's own name, so a bot a
/// caller called after the custom vocabulary still round-trips: its definition documents are
/// definitions wherever they sit, and the vocabulary of its locale is still the locale's.
///
/// The row the classifier has to tell apart from a vocabulary document — a bot named exactly
/// the word — which no other row of this suite covers.
#[tokio::test]
async fn a_bot_named_after_the_custom_vocabulary_round_trips_with_its_definition() {
    let router = emulator();
    let case = "a bot named after the custom vocabulary";
    let source = create_bot(&router, case, "CustomVocabulary").await;
    create_locale(&router, case, &source).await;
    let seeded = issued_import_id(&router, case).await;
    upload_archive(
        &router,
        case,
        &seeded,
        &vocabulary_archive(
            case,
            "CustomVocabulary.tsv",
            "phrase\tweight\tdisplayAs\nhyacinth\t2\tHyacinth\n",
        ),
    )
    .await;
    completed_import(
        &router,
        case,
        &seeded,
        json!({
            "customVocabularyImportSpecification": {
                "botId": &source,
                "botVersion": "DRAFT",
                "localeId": LOCALE,
            },
        }),
        "Overwrite",
    )
    .await;

    let archive = exported_archive(&router, case, &source).await;
    let bot_import = issued_import_id(&router, case).await;
    upload_archive(&router, case, &bot_import, &archive).await;
    let described = completed_import(
        &router,
        case,
        &bot_import,
        json!({
            "botImportSpecification": {
                "botName": "CustomVocabularyTwin",
                "roleArn": ROLE_ARN,
                "dataPrivacy": { "childDirected": false },
            },
        }),
        "Overwrite",
    )
    .await;
    let target = text(&described, "importedResourceId");

    // The bot's own definition was read as a definition: the imported bot carries the name
    // the import asked for and the locale the archive defines.
    let (status, bot) = lex(&router, "GET", &format!("/bots/{target}"), None).await;
    assert_eq!(
        (status, text(&bot, "botName")),
        (200, "CustomVocabularyTwin".to_string()),
        "case {case:?}: the imported bot must be read back under the name the import gave \
         it, got {status} {bot:?}"
    );
    let (status, locale) = lex(
        &router,
        "GET",
        &format!("/bots/{target}/botversions/DRAFT/botlocales/{LOCALE}"),
        None,
    )
    .await;
    assert_eq!(
        (status, text(&locale, "localeId")),
        (200, LOCALE.to_string()),
        "case {case:?}: the locale the archive defines must be imported, got {status} \
         {locale:?}"
    );

    // And the locale's vocabulary is the one phrase the document stated — not a row read out
    // of a definition document that happened to sit in a directory of that name.
    let metadata = ready_vocabulary(&router, case, &target, LOCALE).await;
    assert_eq!(
        text(&metadata, "customVocabularyStatus"),
        state::CUSTOM_VOCABULARY_STATUS_READY,
        "case {case:?}: the imported vocabulary must become ready, got {metadata:?}"
    );
    assert_eq!(
        listed_phrases(&router, case, &target, LOCALE).await,
        vec![(
            "hyacinth".to_string(),
            Some(2),
            Some("Hyacinth".to_string())
        )],
        "case {case:?}: the imported locale must hold the phrase the document stated"
    );
}

/// The phrases one row expects, as a listing reports them.
fn expected_phrases(row: &Vocabulary) -> Vec<(String, Option<i64>, Option<String>)> {
    row.phrases
        .iter()
        .map(|(phrase, weight, display_as)| {
            (
                (*phrase).to_string(),
                *weight,
                display_as.map(ToString::to_string),
            )
        })
        .collect()
}

/// A bot name suffix of the modelled `Name` shape, one per row of the table, so the rows of
/// one test never collide on the name a bot must hold uniquely.
fn source_suffix(case: &str) -> String {
    let index = VOCABULARIES
        .iter()
        .position(|row| row.case == case)
        .unwrap_or_default();
    format!("Bot{index}")
}
