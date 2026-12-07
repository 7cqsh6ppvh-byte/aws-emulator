// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the archive an export job hands out: what `CreateExport`
//! assembles, what `DescribeExport` announces for it, and what the address it announces
//! serves.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator serves
//! on its socket — the modelled operations and the archive's own pre-signed address alike —
//! so the routing, the media types and the bytes are exercised exactly as a client sees
//! them. The harness, the bot, the locales, the intents, the slot types and the slots are
//! the other suites', reused rather than copied.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one case:
//!
//! * an export job assembles a zip archive out of the stored definition of the resource its
//!   `resourceSpecification` names — the bot, the locales of the version exported, each
//!   locale's intents and slot types, and each intent's slots — so what the archive holds is
//!   what a read of those resources reports, and an export of one locale holds that locale
//!   alone;
//! * a job that has reached the status in which the export is ready to download announces
//!   the pre-signed address its archive is served at, and that address serves those very
//!   bytes;
//! * the archive is the SNAPSHOT of the instant the job was recorded: a later change to the
//!   bot does not reach a job already submitted;
//! * a definition file carries the VALUES the resource it describes was created with —
//!   whatever threshold the locale was given, whatever the intent is called and however many
//!   sample utterances it holds — and the job that assembled it reports no reason for a
//!   failure that did not happen.
//!
//! The same archive travels the other way too, and the second half of this suite is the
//! IMPORT side of that one artifact: `CreateUploadUrl` issues an `importId` with the address
//! this emulator accepts an archive on, the upload plane takes the archive there, and
//! `StartImport` creates out of it the very resources a read of this service then reports.
//! The rules under test there:
//!
//! * an import creates the resource its `resourceSpecification` names out of the uploaded
//!   archive, under identifiers this control plane mints, with every reference between the
//!   imported resources rewritten onto them;
//! * the merge strategy decides what happens where the name is taken: `FailOnConflict`
//!   overwrites nothing and the job reports why, `Overwrite` replaces the definition;
//! * an `importId` this service never issued, or one an import has already consumed, is
//!   refused as the resource it is not, and nothing is created for it;
//! * a READ of an import this store holds no job under is refused with the sentence that
//!   read states for an import it cannot find, which is this read's own rather than the
//!   sentence the bot-scoped reads state;
//! * an import that cannot be applied leaves the store exactly as it was and reports the
//!   reasons on the job.
//!
//! The vocabulary one of those imports creates is then EDITED by the batch operations over
//! its items, which is the last section of this suite (a new suite file of this crate would
//! have to be declared in `tests/all.rs`, which is not editable, and the import plumbing a
//! vocabulary is created through lives here):
//!
//! * `BatchDeleteCustomVocabularyItem` applies every entry of its list on its own and reports
//!   the outcome per entry — the item it removed, or the modelled `ErrorCode` for why it could
//!   not — so one entry that cannot be applied costs that entry and nothing else;
//! * what it removed is gone from what `ListCustomVocabularyItems` serves, the vocabulary
//!   itself stays, and no other locale's vocabulary is touched;
//! * `BatchUpdateCustomVocabularyItem` applies every entry of its list on its own the same
//!   way, REPLACING the phrase, the weight and the display form of the item each entry names
//!   and reporting the item as it now stands, or the modelled `ErrorCode` for why that entry
//!   could not be applied, leaving the item it names as it was;
//! * a path this store holds no custom vocabulary under is refused as the resource it is not,
//!   and removes nothing.
//!
//! The JOBS those imports recorded are the last section, for the same reason: `ListImports`
//! and `DeleteImport` are read and written through the import plumbing above.
//!
//! * `ListImports` is built from the stored jobs — scoped by the bot, bot version and locale
//!   the request names, filtered by the kind of resource an import is of, ordered by the one
//!   sortable attribute and paged on `maxResults`/`nextToken` — and a bot nothing was
//!   imported for simply has no imports;
//! * `DeleteImport` takes a job out of every listing and every read while the resources that
//!   import created stay, and an `importId` no job carries is refused as the resource the
//!   request path names;
//! * neither operation refuses anything else: a value outside a modelled enum, a page size
//!   outside the modelled range and a token this service never issued are each the modelled
//!   `ValidationException`.

use std::io::{Cursor, Read};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{call, create_bot, create_body, emulator, error_code, member, text};
use crate::bot_locale::{locale_body, locale_uri, locales_uri};
use crate::intents_and_builds::{create_intent, intent_body};
use crate::slot_type::{create_slot_type, slot_type_body, slot_type_uri, slot_types_uri};
use crate::slots::{slot_body, slots_uri};

/// `CreateExport`'s URI (`PUT /exports`).
const EXPORTS_URI: &str = "/exports";

/// How long a poll for a due status transition may run before the test gives up. Generous
/// on purpose: the loop waits for the CONDITION, and only a host that never applies the
/// transition at all runs it out.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The locale the fixture bot fills with intents, slot types and slots.
const FILLED_LOCALE: &str = "en_US";

/// A second locale of the same bot, carrying only the intent Amazon Lex adds to a locale as
/// it creates it: an export of one locale must hold that locale alone.
const BARE_LOCALE: &str = "de_DE";

/// The intent the fixture creates in [`FILLED_LOCALE`], and its one sample utterance.
const INTENT_NAME: &str = "OrderFlowers";

/// See [`INTENT_NAME`].
const INTENT_UTTERANCE: &str = "I would like to order flowers";

/// The custom slot type the fixture creates in [`FILLED_LOCALE`].
const SLOT_TYPE_NAME: &str = "FlowerTypes";

/// The slot the fixture creates on [`INTENT_NAME`].
const SLOT_NAME: &str = "FlowerType";

/// The bot, the locales, the intent, the slot type and the slot one case is exported from.
struct Fixture {
    bot_id: String,
    bot_name: String,
    /// The numbered version taken from the filled locale.
    bot_version: String,
    intent_id: String,
    slot_type_id: String,
}

/// Create the bot every case exports: two locales, one of them carrying an intent with a
/// sample utterance, a custom slot type and a slot of that intent, plus a numbered version
/// taken from that locale.
async fn fixture(router: &MultiServiceRouter, bot_name: &str) -> Fixture {
    let bot_id = create_bot(router, &create_body(bot_name, 300, json!({}))).await;
    for locale_id in [FILLED_LOCALE, BARE_LOCALE] {
        let (status, created) = call(
            router,
            "PUT",
            &locales_uri(&bot_id, "DRAFT"),
            Some(locale_body(locale_id, 0.4, json!({}))),
        )
        .await;
        assert_eq!(
            status, 202,
            "locale {locale_id}: expected CreateBotLocale to answer 202, got {status} \
             {created:?}"
        );
    }
    let slot_type_id = create_slot_type(
        router,
        &bot_id,
        FILLED_LOCALE,
        &slot_type_body(
            SLOT_TYPE_NAME,
            json!({ "slotTypeValues": [{ "sampleValue": { "value": "roses" } }] }),
        ),
    )
    .await;
    let intent_id = create_intent(
        router,
        &bot_id,
        FILLED_LOCALE,
        &intent_body(
            INTENT_NAME,
            json!({ "sampleUtterances": [{ "utterance": INTENT_UTTERANCE }] }),
        ),
    )
    .await;
    let (status, slot) = call(
        router,
        "PUT",
        &slots_uri(&bot_id, "DRAFT", FILLED_LOCALE, &intent_id),
        Some(slot_body(
            SLOT_NAME,
            json!({ "slotTypeId": slot_type_id.clone() }),
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected CreateSlot to answer 200, got {status} {slot:?}"
    );
    let (status, version) = call(
        router,
        "PUT",
        &format!("/bots/{bot_id}/botversions"),
        Some(json!({
            "botVersionLocaleSpecification": { FILLED_LOCALE: { "sourceBotVersion": "DRAFT" } },
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected CreateBotVersion to answer 202, got {status} {version:?}"
    );
    Fixture {
        bot_id,
        bot_name: bot_name.to_string(),
        bot_version: text(&version, "botVersion"),
        intent_id,
        slot_type_id,
    }
}

/// One row of the archive table: what is exported, in which format, and the archive it
/// must assemble.
struct Case {
    case: &'static str,
    /// The `resourceSpecification` of the `CreateExport` request.
    specification: Value,
    /// The `fileFormat` asked for, which the archive's manifest states back.
    file_format: &'static str,
    /// The kind of resource, as the manifest and the `ExportResourceType` filter name it.
    resource_type: &'static str,
    /// Whether the archive carries the bot's own definition file.
    with_bot_definition: bool,
    /// The locales the archive carries, in the order it carries them.
    locales: Vec<&'static str>,
    /// The bot version exported, which the locales' intents are read from.
    bot_version: String,
}

/// The table every assertion below runs over: the rows differ in the kind of resource
/// exported, in the bot version it is taken from, in which locale it names, in the file
/// format asked for, and in how much the exported locale holds.
fn cases(fixture: &Fixture) -> Vec<Case> {
    let bot_id = fixture.bot_id.clone();
    let numbered = fixture.bot_version.clone();
    vec![
        Case {
            case: "a whole bot at its draft version",
            specification: json!({
                "botExportSpecification": { "botId": bot_id, "botVersion": "DRAFT" },
            }),
            file_format: "LexJson",
            resource_type: state::EXPORT_RESOURCE_TYPE_BOT,
            with_bot_definition: true,
            locales: vec![BARE_LOCALE, FILLED_LOCALE],
            bot_version: "DRAFT".to_string(),
        },
        Case {
            case: "a whole bot at a numbered version",
            specification: json!({
                "botExportSpecification": { "botId": bot_id, "botVersion": numbered },
            }),
            file_format: "LexJson",
            resource_type: state::EXPORT_RESOURCE_TYPE_BOT,
            with_bot_definition: true,
            // The version was taken from the filled locale alone, so that is the only
            // locale the version holds.
            locales: vec![FILLED_LOCALE],
            bot_version: numbered.clone(),
        },
        Case {
            case: "the filled locale of the draft",
            specification: json!({
                "botLocaleExportSpecification": {
                    "botId": bot_id,
                    "botVersion": "DRAFT",
                    "localeId": FILLED_LOCALE,
                },
            }),
            file_format: "LexJson",
            resource_type: state::EXPORT_RESOURCE_TYPE_BOT_LOCALE,
            with_bot_definition: false,
            locales: vec![FILLED_LOCALE],
            bot_version: "DRAFT".to_string(),
        },
        Case {
            case: "the locale of the draft that holds only its fallback intent",
            specification: json!({
                "botLocaleExportSpecification": {
                    "botId": bot_id,
                    "botVersion": "DRAFT",
                    "localeId": BARE_LOCALE,
                },
            }),
            file_format: "TSV",
            resource_type: state::EXPORT_RESOURCE_TYPE_BOT_LOCALE,
            with_bot_definition: false,
            locales: vec![BARE_LOCALE],
            bot_version: "DRAFT".to_string(),
        },
        Case {
            case: "the filled locale of a numbered version",
            specification: json!({
                "botLocaleExportSpecification": {
                    "botId": bot_id,
                    "botVersion": numbered,
                    "localeId": FILLED_LOCALE,
                },
            }),
            file_format: "CSV",
            resource_type: state::EXPORT_RESOURCE_TYPE_BOT_LOCALE,
            with_bot_definition: false,
            locales: vec![FILLED_LOCALE],
            bot_version: numbered.clone(),
        },
    ]
}

/// Submit one export and answer the `exportId` it was recorded under.
async fn create_export(router: &MultiServiceRouter, case: &Case) -> String {
    let body = json!({
        "resourceSpecification": case.specification,
        "fileFormat": case.file_format,
    });
    let (status, created) = call(router, "PUT", EXPORTS_URI, Some(body.clone())).await;
    assert_eq!(
        status, 202,
        "case {:?}: expected CreateExport to answer 202, got {status} {created:?}",
        case.case
    );
    text(&created, "exportId")
}

/// Read the export back until its archive is ready, or the deadline passes, and answer the
/// response that reported it ready.
///
/// The transition the clock owes is materialised by the next read, so this looks AGAIN
/// rather than waiting a fixed time for it.
async fn completed_export(router: &MultiServiceRouter, case: &str, export_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            call(router, "GET", &format!("{EXPORTS_URI}/{export_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeExport to answer 200, got {status} {described:?}"
        );
        if text(&described, "exportStatus") == state::EXPORT_STATUS_COMPLETED {
            return described;
        }
        assert_eq!(
            text(&described, "exportStatus"),
            state::EXPORT_STATUS_IN_PROGRESS,
            "case {case:?}: an export of a resource that resolved must reach the completed \
             status, got {described:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected export {export_id} to complete, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What a fetch of an announced address answered.
pub(crate) struct Fetched {
    pub(crate) status: u16,
    pub(crate) media_type: String,
    pub(crate) body: Vec<u8>,
}

/// Fetch one address this emulator handed out, exactly as it was handed out.
pub(crate) async fn fetch(router: &MultiServiceRouter, url: &str) -> Fetched {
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
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    Fetched {
        status,
        media_type,
        body: response.into_body().to_vec(),
    }
}

/// Download one completed export's archive, asserting it was served as the zip archive it
/// is, and answer its bytes.
async fn archive_bytes(router: &MultiServiceRouter, case: &str, described: &Value) -> Vec<u8> {
    let url = text(described, "downloadUrl");
    assert!(
        url.starts_with("https://"),
        "case {case:?}: a completed export must announce an address for its archive, got \
         {described:?}"
    );
    let fetched = fetch(router, &url).await;
    assert_eq!(
        fetched.status, 200,
        "case {case:?}: expected the archive at {url:?}, got {} {:?}",
        fetched.status,
        String::from_utf8_lossy(&fetched.body)
    );
    assert_eq!(
        fetched.media_type, state::EXPORT_ARCHIVE_MEDIA_TYPE,
        "case {case:?}: expected the archive to be announced as {}, got {:?}",
        state::EXPORT_ARCHIVE_MEDIA_TYPE,
        fetched.media_type
    );
    fetched.body
}

/// Every entry of an archive, as `(path, text)`.
fn entries(case: &str, bytes: &[u8]) -> Vec<(String, String)> {
    let mut archive = ::zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the download must be a zip archive ({error}), got {} bytes",
            bytes.len()
        )
    });
    let mut read = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .unwrap_or_else(|error| panic!("case {case:?}: entry {index} must read ({error})"));
        let path = entry
            .name()
            .unwrap_or_else(|error| panic!("case {case:?}: entry {index} must be named ({error})"))
            .to_string();
        let mut text = String::new();
        entry
            .read_to_string(&mut text)
            .unwrap_or_else(|error| panic!("case {case:?}: {path} must be UTF-8 text ({error})"));
        read.push((path, text));
    }
    read
}

/// The document one entry of an archive carries, or `None` when the archive has no such
/// entry.
fn document(entries: &[(String, String)], path: &str) -> Option<Value> {
    entries.iter().find(|(name, _)| name == path).map(|(_, text)| {
        serde_json::from_str(text)
            .unwrap_or_else(|error| panic!("{path} must be a JSON document ({error})"))
    })
}

/// The paths the archive of `case` must carry, built from what the fixture created rather
/// than from what the archive holds.
fn expected_paths(fixture: &Fixture, case: &Case) -> Vec<String> {
    let root = &fixture.bot_name;
    let mut paths = vec![state::EXPORT_ARCHIVE_MANIFEST.to_string()];
    if case.with_bot_definition {
        paths.push(format!("{root}/{}", state::BOT_DEFINITION_FILE));
    }
    for locale_id in &case.locales {
        let locale_root = format!("{root}/{}/{locale_id}", state::BOT_LOCALES_DIRECTORY);
        paths.push(format!("{locale_root}/{}", state::BOT_LOCALE_DEFINITION_FILE));
        let intents_root = format!("{locale_root}/{}", state::INTENTS_DIRECTORY);
        paths.push(format!(
            "{intents_root}/{}/{}",
            state::FALLBACK_INTENT_NAME,
            state::INTENT_DEFINITION_FILE
        ));
        if *locale_id == FILLED_LOCALE {
            paths.push(format!(
                "{intents_root}/{INTENT_NAME}/{}",
                state::INTENT_DEFINITION_FILE
            ));
            paths.push(format!(
                "{intents_root}/{INTENT_NAME}/{}/{SLOT_NAME}/{}",
                state::SLOTS_DIRECTORY,
                state::SLOT_DEFINITION_FILE
            ));
            paths.push(format!(
                "{locale_root}/{}/{SLOT_TYPE_NAME}/{}",
                state::SLOT_TYPES_DIRECTORY,
                state::SLOT_TYPE_DEFINITION_FILE
            ));
        }
    }
    paths.sort();
    paths
}

#[tokio::test]
async fn an_export_archive_is_assembled_from_the_stored_definition_it_names() {
    let router = emulator();
    let fixture = fixture(&router, "ArchiveExportBot").await;

    // Every case is submitted first, so the span the clock owes each one runs alongside
    // the others rather than one after another.
    let cases = cases(&fixture);
    let mut submitted: Vec<(&Case, String)> = Vec::new();
    for case in &cases {
        let export_id = create_export(&router, case).await;
        submitted.push((case, export_id));
    }

    for (case, export_id) in &submitted {
        let name = case.case;
        let described = completed_export(&router, name, export_id).await;
        let bytes = archive_bytes(&router, name, &described).await;
        let entries = entries(name, &bytes);

        // The TREE: one definition file per resource the exported version holds, and
        // nothing else — an export of one locale carries that locale alone.
        let mut paths = paths_of(&entries);
        paths.sort();
        assert_eq!(
            paths,
            expected_paths(&fixture, case),
            "case {name:?}: the archive must hold one definition file per exported \
             resource, got {paths:?}"
        );

        // The MANIFEST states what the archive holds and the format it was asked for.
        let manifest = document(&entries, state::EXPORT_ARCHIVE_MANIFEST)
            .unwrap_or_else(|| panic!("case {name:?}: the archive must carry a manifest"));
        let metadata = member(&manifest, "metadata");
        assert_eq!(
            text(&metadata, "schemaVersion"),
            state::EXPORT_ARCHIVE_SCHEMA_VERSION,
            "case {name:?}: the manifest must state the schema its files are written to, \
             got {manifest:?}"
        );
        assert_eq!(
            text(&metadata, "fileFormat"),
            case.file_format,
            "case {name:?}: the manifest must state the file format asked for, got \
             {manifest:?}"
        );
        assert_eq!(
            text(&metadata, "resourceType"),
            case.resource_type,
            "case {name:?}: the manifest must state the kind of resource exported, got \
             {manifest:?}"
        );

        // The BOT's definition, on an export of a whole bot: the stored bot, at the
        // version exported.
        let bot_path = format!("{}/{}", fixture.bot_name, state::BOT_DEFINITION_FILE);
        match document(&entries, &bot_path) {
            Some(bot) => {
                assert!(
                    case.with_bot_definition,
                    "case {name:?}: an export of one locale must not carry the bot's own \
                     definition, got {bot:?}"
                );
                assert_eq!(
                    (text(&bot, "name"), text(&bot, "identifier"), text(&bot, "version")),
                    (
                        fixture.bot_name.clone(),
                        fixture.bot_id.clone(),
                        case.bot_version.clone()
                    ),
                    "case {name:?}: the bot's definition must name the stored bot and the \
                     version exported, got {bot:?}"
                );
                assert_eq!(
                    member(&bot, "idleSessionTTLInSeconds"),
                    json!(300),
                    "case {name:?}: the bot's definition must carry its stored settings, \
                     got {bot:?}"
                );
            }
            None => assert!(
                !case.with_bot_definition,
                "case {name:?}: an export of a whole bot must carry the bot's own definition"
            ),
        }

        // Each LOCALE's definition, and the intents, slots and slot types defined in it.
        for locale_id in &case.locales {
            let locale_root = format!(
                "{}/{}/{locale_id}",
                fixture.bot_name,
                state::BOT_LOCALES_DIRECTORY
            );
            let locale = document(
                &entries,
                &format!("{locale_root}/{}", state::BOT_LOCALE_DEFINITION_FILE),
            )
            .unwrap_or_else(|| panic!("case {name:?}: locale {locale_id} must be exported"));
            assert_eq!(
                text(&locale, "identifier"),
                *locale_id,
                "case {name:?}: the locale's definition must name the locale, got {locale:?}"
            );
            assert!(
                !text(&locale, "name").is_empty(),
                "case {name:?}: the locale's definition must carry the locale name the \
                 store holds, got {locale:?}"
            );
            assert_eq!(
                member(&locale, "nluConfidenceThreshold"),
                json!(0.4),
                "case {name:?}: the locale's definition must carry the stored threshold, \
                 got {locale:?}"
            );

            let fallback = document(
                &entries,
                &format!(
                    "{locale_root}/{}/{}/{}",
                    state::INTENTS_DIRECTORY,
                    state::FALLBACK_INTENT_NAME,
                    state::INTENT_DEFINITION_FILE
                ),
            )
            .unwrap_or_else(|| {
                panic!("case {name:?}: the intent Amazon Lex adds to a locale must be exported")
            });
            assert_eq!(
                text(&fallback, "parentIntentSignature"),
                state::FALLBACK_INTENT_SIGNATURE,
                "case {name:?}: the fallback intent must be exported as the built-in it is, \
                 got {fallback:?}"
            );

            if *locale_id != FILLED_LOCALE {
                continue;
            }
            let intent = document(
                &entries,
                &format!(
                    "{locale_root}/{}/{INTENT_NAME}/{}",
                    state::INTENTS_DIRECTORY,
                    state::INTENT_DEFINITION_FILE
                ),
            )
            .unwrap_or_else(|| panic!("case {name:?}: the created intent must be exported"));
            assert_eq!(
                text(&intent, "name"),
                INTENT_NAME,
                "case {name:?}: the intent's definition must name it, got {intent:?}"
            );
            assert_eq!(
                text(&intent, "identifier"),
                fixture.intent_id,
                "case {name:?}: the intent's definition must carry the id it was created \
                 under, got {intent:?}"
            );
            assert_eq!(
                member(&intent, "sampleUtterances"),
                json!([{ "utterance": INTENT_UTTERANCE }]),
                "case {name:?}: the intent's definition must carry its stored utterances, \
                 got {intent:?}"
            );

            let slot = document(
                &entries,
                &format!(
                    "{locale_root}/{}/{INTENT_NAME}/{}/{SLOT_NAME}/{}",
                    state::INTENTS_DIRECTORY,
                    state::SLOTS_DIRECTORY,
                    state::SLOT_DEFINITION_FILE
                ),
            )
            .unwrap_or_else(|| panic!("case {name:?}: the created slot must be exported"));
            assert_eq!(
                (text(&slot, "name"), text(&slot, "slotTypeId")),
                (SLOT_NAME.to_string(), fixture.slot_type_id.clone()),
                "case {name:?}: the slot's definition must carry what it elicits for, got \
                 {slot:?}"
            );
            assert_eq!(
                member(&member(&slot, "valueElicitationSetting"), "slotConstraint"),
                json!("Required"),
                "case {name:?}: the slot's definition must carry its elicitation setting, \
                 got {slot:?}"
            );

            let slot_type = document(
                &entries,
                &format!(
                    "{locale_root}/{}/{SLOT_TYPE_NAME}/{}",
                    state::SLOT_TYPES_DIRECTORY,
                    state::SLOT_TYPE_DEFINITION_FILE
                ),
            )
            .unwrap_or_else(|| panic!("case {name:?}: the created slot type must be exported"));
            assert_eq!(
                (
                    text(&slot_type, "name"),
                    text(&slot_type, "identifier"),
                    member(&slot_type, "slotTypeValues"),
                ),
                (
                    SLOT_TYPE_NAME.to_string(),
                    fixture.slot_type_id.clone(),
                    json!([{ "sampleValue": { "value": "roses" } }]),
                ),
                "case {name:?}: the slot type's definition must carry its stored values, \
                 got {slot_type:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_announced_archive_address_serves_the_same_bytes_to_every_fetch() {
    let router = emulator();
    let fixture = fixture(&router, "ArchiveAddressBot").await;
    let cases = cases(&fixture);
    let case = cases
        .first()
        .expect("the archive table holds at least one case");
    let export_id = create_export(&router, case).await;

    // While the job is still in flight there is nothing to download, so no address is
    // announced for it.
    let (status, in_flight) =
        call(&router, "GET", &format!("{EXPORTS_URI}/{export_id}"), None).await;
    assert_eq!(
        status, 200,
        "expected DescribeExport to answer 200, got {status} {in_flight:?}"
    );
    if text(&in_flight, "exportStatus") == state::EXPORT_STATUS_IN_PROGRESS {
        assert_eq!(
            member(&in_flight, "downloadUrl"),
            Value::Null,
            "an export still in progress has no archive to announce an address for, got \
             {in_flight:?}"
        );
    }

    let described = completed_export(&router, case.case, &export_id).await;
    let first = archive_bytes(&router, case.case, &described).await;

    // A read is a read: the address serves the same archive however often it is fetched,
    // and a second read of the export announces an address serving those same bytes.
    let again = archive_bytes(&router, case.case, &described).await;
    assert_eq!(
        first, again,
        "the announced address must serve the same archive to every fetch"
    );
    let reread = completed_export(&router, case.case, &export_id).await;
    let from_reread = archive_bytes(&router, case.case, &reread).await;
    assert_eq!(
        first, from_reread,
        "a second read of the export must announce an address for the same archive"
    );

    // An address of the published shape naming an export nothing recorded serves no
    // archive, and neither does the archive's path without the signature that makes it a
    // pre-signed address.
    let url = text(&described, "downloadUrl");
    let (path, query) = url
        .split_once('?')
        .map(|(path, query)| (path.to_string(), query.to_string()))
        .expect("a pre-signed address carries a query");
    let unrecorded = path.replace(&export_id, "Zq7Lm4Xb2P");
    let answered = fetch(&router, &format!("{unrecorded}?{query}")).await;
    assert_eq!(
        answered.status, 404,
        "an address naming an export nothing recorded must serve no archive, got {} {:?}",
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
    let unsigned = fetch(&router, &path).await;
    assert_ne!(
        unsigned.status, 200,
        "the archive's path must serve nothing without the signature that makes it an \
         address this service handed out, got {:?}",
        String::from_utf8_lossy(&unsigned.body)
    );
}

#[tokio::test]
async fn an_archive_is_the_snapshot_of_the_instant_its_job_was_recorded() {
    let router = emulator();
    let fixture = fixture(&router, "ArchiveSnapshotBot").await;
    let cases = cases(&fixture);
    let case = cases
        .iter()
        .find(|case| case.case == "the filled locale of the draft")
        .expect("the archive table holds the filled locale of the draft");

    let before = create_export(&router, case).await;
    let described = completed_export(&router, case.case, &before).await;
    let snapshot = archive_bytes(&router, case.case, &described).await;

    // A resource created AFTER the job was recorded is not in the archive that job
    // assembled, and is in the archive of a job recorded after it.
    const LATER_INTENT: &str = "CancelOrder";
    create_intent(
        &router,
        &fixture.bot_id,
        FILLED_LOCALE,
        &intent_body(LATER_INTENT, json!({})),
    )
    .await;

    let replayed = archive_bytes(&router, case.case, &described).await;
    assert_eq!(
        snapshot, replayed,
        "a change made after the job was recorded must not reach the archive it assembled"
    );
    let later_path = format!(
        "{}/{}/{FILLED_LOCALE}/{}/{LATER_INTENT}/{}",
        fixture.bot_name,
        state::BOT_LOCALES_DIRECTORY,
        state::INTENTS_DIRECTORY,
        state::INTENT_DEFINITION_FILE
    );
    let snapshot_entries = entries(case.case, &snapshot);
    assert!(
        document(&snapshot_entries, &later_path).is_none(),
        "the archive of the earlier job must not hold {later_path}, got {:?}",
        paths_of(&snapshot_entries)
    );

    let after = create_export(&router, case).await;
    let after_described = completed_export(&router, case.case, &after).await;
    let after_bytes = archive_bytes(&router, case.case, &after_described).await;
    let after_entries = entries(case.case, &after_bytes);
    let later = document(&after_entries, &later_path).unwrap_or_else(|| {
        panic!(
            "a job recorded after the change must hold {later_path}, got {:?}",
            paths_of(&after_entries)
        )
    });
    assert_eq!(
        text(&later, "name"),
        LATER_INTENT,
        "the later job's archive must carry the intent created before it, got {later:?}"
    );
}

/// The four bytes a zip archive opens with (the local-file-header signature of the ZIP file
/// format), which is what a client that downloads the announced address reads first.
const ZIP_LOCAL_FILE_HEADER: [u8; 4] = [b'P', b'K', 0x03, 0x04];

/// One locale whose definition files an export's archive must report the stored values of:
/// the locale it is, the confidence threshold it was created with, and the intent created in
/// it with the sample utterances that call was given.
struct Definitions {
    case: &'static str,
    locale_id: &'static str,
    threshold: f64,
    intent_name: &'static str,
    utterances: Vec<&'static str>,
}

/// The table [`an_exported_locale_definition_carries_the_values_it_was_created_with`] runs
/// over.
///
/// The rows differ in the locale, in the confidence threshold — including both bounds the
/// modelled `ConfidenceThreshold` publishes
/// (`smithy_query(query="shape",shape="ConfidenceThreshold")`: a double in range 0..1) — in
/// the intent's name and in how many sample utterances the intent was created with,
/// including none at all, because what a definition file owes is the values the store holds
/// for the resource, not the ones of any one run.
fn definition_cases() -> Vec<Definitions> {
    vec![
        Definitions {
            case: "a threshold between the published bounds, one utterance",
            locale_id: "en_US",
            threshold: 0.4,
            intent_name: "OrderPizza",
            utterances: vec!["I want to order a pizza"],
        },
        Definitions {
            case: "the threshold at the published minimum, two utterances",
            locale_id: "de_DE",
            threshold: 0.0,
            intent_name: "BlumenBestellen",
            utterances: vec!["Ich möchte Blumen bestellen", "Blumen bitte"],
        },
        Definitions {
            case: "the threshold at the published maximum, no utterances",
            locale_id: "ja_JP",
            threshold: 1.0,
            intent_name: "CheckBalance",
            utterances: vec![],
        },
        Definitions {
            case: "a locale id with a numeric region subtag, three utterances",
            locale_id: "es_419",
            threshold: 0.75,
            intent_name: "Transferir-Fondos",
            utterances: vec![
                "Quiero transferir fondos",
                "Transferir dinero",
                "Hacer una transferencia",
            ],
        },
    ]
}

/// The paths an archive holds, for a message that has to say what was there instead.
fn paths_of(entries: &[(String, String)]) -> Vec<String> {
    entries.iter().map(|(path, _)| path.clone()).collect()
}

/// The `sampleUtterances` a definition file carries for an intent created with
/// `utterances` — the member is left out entirely when the intent holds none, which is the
/// same as an absent member on the wire.
fn expected_utterances(utterances: &[&str]) -> Value {
    if utterances.is_empty() {
        return Value::Null;
    }
    Value::Array(
        utterances
            .iter()
            .map(|utterance| json!({ "utterance": utterance }))
            .collect(),
    )
}

#[tokio::test]
async fn an_exported_locale_definition_carries_the_values_it_was_created_with() {
    let router = emulator();
    let bot_name = "ArchiveDefinitionsBot";
    let bot_id = create_bot(&router, &create_body(bot_name, 300, json!({}))).await;
    let cases = definition_cases();

    // Each row gets its OWN locale of the same draft version, created with its own
    // threshold and holding its own intent, so no two rows share a stored value.
    let mut intent_ids: Vec<String> = Vec::new();
    for case in &cases {
        let (status, created) = call(
            &router,
            "PUT",
            &locales_uri(&bot_id, "DRAFT"),
            Some(locale_body(case.locale_id, case.threshold, json!({}))),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {:?}: expected CreateBotLocale to answer 202, got {status} {created:?}",
            case.case
        );
        let utterances = expected_utterances(&case.utterances);
        let extra = if utterances.is_null() {
            json!({})
        } else {
            json!({ "sampleUtterances": utterances })
        };
        intent_ids.push(
            create_intent(
                &router,
                &bot_id,
                case.locale_id,
                &intent_body(case.intent_name, extra),
            )
            .await,
        );
    }

    // Every export is submitted first, so the span the clock owes each job runs alongside
    // the others rather than one after another.
    let mut submitted: Vec<String> = Vec::new();
    for case in &cases {
        let body = json!({
            "resourceSpecification": {
                "botLocaleExportSpecification": {
                    "botId": bot_id,
                    "botVersion": "DRAFT",
                    "localeId": case.locale_id,
                },
            },
            "fileFormat": "LexJson",
        });
        let (status, created) = call(&router, "PUT", EXPORTS_URI, Some(body)).await;
        assert_eq!(
            status, 202,
            "case {:?}: expected CreateExport to answer 202, got {status} {created:?}",
            case.case
        );
        submitted.push(text(&created, "exportId"));
    }

    for ((case, export_id), intent_id) in cases.iter().zip(&submitted).zip(&intent_ids) {
        let name = case.case;

        // A specification that resolved reaches the status in which the export is ready to
        // download, and states no reason for a failure that did not happen.
        let described = completed_export(&router, name, export_id).await;
        assert_eq!(
            member(&described, "failureReasons"),
            Value::Null,
            "case {name:?}: a job whose archive was assembled states no reason for a \
             failure, got {described:?}"
        );

        // The address it announces serves the archive itself.
        let bytes = archive_bytes(&router, name, &described).await;
        assert_eq!(
            bytes.get(..ZIP_LOCAL_FILE_HEADER.len()),
            Some(&ZIP_LOCAL_FILE_HEADER[..]),
            "case {name:?}: the download must open with a zip local-file-header signature, \
             got {:?} of {} bytes",
            bytes.get(..ZIP_LOCAL_FILE_HEADER.len()),
            bytes.len()
        );
        let entries = entries(name, &bytes);

        // The LOCALE's definition, keyed by the bot's name and the locale, carries the
        // locale it is for and the threshold the locale was created with.
        let locale_root = format!(
            "{bot_name}/{}/{}",
            state::BOT_LOCALES_DIRECTORY,
            case.locale_id
        );
        let locale_path = format!("{locale_root}/{}", state::BOT_LOCALE_DEFINITION_FILE);
        let locale = document(&entries, &locale_path).unwrap_or_else(|| {
            panic!(
                "case {name:?}: the archive must hold {locale_path}, got {:?}",
                paths_of(&entries)
            )
        });
        assert_eq!(
            text(&locale, "identifier"),
            case.locale_id,
            "case {name:?}: the locale's definition must name the locale exported, got \
             {locale:?}"
        );
        assert_eq!(
            member(&locale, "nluConfidenceThreshold"),
            json!(case.threshold),
            "case {name:?}: the locale's definition must carry the threshold the locale was \
             created with, got {locale:?}"
        );

        // The INTENT's definition, keyed by the intent's name, carries what CreateIntent
        // was given and the id that call minted.
        let intent_path = format!(
            "{locale_root}/{}/{}/{}",
            state::INTENTS_DIRECTORY,
            case.intent_name,
            state::INTENT_DEFINITION_FILE
        );
        let intent = document(&entries, &intent_path).unwrap_or_else(|| {
            panic!(
                "case {name:?}: the archive must hold {intent_path}, got {:?}",
                paths_of(&entries)
            )
        });
        assert_eq!(
            (text(&intent, "name"), text(&intent, "identifier")),
            (case.intent_name.to_string(), intent_id.clone()),
            "case {name:?}: the intent's definition must carry the name and id it was \
             created under, got {intent:?}"
        );
        assert_eq!(
            member(&intent, "sampleUtterances"),
            expected_utterances(&case.utterances),
            "case {name:?}: the intent's definition must carry exactly the utterances \
             CreateIntent was given, got {intent:?}"
        );
    }
}

// --- the import side of the same archive ------------------------------------------------

/// `CreateUploadUrl`'s URI (`POST /createuploadurl`).
const UPLOAD_URL_URI: &str = "/createuploadurl";

/// `StartImport`'s URI (`PUT /imports`); `DescribeImport` is `GET /imports/{importId}`.
const IMPORTS_URI: &str = "/imports";

/// The IAM role an import specification names, taken from the body the bot suite creates a
/// bot with, so one role ARN is stated in one place.
fn role_arn() -> String {
    text(&create_body("RoleProbe", 300, json!({})), "roleArn")
}

/// Ask for an upload URL and answer the `importId` and the address it was issued with,
/// asserting both are what the model declares for them.
async fn issued_upload(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let (status, issued) = call(router, "POST", UPLOAD_URL_URI, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateUploadUrl to answer 200, got {status} {issued:?}"
    );
    let import_id = text(&issued, "importId");
    assert!(
        import_id.len() == 10 && import_id.chars().all(|c| c.is_ascii_alphanumeric()),
        "case {case:?}: the importId must match the modelled Id shape (len 10..10, \
         ^[0-9a-zA-Z]+$), got {import_id:?}"
    );
    let upload_url = text(&issued, "uploadUrl");
    assert!(
        (1..=1024).contains(&upload_url.len()) && upload_url.starts_with("https://"),
        "case {case:?}: the uploadUrl must be an address of at most 1024 characters a \
         caller can follow, got {upload_url:?}"
    );
    (import_id, upload_url)
}

/// Write `archive` to one address this emulator handed out, exactly as it was handed out,
/// and answer the status and body of the answer.
async fn upload(router: &MultiServiceRouter, method: &str, url: &str, archive: &[u8]) -> (u16, String) {
    let host = url
        .parse::<http::Uri>()
        .ok()
        .and_then(|uri| uri.authority().map(ToString::to_string))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(url)
        .header("host", host)
        .header("content-length", archive.len().to_string())
        .body(bytes::Bytes::copy_from_slice(archive))
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(&response.into_body()).into_owned(),
    )
}

/// The archive an export of `specification` hands out: submitted, polled until it is ready,
/// and downloaded through the address the read announces for it.
async fn exported_archive(
    router: &MultiServiceRouter,
    case: &str,
    specification: Value,
) -> Vec<u8> {
    let body = json!({ "resourceSpecification": specification, "fileFormat": "LexJson" });
    let (status, created) = call(router, "PUT", EXPORTS_URI, Some(body.clone())).await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected CreateExport to answer 202, got {status} {created:?}"
    );
    let export_id = text(&created, "exportId");
    let described = completed_export(router, case, &export_id).await;
    archive_bytes(router, case, &described).await
}

/// Issue an upload, write `archive` to the address it was issued with, and answer the
/// `importId` the archive is held against.
async fn uploaded_archive(router: &MultiServiceRouter, case: &str, archive: &[u8]) -> String {
    let (import_id, upload_url) = issued_upload(router, case).await;
    let (status, body) = upload(router, "PUT", &upload_url, archive).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the upload of {} bytes to be taken, got {status} {body:?}",
        archive.len()
    );
    import_id
}

/// Start one import and answer the status and body of the answer.
async fn start_import(
    router: &MultiServiceRouter,
    import_id: &str,
    specification: Value,
    merge_strategy: &str,
) -> (u16, Value) {
    call(
        router,
        "PUT",
        IMPORTS_URI,
        Some(json!({
            "importId": import_id,
            "resourceSpecification": specification,
            "mergeStrategy": merge_strategy,
        })),
    )
    .await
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
            call(router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeImport to answer 200, got {status} {described:?}"
        );
        let reported = text(&described, "importStatus");
        if reported != state::IMPORT_STATUS_IN_PROGRESS {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected import {import_id} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A `botImportSpecification` naming `bot_name`, carrying the members the model requires.
fn bot_import(bot_name: &str) -> Value {
    json!({
        "botImportSpecification": {
            "botName": bot_name,
            "roleArn": role_arn(),
            "dataPrivacy": { "childDirected": false },
        },
    })
}

/// A `botLocaleImportSpecification` naming one locale of one bot's draft version.
fn locale_import(bot_id: &str, locale_id: &str) -> Value {
    json!({
        "botLocaleImportSpecification": {
            "botId": bot_id,
            "botVersion": "DRAFT",
            "localeId": locale_id,
        },
    })
}

/// A `customVocabularyImportSpecification` naming one locale of one bot's draft version.
fn vocabulary_import(bot_id: &str, locale_id: &str) -> Value {
    json!({
        "customVocabularyImportSpecification": {
            "botId": bot_id,
            "botVersion": "DRAFT",
            "localeId": locale_id,
        },
    })
}

/// A zip archive carrying one custom-vocabulary file, as a caller prepares one for an
/// import of a locale's vocabulary: `rows` is the whole file, header row included.
fn vocabulary_archive(rows: &str) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    archive
        .start_file(state::CUSTOM_VOCABULARY_FILE, options)
        .expect("the vocabulary entry starts");
    std::io::Write::write_all(&mut archive, rows.as_bytes())
        .expect("the vocabulary entry is written");
    archive
        .finish()
        .expect("the archive is written")
        .into_inner()
}

/// The phrases one locale's vocabulary holds, as `ListCustomVocabularyItems` serves them:
/// one `CustomVocabularyItem` document per entry, in the order the listing serves them.
async fn listed_vocabulary(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
) -> (u16, Vec<Value>) {
    let (status, listed) = call(
        router,
        "POST",
        &format!(
            "/bots/{bot_id}/botversions/DRAFT/botlocales/{locale_id}/customvocabulary/DEFAULT/list"
        ),
        Some(json!({})),
    )
    .await;
    if status != 200 {
        return (status, Vec::new());
    }
    let items = member(&listed, "customVocabularyItems");
    let items = items
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list of items, got {listed:?}"))
        .clone();
    (status, items)
}

/// The bucket this suite stages a test set's own CSV file in, as a caller stages one in its
/// own bucket before importing a test set from it.
const TEST_SET_BUCKET: &str = "lex-import-suite-test-sets";

/// Stage `document` at one path of the object store this emulator serves, as a caller
/// staging a file does, and answer the status of the write.
async fn stage_object(router: &MultiServiceRouter, path: &str, document: &[u8]) -> u16 {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", "s3.us-east-1.amazonaws.com")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/s3/aws4_request, \
             SignedHeaders=host, Signature=0000",
        )
        .header("content-length", document.len().to_string())
        .body(bytes::Bytes::copy_from_slice(document))
        .expect("the staging request builds");
    router.dispatch(request).await.status().as_u16()
}

/// An import of a TEST SET creates the test set the staged CSV defines, and the test-set
/// reads of this service serve it: the turns it holds, the rename, the listing and the
/// delete.
///
/// RULE: `StartImport` serves every `resourceSpecification` the model declares, and a
/// `testSetImportResourceSpecification` is served by reading the CSV its
/// `importInputLocation` names and creating the test set out of it — so the job completes
/// reporting that set, and the set holds one turn per row of the file. The table that spans
/// the class of files that rule generalises over lives beside the router's suites
/// (`core/router/tests/all/lex_test_set_import_plane.rs`), where the object store the file
/// is staged in can be mounted beside this service; this case is the round trip through this
/// crate's own operations.
#[tokio::test]
async fn an_imported_test_set_is_served_by_the_test_set_reads() {
    let router = emulator();
    let case = "the imported test set";
    let csv = "Conversation Id,Source,Input,Expected Output Intent\n\
               c-1,Agent,What can I help you with?,\n\
               c-1,User,I would like to order flowers,OrderFlowers\n";
    assert_eq!(
        stage_object(&router, &format!("/{TEST_SET_BUCKET}"), b"").await,
        200,
        "expected the bucket the test set file is staged in to be created"
    );
    assert_eq!(
        stage_object(
            &router,
            &format!("/{TEST_SET_BUCKET}/input/turns.csv"),
            csv.as_bytes()
        )
        .await,
        200,
        "expected the test set file to be staged"
    );

    let (import_id, _) = issued_upload(&router, case).await;
    let specification = json!({
        "testSetImportResourceSpecification": {
            "testSetName": "ImportedTurnsSet",
            "roleArn": role_arn(),
            "modality": "Text",
            "storageLocation": {
                "s3BucketName": TEST_SET_BUCKET,
                "s3Path": "stored/ImportedTurnsSet",
            },
            "importInputLocation": {
                "s3BucketName": TEST_SET_BUCKET,
                "s3Path": "input/turns.csv",
            },
        },
    });
    let (status, started) = start_import(
        &router,
        &import_id,
        specification.clone(),
        state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
    )
    .await;
    assert_eq!(
        (status, text(&started, "importStatus")),
        (202, state::IMPORT_STATUS_IN_PROGRESS.to_string()),
        "expected StartImport to answer 202 in progress, got {status} {started:?}"
    );

    let described = settled_import(&router, case, &import_id).await;
    assert_eq!(
        (
            text(&described, "importStatus"),
            member(&described, "failureReasons"),
            text(&described, "importedResourceName"),
        ),
        (
            state::IMPORT_STATUS_COMPLETED.to_string(),
            Value::Null,
            "ImportedTurnsSet".to_string(),
        ),
        "expected the import to complete reporting the set it created, got {described:?}"
    );
    let test_set_id = text(&described, "importedResourceId");

    // The test set a read serves holds one turn per row of the staged file.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let read = loop {
        let (status, read) = call(&router, "GET", &format!("/testsets/{test_set_id}"), None).await;
        assert_eq!(
            status, 200,
            "expected DescribeTestSet to answer 200, got {status} {read:?}"
        );
        if text(&read, "status") != state::TEST_SET_STATUS_IMPORTING {
            break read;
        }
        assert!(
            Instant::now() < deadline,
            "expected the imported test set to become ready, got {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        (
            text(&read, "status"),
            text(&read, "testSetName"),
            text(&read, "modality"),
            member(&read, "numTurns"),
        ),
        (
            state::TEST_SET_STATUS_READY.to_string(),
            "ImportedTurnsSet".to_string(),
            "Text".to_string(),
            json!(2),
        ),
        "the test set must carry what the import stated and one turn per row, got {read:?}"
    );

    let (status, listed) = call(
        &router,
        "POST",
        &format!("/testsets/{test_set_id}/records"),
        Some(json!({})),
    )
    .await;
    let records = member(&listed, "testSetRecords");
    let records = records.as_array().cloned().unwrap_or_default();
    assert_eq!(
        (status, records.len()),
        (200, 2),
        "expected one record per row of the staged file, got {listed:?}"
    );
    assert_eq!(
        (
            text(
                &member(&member(&records[0], "turnSpecification"), "agentTurn"),
                "agentPrompt"
            ),
            text(
                &member(
                    &member(
                        &member(&member(&records[1], "turnSpecification"), "userTurn"),
                        "input"
                    ),
                    "utteranceInput"
                ),
                "textInput"
            ),
        ),
        (
            "What can I help you with?".to_string(),
            "I would like to order flowers".to_string(),
        ),
        "the records must carry the turns the file states, got {records:?}"
    );

    // A rename is what the reads serve afterwards, and a delete leaves nothing to read.
    let (status, renamed) = call(
        &router,
        "PUT",
        &format!("/testsets/{test_set_id}"),
        Some(json!({ "testSetName": "RenamedTurnsSet" })),
    )
    .await;
    assert_eq!(
        (status, text(&renamed, "testSetName"), member(&renamed, "numTurns")),
        (200, "RenamedTurnsSet".to_string(), json!(2)),
        "expected UpdateTestSet to answer the new name over the same turns, got {status} \
         {renamed:?}"
    );
    let (status, listed) = call(&router, "POST", "/testsets", Some(json!({}))).await;
    let names: Vec<String> = member(&listed, "testSets")
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|summary| text(summary, "testSetName"))
        .collect();
    assert_eq!(
        (status, names),
        (200, vec!["RenamedTurnsSet".to_string()]),
        "expected ListTestSets to serve the renamed set, got {listed:?}"
    );
    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("/testsets/{test_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "expected DeleteTestSet to answer 204, got {status} {deleted:?}"
    );
    let (status, gone) = call(&router, "GET", &format!("/testsets/{test_set_id}"), None).await;
    assert_eq!(
        (status, error_code(&gone)),
        (404, "ResourceNotFoundException"),
        "expected the deleted test set to be gone, got {status} {gone:?}"
    );
}

/// An import of a locale's CUSTOM VOCABULARY creates the phrases the uploaded archive
/// carries, and what it created is what a read of this service serves.
///
/// RULE: `StartImport` serves every `resourceSpecification` the model declares, and a
/// `customVocabularyImportSpecification` is served by reading the vocabulary file the
/// archive carries and creating its phrases in the locale the specification names — under
/// ids this control plane mints — so `DescribeCustomVocabularyMetadata` reports the
/// vocabulary and `ListCustomVocabularyItems` serves those very phrases.
///
/// The rows differ along what the rule generalises over: the merge strategy the import is
/// started under (the one that replaces what the locale held, and the one that adds to it),
/// and the phrases each file carries — one stating a weight and a display form, one stating
/// neither, and one repeating a phrase the locale already holds.
#[tokio::test]
async fn an_imported_custom_vocabulary_is_served_by_the_vocabulary_reads() {
    let router = emulator();
    let bot_id = create_bot(&router, &create_body("VocabularyBot", 300, json!({}))).await;
    let (status, created) = call(
        &router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(FILLED_LOCALE, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected the locale the vocabulary is imported into to be created, got {status} \
         {created:?}"
    );

    // Before any import, the locale holds no custom vocabulary at all.
    let (status, _) = listed_vocabulary(&router, "before the import", &bot_id, FILLED_LOCALE).await;
    assert_eq!(
        status, 404,
        "a locale that holds no custom vocabulary must have none to list, got {status}"
    );

    /// One row of the vocabulary table: the file's rows, the strategy it is imported under,
    /// and the phrases the locale must then hold — `(phrase, weight, displayAs)` each.
    struct Vocabulary {
        case: &'static str,
        rows: &'static str,
        merge_strategy: &'static str,
        expected: Vec<(&'static str, Value, Value)>,
    }
    let cases: [Vocabulary; 3] = [
        Vocabulary {
            case: "a file stating a weight and a display form",
            rows: "Phrase\tWeight\tDisplayAs\nTulips\t2\tTulips\n",
            merge_strategy: state::MERGE_STRATEGY_OVERWRITE,
            expected: vec![("Tulips", json!(2), json!("Tulips"))],
        },
        Vocabulary {
            case: "a file stating neither, which overwrites what the locale held",
            rows: "Phrase\tWeight\tDisplayAs\nRoses\t\t\n",
            merge_strategy: state::MERGE_STRATEGY_OVERWRITE,
            expected: vec![("Roses", Value::Null, Value::Null)],
        },
        Vocabulary {
            case: "a file appended to what the locale holds, repeating one of its phrases",
            rows: "Phrase\tWeight\tDisplayAs\nRoses\t3\t\nLilies\t1\tLilies\n",
            merge_strategy: state::MERGE_STRATEGY_APPEND,
            expected: vec![
                ("Roses", Value::Null, Value::Null),
                ("Lilies", json!(1), json!("Lilies")),
            ],
        },
    ];

    for Vocabulary {
        case,
        rows,
        merge_strategy,
        expected,
    } in cases
    {
        let archive = vocabulary_archive(rows);
        let import_id = uploaded_archive(&router, case, &archive).await;
        let (status, started) = start_import(
            &router,
            &import_id,
            vocabulary_import(&bot_id, FILLED_LOCALE),
            merge_strategy,
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected StartImport to answer 202, got {status} {started:?}"
        );
        let described = settled_import(&router, case, &import_id).await;
        assert_eq!(
            (
                text(&described, "importStatus"),
                member(&described, "failureReasons")
            ),
            (state::IMPORT_STATUS_COMPLETED.to_string(), Value::Null),
            "case {case:?}: the import must complete, got {described:?}"
        );
        // A custom vocabulary has no id of its own, so the job reports the locale it was
        // imported into, inside the bot that holds it.
        assert_eq!(
            (
                text(&described, "importedResourceId"),
                text(&described, "importedResourceName")
            ),
            (bot_id.clone(), FILLED_LOCALE.to_string()),
            "case {case:?}: the job must report the locale the phrases landed in, got \
             {described:?}"
        );

        // The metadata read reports the vocabulary the import created.
        let (status, metadata) = call(
            &router,
            "GET",
            &format!(
                "/bots/{bot_id}/botversions/DRAFT/botlocales/{FILLED_LOCALE}\
                 /customvocabulary/DEFAULT/metadata"
            ),
            None,
        )
        .await;
        assert_eq!(
            (status, text(&metadata, "localeId")),
            (200, FILLED_LOCALE.to_string()),
            "case {case:?}: expected the vocabulary metadata of the locale, got {status} \
             {metadata:?}"
        );
        assert!(
            [
                state::CUSTOM_VOCABULARY_STATUS_IMPORTING,
                state::CUSTOM_VOCABULARY_STATUS_READY
            ]
            .contains(&text(&metadata, "customVocabularyStatus").as_str()),
            "case {case:?}: the vocabulary must report a status of an import, got {metadata:?}"
        );

        // And the phrases a listing serves are the file's own, each under a minted id.
        let (status, items) = listed_vocabulary(&router, case, &bot_id, FILLED_LOCALE).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListCustomVocabularyItems to answer 200, got {status}"
        );
        let served: Vec<(String, Value, Value)> = items
            .iter()
            .map(|item| {
                (
                    text(item, "phrase"),
                    member(item, "weight"),
                    member(item, "displayAs"),
                )
            })
            .collect();
        let wanted: Vec<(String, Value, Value)> = expected
            .iter()
            .map(|(phrase, weight, display_as)| {
                ((*phrase).to_string(), weight.clone(), display_as.clone())
            })
            .collect();
        assert_eq!(
            served, wanted,
            "case {case:?}: the listing must serve the phrases the file carries, got {items:?}"
        );
        for item in &items {
            let item_id = text(item, "itemId");
            assert!(
                item_id.len() == 10
                    && item_id
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
                "case {case:?}: the itemId minted for {:?} must be ten uppercase \
                 alphanumerics, got {item_id:?}",
                text(item, "phrase")
            );
        }
    }
}

/// The slot types one locale holds, as `ListSlotTypes` reports them: `(name, id)` per entry.
async fn listed_slot_types(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
) -> Vec<(String, String)> {
    let (status, listed) = call(
        router,
        "POST",
        &slot_types_uri(bot_id, "DRAFT", locale_id),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected ListSlotTypes to answer 200, got {status} {listed:?}"
    );
    member(&listed, "slotTypeSummaries")
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|summary| (text(summary, "slotTypeName"), text(summary, "slotTypeId")))
        .collect()
}

/// An import creates the resource its specification names out of the uploaded archive, and
/// what it creates is what a read of this service reports.
///
/// The table spans what the rule generalises over: the KIND of resource imported (a whole
/// bot and one locale of a bot), the merge strategy it is imported under, and whether the
/// name it is imported under is already taken. Each row reads the imported resource back
/// through the operations that serve it, and checks the reference every imported slot
/// carries was rewritten onto the slot type imported beside it: deleting that slot type is
/// refused as in use, which it could only be if the imported slot points at the imported
/// slot type rather than at the id the archive carried.
#[tokio::test]
async fn an_uploaded_archive_is_imported_as_the_resource_the_specification_names() {
    let router = emulator();
    let source = fixture(&router, "ImportSourceBot").await;
    // Two archives, assembled once and imported by every row that needs one: the whole
    // draft bot, and the one locale of it that holds an intent, a slot type and a slot.
    let whole_bot = exported_archive(
        &router,
        "the source bot",
        json!({
            "botExportSpecification": { "botId": source.bot_id, "botVersion": "DRAFT" },
        }),
    )
    .await;
    let one_locale = exported_archive(
        &router,
        "the source locale",
        json!({
            "botLocaleExportSpecification": {
                "botId": source.bot_id,
                "botVersion": "DRAFT",
                "localeId": FILLED_LOCALE,
            },
        }),
    )
    .await;
    // A bot to import a locale INTO: created with one locale, so the locale the archive
    // carries is one it does not hold yet.
    let host_bot_id = create_bot(&router, &create_body("ImportHostBot", 300, json!({}))).await;
    let (status, created) = call(
        &router,
        "PUT",
        &locales_uri(&host_bot_id, "DRAFT"),
        Some(locale_body(BARE_LOCALE, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected the host bot's locale to be created, got {status} {created:?}"
    );
    // A bot whose NAME an import overwrites, holding one locale of its own that the
    // overwriting definition replaces.
    let replaced_name = "ImportReplacedBot";
    let replaced_bot_id = create_bot(&router, &create_body(replaced_name, 300, json!({}))).await;
    let (status, created) = call(
        &router,
        "PUT",
        &locales_uri(&replaced_bot_id, "DRAFT"),
        Some(locale_body("fr_FR", 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected the replaced bot's locale to be created, got {status} {created:?}"
    );

    // One row of the import table.
    struct Imported<'a> {
        case: &'a str,
        /// The archive uploaded for the import.
        archive: &'a [u8],
        /// The `resourceSpecification` the import is started with.
        specification: Value,
        merge_strategy: &'a str,
        /// The locales the bot the import landed in must hold.
        locales: Vec<&'a str>,
        /// The bot the import lands in, where the specification names one; `None` where the
        /// import creates the bot itself.
        into: Option<&'a str>,
    }
    let cases: [Imported<'_>; 3] = [
        Imported {
            case: "a whole bot under a name nothing carries",
            archive: &whole_bot,
            specification: bot_import("ImportedFreshBot"),
            merge_strategy: state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
            locales: vec![BARE_LOCALE, FILLED_LOCALE],
            into: None,
        },
        Imported {
            case: "a whole bot over a bot that carries the name",
            archive: &whole_bot,
            specification: bot_import(replaced_name),
            merge_strategy: state::MERGE_STRATEGY_OVERWRITE,
            locales: vec![BARE_LOCALE, FILLED_LOCALE],
            into: Some(replaced_bot_id.as_str()),
        },
        Imported {
            case: "one locale into a bot that does not hold it",
            archive: &one_locale,
            specification: locale_import(&host_bot_id, FILLED_LOCALE),
            merge_strategy: state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
            locales: vec![FILLED_LOCALE],
            into: Some(host_bot_id.as_str()),
        },
    ];

    for Imported {
        case,
        archive,
        specification,
        merge_strategy,
        locales,
        into,
    } in cases
    {
        let import_id = uploaded_archive(&router, case, archive).await;
        let (status, started) =
            start_import(&router, &import_id, specification.clone(), merge_strategy).await;
        assert_eq!(
            (status, text(&started, "importStatus")),
            (202, state::IMPORT_STATUS_IN_PROGRESS.to_string()),
            "case {case:?}: expected StartImport to answer 202 in progress, got {status} \
             {started:?}"
        );
        assert_eq!(
            (
                text(&started, "importId"),
                text(&started, "mergeStrategy"),
                member(&started, "resourceSpecification")
            ),
            (
                import_id.clone(),
                merge_strategy.to_string(),
                specification.clone()
            ),
            "case {case:?}: StartImport must report back what it was started with, got \
             {started:?}"
        );

        let described = settled_import(&router, case, &import_id).await;
        assert_eq!(
            (
                text(&described, "importStatus"),
                member(&described, "failureReasons")
            ),
            (state::IMPORT_STATUS_COMPLETED.to_string(), Value::Null),
            "case {case:?}: an import that was applied must complete without a reason for a \
             failure that did not happen, got {described:?}"
        );

        // The resource the job reports is the resource a read of this service finds.
        let imported_id = text(&described, "importedResourceId");
        let bot_id = into.map(str::to_string).unwrap_or_else(|| imported_id.clone());
        let (status, bot) = call(&router, "GET", &format!("/bots/{bot_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the imported bot must be there to read, got {status} {bot:?}"
        );
        assert_eq!(
            text(&bot, "botName"),
            text(&described, "importedResourceName"),
            "case {case:?}: the job must name the bot the import left behind, got \
             {described:?} {bot:?}"
        );

        for locale_id in &locales {
            let (status, locale) =
                call(&router, "GET", &locale_uri(&bot_id, "DRAFT", locale_id), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the imported locale {locale_id} must be there to read, got \
                 {status} {locale:?}"
            );
        }

        // The filled locale's intent, slot type and slot came with it: the locale reports
        // the intents it holds (the fallback intent Amazon Lex adds to a locale and the one
        // the source bot was given), and the slot type is readable under the id this import
        // minted for it.
        let (status, filled) = call(
            &router,
            "GET",
            &locale_uri(&bot_id, "DRAFT", FILLED_LOCALE),
            None,
        )
        .await;
        assert_eq!(
            (status, member(&filled, "intentsCount"), member(&filled, "slotTypesCount")),
            (200, json!(2), json!(1)),
            "case {case:?}: the imported locale must hold what the archive defined, got \
             {status} {filled:?}"
        );
        let slot_types = listed_slot_types(&router, &bot_id, FILLED_LOCALE).await;
        let (name, slot_type_id) = slot_types
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the imported locale must hold a slot type"));
        assert_eq!(
            name, SLOT_TYPE_NAME,
            "case {case:?}: the imported slot type must carry the name the archive stated, \
             got {slot_types:?}"
        );
        assert_ne!(
            slot_type_id, source.slot_type_id,
            "case {case:?}: an imported resource carries an identifier this control plane \
             minted, not the one the archive carried, got {slot_type_id:?}"
        );
        let (status, described_type) = call(
            &router,
            "GET",
            &slot_type_uri(&bot_id, "DRAFT", FILLED_LOCALE, &slot_type_id),
            None,
        )
        .await;
        assert_eq!(
            (status, member(&described_type, "slotTypeValues")),
            (
                200,
                json!([{ "sampleValue": { "value": "roses" } }])
            ),
            "case {case:?}: the imported slot type must carry the values the archive stated, \
             got {status} {described_type:?}"
        );
        // The imported slot elicits values for the imported slot type: that is the only way
        // this delete can be refused as in use.
        let (status, refused) = call(
            &router,
            "DELETE",
            &slot_type_uri(&bot_id, "DRAFT", FILLED_LOCALE, &slot_type_id),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&refused)),
            (409, "ConflictException"),
            "case {case:?}: the imported slot must reference the imported slot type, got \
             {status} {refused:?}"
        );
    }
}

/// An `importId` this service did not issue names no import at all: the start is refused
/// with the modelled `ResourceNotFoundException` and this service's one sentence for a
/// resource it does not hold, and nothing is created for it.
///
/// The rows differ in WHY the id resolves to nothing — an id nothing ever issued, an id an
/// import has already consumed — and in the parent a specification names that this control
/// plane does not hold, which is the same class of refusal.
#[tokio::test]
async fn start_import_refuses_an_import_id_this_service_did_not_issue() {
    let router = emulator();
    let source = fixture(&router, "RefusalSourceBot").await;
    let whole_bot = exported_archive(
        &router,
        "the source bot",
        json!({
            "botExportSpecification": { "botId": source.bot_id, "botVersion": "DRAFT" },
        }),
    )
    .await;
    // An id that was issued and then consumed by an import, so a second start under it
    // reaches nothing.
    let consumed = uploaded_archive(&router, "the consumed id", &whole_bot).await;
    let (status, started) = start_import(
        &router,
        &consumed,
        bot_import("ConsumedImportBot"),
        state::MERGE_STRATEGY_OVERWRITE,
    )
    .await;
    assert_eq!(
        status, 202,
        "the first start under an issued id must be accepted, got {status} {started:?}"
    );

    // (case, the importId started under, the specification, the bot name no bot may carry
    //  after the refusal)
    let cases: [(&str, String, Value, Option<&str>); 4] = [
        (
            "an import id nothing ever issued",
            "0123456789".to_string(),
            bot_import("NeverImportedBot"),
            Some("NeverImportedBot"),
        ),
        (
            "another import id nothing ever issued",
            "zzzzzzzzzz".to_string(),
            bot_import("StillNotImportedBot"),
            Some("StillNotImportedBot"),
        ),
        (
            "an import id an import has already consumed",
            consumed.clone(),
            bot_import("TwiceImportedBot"),
            Some("TwiceImportedBot"),
        ),
        (
            "a locale import naming a bot this control plane does not hold",
            uploaded_archive(&router, "the absent parent", &whole_bot).await,
            locale_import("0123456789", FILLED_LOCALE),
            None,
        ),
    ];

    for (case, import_id, specification, absent_bot_name) in cases {
        let (status, refused) = start_import(
            &router,
            &import_id,
            specification,
            state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
        )
        .await;
        assert_eq!(
            (status, error_code(&refused)),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the resource-not-found refusal, got {status} {refused:?}"
        );
        assert_eq!(
            text(&refused, "message"),
            state::RESOURCE_NOT_FOUND_MESSAGE,
            "case {case:?}: the refusal must state the service's sentence for a resource it \
             does not hold, got {refused:?}"
        );
        // The refusal left no import to read, either.
        let (read, described) =
            call(&router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        let left_a_job = read == 200 && text(&described, "importId") == import_id;
        assert!(
            !left_a_job || import_id == consumed,
            "case {case:?}: a refused start must record no import, got {read} {described:?}"
        );
        // And no bot named after what the import asked for.
        if let Some(bot_name) = absent_bot_name {
            let (read, listed) = call(
                &router,
                "POST",
                "/bots",
                Some(json!({
                    "filters": [{ "name": "BotName", "values": [bot_name], "operator": "EQ" }],
                })),
            )
            .await;
            assert_eq!(
                (read, member(&listed, "botSummaries")),
                (200, json!([])),
                "case {case:?}: a refused start must leave no bot named {bot_name:?}, got \
                 {read} {listed:?}"
            );
        }
    }
}

/// A READ of an import this store holds no job under is refused with the sentence that read
/// states for an import it cannot find, and that sentence is not the one the bot-scoped
/// reads state.
///
/// The rows differ in the FORM of the well-formed id the read names — the modelled `Id` is
/// `@length` 10..10 and `@pattern` `^[0-9a-zA-Z]+$`
/// (`smithy_query(query="operation",operation="DescribeImport")`), so digits only, lower
/// case only, upper case only and a mixture are all ids that reach the lookup rather than
/// the boundary — and in WHY the store holds no job under the id: one nothing ever issued,
/// and one this service issued a write URL for that no import was started under. The last
/// of them is then started, and the SAME read serves it, so what the rows assert is the
/// lookup finding nothing rather than a route that refuses every id.
#[tokio::test]
async fn describe_import_refuses_an_import_id_no_job_is_recorded_under() {
    let router = emulator();
    // The sentence itself, stated here as the wire text a client branches on, so a drift of
    // the constant away from what the service words this refusal with fails here too.
    assert_eq!(
        state::IMPORT_NOT_FOUND_MESSAGE,
        "Unable to describe the specified Resource because it couldn't be found",
        "the import read's sentence is fixed text, got {:?}",
        state::IMPORT_NOT_FOUND_MESSAGE
    );
    // An id this service DID issue a write URL for. Until an import is started under it, it
    // names an upload rather than a job, so a read of it is a read of an import that is not
    // there.
    let (issued, _) = issued_upload(&router, "an issued id no import was started under").await;

    let cases: [(&str, String); 5] = [
        ("ten digits", "0123456789".to_string()),
        ("ten lower-case letters", "abcdefghij".to_string()),
        ("ten upper-case letters", "ABCDEFGHIJ".to_string()),
        ("digits and both cases", "A1b2C3d4E5".to_string()),
        ("an issued id no import was started under", issued.clone()),
    ];

    for (case, import_id) in cases {
        let (status, refused) =
            call(&router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        assert_eq!(
            (status, error_code(&refused)),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the modelled 404 refusal, got {status} {refused:?}"
        );
        let message = text(&refused, "message");
        assert_eq!(
            message,
            state::IMPORT_NOT_FOUND_MESSAGE,
            "case {case:?}: expected this read's sentence for an import it cannot find, got \
             {message:?}"
        );
        // It is the IMPORT read's own sentence, not the crate-wide one the bot-scoped reads
        // state.
        assert_ne!(
            message, state::RESOURCE_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the import read's own sentence, got {message:?}"
        );
        // Fixed text in its entirety: nothing the request carried reaches it.
        assert!(
            !message.contains(&import_id),
            "case {case:?}: the sentence names no identifier, got {message:?}"
        );
    }

    // A bot-scoped read of the same store, for contrast: that one states the crate-wide
    // sentence, so the two refusals are told apart by their text and not only by their
    // status.
    let (status, bot) = call(&router, "GET", "/bots/ABCDEFGHIJ", None).await;
    assert_eq!(
        (status, text(&bot, "message")),
        (404, state::RESOURCE_NOT_FOUND_MESSAGE.to_string()),
        "a bot-scoped read states the crate-wide not-found sentence, got {status} {bot:?}"
    );

    // The same read serves the import once one IS recorded under that issued id. Nothing was
    // uploaded to the address the id was issued with, so the recorded job reports why — and a
    // job a read reports is exactly what the rows above found nothing of.
    let (status, started) = start_import(
        &router,
        &issued,
        bot_import("DescribedImportBot"),
        state::MERGE_STRATEGY_OVERWRITE,
    )
    .await;
    assert_eq!(
        status, 202,
        "the start under an issued id must be accepted, got {status} {started:?}"
    );
    let (status, described) = call(&router, "GET", &format!("{IMPORTS_URI}/{issued}"), None).await;
    assert_eq!(
        (status, text(&described, "importId")),
        (200, issued.clone()),
        "the recorded import must be served by the same read, got {status} {described:?}"
    );
}

/// An import that cannot be applied leaves the store exactly as it was and reports the
/// reasons on the job — and a request the operation refuses outright records no job at all.
///
/// The rows differ in WHAT cannot be applied: an id whose URL nothing was uploaded to, an
/// upload that is not an archive at all, and a name that is taken under the strategy that
/// "existing resources are not overwritten and the import fails".
#[tokio::test]
async fn an_import_that_cannot_be_applied_reports_why_and_changes_nothing() {
    let router = emulator();
    let source = fixture(&router, "FailureSourceBot").await;
    let whole_bot = exported_archive(
        &router,
        "the source bot",
        json!({
            "botExportSpecification": { "botId": source.bot_id, "botVersion": "DRAFT" },
        }),
    )
    .await;

    // (case, what was uploaded to the issued address, the specification, the merge strategy)
    let cases: [(&str, Option<&[u8]>, Value, &str); 3] = [
        (
            "an issued id nothing was uploaded to",
            None,
            bot_import("NothingUploadedBot"),
            state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
        ),
        (
            "an upload that is not a zip archive",
            Some(b"this is not a zip archive"),
            bot_import("NotAnArchiveBot"),
            state::MERGE_STRATEGY_OVERWRITE,
        ),
        (
            "an archive imported over a name that is taken, which that strategy does not \
             overwrite",
            Some(&whole_bot),
            bot_import(&source.bot_name),
            state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
        ),
    ];

    for (case, uploaded, specification, merge_strategy) in cases {
        let import_id = match uploaded {
            Some(archive) => uploaded_archive(&router, case, archive).await,
            None => issued_upload(&router, case).await.0,
        };
        let (status, started) =
            start_import(&router, &import_id, specification, merge_strategy).await;
        assert_eq!(
            status, 202,
            "case {case:?}: a start under an issued id must record a job, got {status} \
             {started:?}"
        );
        let described = settled_import(&router, case, &import_id).await;
        assert_eq!(
            text(&described, "importStatus"),
            state::IMPORT_STATUS_FAILED,
            "case {case:?}: an import that could not be applied must fail, got {described:?}"
        );
        let reasons = member(&described, "failureReasons");
        assert!(
            reasons
                .as_array()
                .is_some_and(|reasons| reasons.len() == 1 && reasons[0].is_string()),
            "case {case:?}: a failed import must report why, got {described:?}"
        );
        assert_eq!(
            (
                member(&described, "importedResourceId"),
                member(&described, "importedResourceName")
            ),
            (Value::Null, Value::Null),
            "case {case:?}: an import that created nothing must report no resource, got \
             {described:?}"
        );
    }

    // The bot the last row would have overwritten is untouched: it still holds the locales
    // and the slot type it was created with.
    let (status, described) = call(
        &router,
        "GET",
        &locale_uri(&source.bot_id, "DRAFT", FILLED_LOCALE),
        None,
    )
    .await;
    assert_eq!(
        (status, member(&described, "slotTypesCount")),
        (200, json!(1)),
        "a failed import must leave the bot that carried the name as it was, got {status} \
         {described:?}"
    );
    let slot_types = listed_slot_types(&router, &source.bot_id, FILLED_LOCALE).await;
    assert_eq!(
        slot_types,
        vec![(SLOT_TYPE_NAME.to_string(), source.slot_type_id.clone())],
        "a failed import must leave the slot type the bot already held under its own id"
    );

    // A request the operation refuses outright records no job: the strategy that ADDS the
    // archive's content applies to a resource whose content is a list of items, and a bot is
    // defined by the archive rather than accumulated.
    let import_id = uploaded_archive(&router, "appending a bot archive", &whole_bot).await;
    let (status, refused) = start_import(
        &router,
        &import_id,
        bot_import("AppendedBot"),
        state::MERGE_STRATEGY_APPEND,
    )
    .await;
    assert_eq!(
        (status, error_code(&refused)),
        (400, "ValidationException"),
        "appending a bot archive must be refused, got {status} {refused:?}"
    );
    assert_eq!(
        text(&refused, "message"),
        state::merge_strategy_not_valid(state::MERGE_STRATEGY_APPEND),
        "the refusal must name the strategy the request carried, got {refused:?}"
    );
    let (read, described) = call(&router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
    assert_eq!(
        (read, error_code(&described)),
        (404, "ResourceNotFoundException"),
        "a refused start must record no import, got {read} {described:?}"
    );
}

/// The address `CreateUploadUrl` hands out is the archive OBJECT's own address, and the
/// object written there is what the import under that id reads: two calls issue two ids at
/// two addresses, a plain `PUT` of the archive to an issued address is taken, a second write
/// to the same address replaces the first, and an address carrying an id this service never
/// issued leaves no import to start under it.
#[tokio::test]
async fn an_issued_upload_address_takes_the_archive_and_nothing_else() {
    let router = emulator();
    let source = fixture(&router, "UploadAddressBot").await;
    let whole_bot = exported_archive(
        &router,
        "the source bot",
        json!({
            "botExportSpecification": { "botId": source.bot_id, "botVersion": "DRAFT" },
        }),
    )
    .await;
    let (first, first_url) = issued_upload(&router, "the first issued id").await;
    let (second, second_url) = issued_upload(&router, "the second issued id").await;
    assert_ne!(
        first, second,
        "each call must issue its own importId, got {first:?} twice"
    );
    assert_ne!(
        first_url, second_url,
        "each issued id must be addressed at its own URL, got {first_url:?} twice"
    );

    // (case, the bytes written, the address they are written to)
    let never_issued_id = "0123456789";
    let never_issued = first_url.replace(&first, never_issued_id);
    let cases: [(&str, &[u8], &str); 3] = [
        (
            "a plain PUT of an archive to an issued address",
            b"not an archive yet",
            &first_url,
        ),
        (
            "a second archive written to the same address, which replaces the first",
            &whole_bot,
            &first_url,
        ),
        (
            "an archive written to the address of an id nothing issued",
            &whole_bot,
            &never_issued,
        ),
    ];

    for (case, archive, url) in cases {
        let (status, body) = upload(&router, "PUT", url, archive).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a plain PUT of the archive to the address this emulator \
             announced must be taken, got {status} {body:?}"
        );
    }

    // The import under the issued id reads the object written LAST to its address, so the
    // bot the archive defines is created and the job completes.
    let (status, started) = start_import(
        &router,
        &first,
        bot_import("UploadedTwiceBot"),
        state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
    )
    .await;
    assert_eq!(
        status, 202,
        "the start under the issued id must be accepted, got {status} {started:?}"
    );
    let described = settled_import(&router, "the replaced archive", &first).await;
    assert_eq!(
        (
            text(&described, "importStatus"),
            member(&described, "failureReasons")
        ),
        (state::IMPORT_STATUS_COMPLETED.to_string(), Value::Null),
        "the import must read the archive written last to the issued address, got \
         {described:?}"
    );

    // And an object written at the address of an id this service never issued is no import:
    // the id resolves to nothing, so the start is refused and no bot is created for it.
    let (status, refused) = start_import(
        &router,
        never_issued_id,
        bot_import("NeverIssuedUploadBot"),
        state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
    )
    .await;
    assert_eq!(
        (status, error_code(&refused)),
        (404, "ResourceNotFoundException"),
        "an id this service never issued must leave no import to start, got {status} \
         {refused:?}"
    );
}

/// The base URL the verifying router below announces its addresses against, and the host
/// every request to it carries — so a signature is computed over the host the caller dialled.
const VERIFYING_BASE: &str = "https://models-v2-lex.us-east-1.amazonaws.com";

/// The Region the control-plane calls of that router are signed for.
const VERIFYING_REGION: &str = "us-east-1";

/// The signing name the emulator verifies the request behind a pre-signed upload address
/// under: the address is "a pre-signed S3 write URL", so the service that serves and
/// verifies the write is the object store.
const VERIFYING_SIGNING_NAME: &str = "lex";

/// The query field a pre-signed address carries its signature in.
const SIGNATURE_FIELD: &str = "X-Amz-Signature";

/// The query field a pre-signed address states its signed window in.
const EXPIRES_FIELD: &str = "X-Amz-Expires";

/// The header a caller must send with a pre-signed request to a service outside the Amazon
/// S3 family, which the framework's signer names on every URL it signs for a method that
/// sends a body (`smithy_server_runtime::SignedUrl::required_headers`).
const UNSIGNED_PAYLOAD: (&str, &str) = ("x-amz-content-sha256", "UNSIGNED-PAYLOAD");

/// One emulator holding this service and the object store its pre-signed addresses name, on
/// a router that VERIFIES every request signature — the `--auth on` path a developer runs
/// the emulator on.
fn verifying_emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(VERIFYING_BASE)
            .expect("the test base URL must parse"),
    );
    router.register_service(
        service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// One CONTROL-plane call on that router, SigV4-signed with the keys this emulator process
/// publishes, by the workspace's own signer.
async fn signed_control(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Value,
) -> (u16, Value) {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).expect("the test request body must serialize")
    };
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("{VERIFYING_BASE}{uri}"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("the test request must build");
    ::service_common::in_process_sigv4::sign_in_process_request_as(
        &mut request,
        VERIFYING_SIGNING_NAME,
        VERIFYING_REGION,
        &keys.access_key_id,
        &keys.secret_access_key,
    )
    .await
    .expect("the test request must sign");
    let (parts, body) = request.into_parts();
    let response = router
        .dispatch(http::Request::from_parts(parts, bytes::Bytes::from(body)))
        .await;
    let status = response.status().as_u16();
    let raw = String::from_utf8_lossy(response.body()).into_owned();
    (status, serde_json::from_str(&raw).unwrap_or(Value::Null))
}

/// Follow an announced address the way a client follows a pre-signed URL — carrying no
/// credential of its own beyond the one the URL itself carries — and answer the status.
async fn presigned_put(
    router: &MultiServiceRouter,
    url: &str,
    archive: &[u8],
    headers: &[(&str, &str)],
) -> u16 {
    let host = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let mut builder = http::Request::builder()
        .method("PUT")
        .uri(url)
        .header("host", host)
        .header("content-length", archive.len().to_string());
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::copy_from_slice(archive))
        .expect("the upload request must build");
    router.dispatch(request).await.status().as_u16()
}

/// One query field of a presented address, exactly as it was written.
fn query_field(url: &str, name: &str) -> String {
    url.split_once('?')
        .map(|(_, query)| query.to_string())
        .unwrap_or_default()
        .split('&')
        .filter_map(|pair| pair.split_once('=').map(|(f, v)| (f.to_string(), v.to_string())))
        .find_map(|(field, value)| (field == name).then_some(value))
        .unwrap_or_default()
}

/// `url` with each query pair put through `rewrite`, every other byte left as it was.
fn rewritten(url: &str, rewrite: impl Fn(&str, &str) -> Option<String>) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let pairs: Vec<String> = query
        .split('&')
        .filter_map(|pair| {
            let field = pair.split_once('=').map_or(pair, |(field, _)| field);
            rewrite(field, pair)
        })
        .collect();
    format!("{base}?{}", pairs.join("&"))
}

/// What AUTHORIZES the write behind `uploadUrl`, on an emulator that verifies request
/// signatures.
///
/// RULE: `uploadUrl` is "a pre-signed S3 write URL", so following it VERBATIM with a plain
/// `PUT` of the archive — no signing of the caller's own, no header beyond the body's own
/// length — is answered 200 and the archive is held for the import; and an address that
/// differs from the one announced in any part the signature covers takes nothing, however
/// unguessable the path looks.
///
/// The rows differ along what the rule generalises over: whether the address is followed
/// exactly as announced or differs from it, and HOW it differs (the signature field dropped,
/// one digit of it rewritten, the signed window widened, the signature presented over
/// ANOTHER issued id's path). Every refusal is also shown to have stored nothing: the import
/// started under that id reports that no archive was uploaded.
#[tokio::test]
async fn only_the_announced_upload_address_takes_the_archive() {
    let router = verifying_emulator();
    let (status, issued) = signed_control(&router, "POST", UPLOAD_URL_URI, Value::Null).await;
    assert_eq!(
        status, 200,
        "expected CreateUploadUrl to answer 200 on a verifying router, got {status} {issued:?}"
    );
    let import_id = text(&issued, "importId");
    let announced = text(&issued, "uploadUrl");
    let (other_id, other_url) = {
        let (status, issued) = signed_control(&router, "POST", UPLOAD_URL_URI, Value::Null).await;
        assert_eq!(status, 200, "expected a second issued address, got {issued:?}");
        (text(&issued, "importId"), text(&issued, "uploadUrl"))
    };
    assert_ne!(import_id, other_id, "each call must issue its own importId");

    // (case, the address presented, the headers sent with it)
    let signature = query_field(&announced, SIGNATURE_FIELD);
    let flipped: String = signature
        .chars()
        .enumerate()
        .map(|(index, digit)| match (index, digit) {
            (0, '0') => '1',
            (0, _) => '0',
            (_, digit) => digit,
        })
        .collect();
    /// One row of the presign table: the address presented, the headers sent with it and
    /// the status it must be refused with.
    struct Presented {
        case: &'static str,
        url: String,
        headers: Vec<(&'static str, &'static str)>,
        status: u16,
    }
    let refused: Vec<Presented> = vec![
        Presented {
            case: "the announced address with its signature dropped",
            url: rewritten(&announced, |field, pair| {
                (field != SIGNATURE_FIELD).then(|| pair.to_string())
            }),
            headers: Vec::new(),
            status: 403,
        },
        Presented {
            case: "the announced address with one digit of its signature rewritten",
            url: rewritten(&announced, |field, pair| {
                Some(if field == SIGNATURE_FIELD {
                    format!("{field}={flipped}")
                } else {
                    pair.to_string()
                })
            }),
            headers: Vec::new(),
            status: 403,
        },
        Presented {
            case: "the announced address with its signed window widened",
            url: rewritten(&announced, |field, pair| {
                Some(if field == EXPIRES_FIELD {
                    format!("{field}=604800")
                } else {
                    pair.to_string()
                })
            }),
            headers: Vec::new(),
            status: 403,
        },
        Presented {
            case: "this address's signature presented over another issued id's path",
            url: other_url.replace(&other_id, &import_id),
            headers: Vec::new(),
            status: 403,
        },
        Presented {
            // A header the signature does not cover cannot turn a request the emulator did
            // not sign into one it did.
            case: "the rewritten signature with an unsigned-payload marker beside it",
            url: rewritten(&announced, |field, pair| {
                Some(if field == SIGNATURE_FIELD {
                    format!("{field}={flipped}")
                } else {
                    pair.to_string()
                })
            }),
            headers: vec![UNSIGNED_PAYLOAD],
            status: 403,
        },
    ];

    for row in &refused {
        let status = presigned_put(&router, &row.url, b"an archive", &row.headers).await;
        assert_eq!(
            status, row.status,
            "case {:?}: an address the emulator did not sign for this request must be \
             refused with {}, got {status}",
            row.case, row.status
        );
    }

    // None of them stored anything: an import started under the issued id reports that no
    // archive was uploaded to the address it was issued with.
    let (status, started) = signed_control(
        &router,
        "PUT",
        IMPORTS_URI,
        json!({
            "importId": import_id,
            "resourceSpecification": bot_import("UnauthorizedUploadBot"),
            "mergeStrategy": state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "the start under the issued id must record a job, got {status} {started:?}"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let described = loop {
        let (status, described) = signed_control(
            &router,
            "GET",
            &format!("{IMPORTS_URI}/{import_id}"),
            Value::Null,
        )
        .await;
        assert_eq!(
            status, 200,
            "expected DescribeImport to answer 200, got {status} {described:?}"
        );
        if text(&described, "importStatus") != state::IMPORT_STATUS_IN_PROGRESS {
            break described;
        }
        assert!(
            Instant::now() < deadline,
            "expected import {import_id} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        text(&described, "importStatus"),
        state::IMPORT_STATUS_FAILED,
        "a refused upload must leave the import nothing to read, got {described:?}"
    );

    // And the address exactly as announced, followed with a plain `PUT` and nothing else,
    // takes the archive: the issued id was consumed by the import above, so a freshly issued
    // one is what a caller writes to.
    let (status, issued) = signed_control(&router, "POST", UPLOAD_URL_URI, Value::Null).await;
    assert_eq!(status, 200, "expected a third issued address, got {issued:?}");
    let status = presigned_put(&router, &text(&issued, "uploadUrl"), b"an archive", &[]).await;
    assert_eq!(
        status, 200,
        "the address exactly as announced must take a plain PUT of the archive, got {status}"
    );
}

// --- the batch operations over the items the imported vocabulary holds -------------------

/// The locale the batch cases import their vocabulary into.
const BATCH_LOCALE: &str = "en_US";

/// A second locale of the same bot, holding the very same phrases: a batch over one locale's
/// vocabulary must leave another locale's alone.
const OTHER_BATCH_LOCALE: &str = "de_DE";

/// `ErrorCode` members a batch over a custom vocabulary's items reports, as the model
/// declares them (`smithy_query(query="shape",shape="ErrorCode")`: DUPLICATE_INPUT |
/// RESOURCE_DOES_NOT_EXIST | RESOURCE_ALREADY_EXISTS | INTERNAL_SERVER_FAILURE). These two
/// are the ones a DELETE can report: an id the vocabulary does not hold, and an id an
/// earlier entry of the same request already named.
const RESOURCE_DOES_NOT_EXIST: &str = "RESOURCE_DOES_NOT_EXIST";

/// See [`RESOURCE_DOES_NOT_EXIST`].
const DUPLICATE_INPUT: &str = "DUPLICATE_INPUT";

/// `BatchDeleteCustomVocabularyItem`'s URI: `POST /bots/{botId}/botversions/{botVersion}
/// /botlocales/{localeId}/customvocabulary/DEFAULT/batchdelete`.
fn batch_delete_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}/customvocabulary\
         /DEFAULT/batchdelete"
    )
}

/// `DescribeCustomVocabularyMetadata`'s URI for one locale's vocabulary.
fn vocabulary_metadata_uri(bot_id: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/DRAFT/botlocales/{locale_id}/customvocabulary/DEFAULT\
         /metadata"
    )
}

/// The body `BatchDeleteCustomVocabularyItem` takes: one `CustomVocabularyEntryId` per entry,
/// each naming the `itemId` of one item of the locale's vocabulary.
fn batch_delete_body(item_ids: &[String]) -> Value {
    json!({
        "customVocabularyItemList": item_ids
            .iter()
            .map(|item_id| json!({ "itemId": item_id }))
            .collect::<Vec<Value>>(),
    })
}

/// The custom-vocabulary file a locale is imported with for the batch cases: one row per
/// phrase under the header a custom vocabulary is prepared with. The weight walks the
/// modelled 0..3 range of `CustomVocabularyItem.weight` and every second phrase carries a
/// display form, so the items a batch reports back are not all alike.
fn vocabulary_rows(phrases: &[&str]) -> String {
    let mut rows = String::from("Phrase\tWeight\tDisplayAs\n");
    for (index, phrase) in phrases.iter().enumerate() {
        let weight = index % 4;
        let display_as = if index % 2 == 0 { *phrase } else { "" };
        rows.push_str(&format!("{phrase}\t{weight}\t{display_as}\n"));
    }
    rows
}

/// Create one locale of `bot_id`'s draft version whose custom vocabulary holds `phrases`,
/// imported through the upload plane, and answer the item documents the listing then serves —
/// each under the `itemId` this control plane minted for it.
async fn imported_vocabulary(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
    phrases: &[&str],
) -> Vec<Value> {
    let (status, created) = call(
        router,
        "PUT",
        &locales_uri(bot_id, "DRAFT"),
        Some(locale_body(locale_id, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected the locale {locale_id} to be created, got {status} {created:?}"
    );
    let archive = vocabulary_archive(&vocabulary_rows(phrases));
    let import_id = uploaded_archive(router, case, &archive).await;
    let (status, started) = start_import(
        router,
        &import_id,
        vocabulary_import(bot_id, locale_id),
        state::MERGE_STRATEGY_OVERWRITE,
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected StartImport to answer 202, got {status} {started:?}"
    );
    let (status, items) = listed_vocabulary(router, case, bot_id, locale_id).await;
    assert_eq!(
        (status, items.len()),
        (200, phrases.len()),
        "case {case:?}: the locale must hold one item per imported phrase, got {status} \
         {items:?}"
    );
    items
}

/// The same, with the bot created first: answers the bot id beside those item documents.
async fn hosted_vocabulary(
    router: &MultiServiceRouter,
    case: &str,
    bot_name: &str,
    locale_id: &str,
    phrases: &[&str],
) -> (String, Vec<Value>) {
    let bot_id = create_bot(router, &create_body(bot_name, 300, json!({}))).await;
    let items = imported_vocabulary(router, case, &bot_id, locale_id, phrases).await;
    (bot_id, items)
}

/// Which id one entry of a batch names.
#[derive(Debug, Clone, Copy)]
enum Entry {
    /// The item the locale's vocabulary holds at this index of the row's phrases.
    Held(usize),
    /// An id no vocabulary of this store holds.
    Unheld(&'static str),
}

/// One row of the batch-delete table: the phrases the locale holds, the entries the request
/// names and what every one of them must report.
#[derive(Debug)]
struct BatchDelete {
    case: &'static str,
    phrases: Vec<&'static str>,
    /// The entries the request names, in the order it names them.
    entries: Vec<Entry>,
    /// The items, by index into `phrases`, the call reports under `resources`, in order.
    removed: Vec<usize>,
    /// `(the entry, the modelled ErrorCode)` per entry the call reports under `errors`, in
    /// order.
    refused: Vec<(Entry, &'static str)>,
    /// The items, by index into `phrases`, the locale still holds afterwards, in order.
    kept: Vec<usize>,
}

/// The table every batch-delete assertion runs over. The rows differ along what the rule
/// generalises over: how many items the locale holds, how many entries the request names (one
/// entry, the ten the modelled `DeleteCustomVocabularyItemsList` carries at most, and sizes
/// between), the ORDER they are named in against the order they were created in, whether an
/// entry names an id the vocabulary holds or one it does not, and whether one id is named
/// twice in the same request.
fn batch_delete_cases() -> Vec<BatchDelete> {
    vec![
        BatchDelete {
            case: "one entry naming the only item the locale holds",
            phrases: vec!["Tulips"],
            entries: vec![Entry::Held(0)],
            removed: vec![0],
            refused: Vec::new(),
            kept: Vec::new(),
        },
        BatchDelete {
            case: "entries naming held items in the reverse of the order they were created",
            phrases: vec!["Tulips", "Roses", "Lilies"],
            entries: vec![Entry::Held(2), Entry::Held(0)],
            removed: vec![2, 0],
            refused: Vec::new(),
            kept: vec![1],
        },
        BatchDelete {
            case: "an id the vocabulary does not hold beside an id it does",
            phrases: vec!["Tulips", "Roses"],
            entries: vec![Entry::Held(0), Entry::Unheld("Q0Q0Q0Q0Q0")],
            removed: vec![0],
            refused: vec![(Entry::Unheld("Q0Q0Q0Q0Q0"), RESOURCE_DOES_NOT_EXIST)],
            kept: vec![1],
        },
        BatchDelete {
            case: "every entry naming an id the vocabulary does not hold",
            phrases: vec!["Tulips"],
            // The shortest and the longest id the modelled `ItemId` carries (len 1..32),
            // neither of them an id this store minted.
            entries: vec![
                Entry::Unheld("1"),
                Entry::Unheld("ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"),
            ],
            removed: Vec::new(),
            refused: vec![
                (Entry::Unheld("1"), RESOURCE_DOES_NOT_EXIST),
                (
                    Entry::Unheld("ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"),
                    RESOURCE_DOES_NOT_EXIST,
                ),
            ],
            kept: vec![0],
        },
        BatchDelete {
            case: "an id the vocabulary holds, named twice in one request",
            phrases: vec!["Tulips", "Roses"],
            entries: vec![Entry::Held(1), Entry::Held(1)],
            removed: vec![1],
            refused: vec![(Entry::Held(1), DUPLICATE_INPUT)],
            kept: vec![0],
        },
        BatchDelete {
            case: "an id the vocabulary does not hold, named twice in one request",
            phrases: vec!["Tulips"],
            entries: vec![
                Entry::Unheld("Q0Q0Q0Q0Q0"),
                Entry::Unheld("Q0Q0Q0Q0Q0"),
                Entry::Held(0),
            ],
            removed: vec![0],
            refused: vec![
                (Entry::Unheld("Q0Q0Q0Q0Q0"), RESOURCE_DOES_NOT_EXIST),
                (Entry::Unheld("Q0Q0Q0Q0Q0"), DUPLICATE_INPUT),
            ],
            kept: Vec::new(),
        },
        BatchDelete {
            case: "the ten entries the modelled list carries at most",
            phrases: vec![
                "Tulips", "Roses", "Lilies", "Orchids", "Daisies", "Peonies", "Dahlias",
                "Freesias", "Anemones",
            ],
            entries: vec![
                Entry::Held(8),
                Entry::Held(7),
                Entry::Held(6),
                Entry::Held(5),
                Entry::Held(4),
                Entry::Held(3),
                Entry::Held(2),
                Entry::Held(1),
                Entry::Unheld("Q0Q0Q0Q0Q0"),
                Entry::Held(0),
            ],
            removed: vec![8, 7, 6, 5, 4, 3, 2, 1, 0],
            refused: vec![(Entry::Unheld("Q0Q0Q0Q0Q0"), RESOURCE_DOES_NOT_EXIST)],
            kept: Vec::new(),
        },
    ]
}

/// The sentence one refused entry states, as this operation words it: the fixed text with the
/// id that entry named in it, and nothing else of the request. It is one sentence for either
/// reason an entry could not be applied — the id is one the vocabulary does not hold, whether
/// it never held it or an earlier entry of the same request has just removed it — and the
/// entry's `errorCode` is what says which.
fn expected_message(item_id: &str) -> String {
    format!("Failed to delete resource with id: {item_id} since it does not exist.")
}

/// The entries one batch response reports under `errors`, each as
/// `(itemId, errorCode, errorMessage)` in the order the response lists them.
fn refused_entries(body: &Value) -> Vec<(String, String, String)> {
    member(body, "errors")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                text(entry, "itemId"),
                text(entry, "errorCode"),
                text(entry, "errorMessage"),
            )
        })
        .collect()
}

/// A batch over the items of a locale's custom vocabulary applies EVERY ENTRY of its list on
/// its own and reports the outcome per entry.
///
/// RULE: `BatchDeleteCustomVocabularyItem` removes each entry's item from the vocabulary of
/// the locale the path names and answers 200 reporting, per entry, either the item it removed
/// (under `resources`, in request order) or the modelled `ErrorCode` for why it could not —
/// `RESOURCE_DOES_NOT_EXIST` for an id the vocabulary does not hold, `DUPLICATE_INPUT` for an
/// id an earlier entry of the same request already named — so one entry that cannot be
/// applied costs that entry and nothing else, and what the call removed is gone from what
/// `ListCustomVocabularyItems` serves while the vocabulary itself stays.
#[tokio::test]
async fn a_vocabulary_batch_delete_reports_what_every_entry_of_the_request_did() {
    let router = emulator();

    for (index, row) in batch_delete_cases().into_iter().enumerate() {
        let (bot_id, items) = hosted_vocabulary(
            &router,
            row.case,
            &format!("VocabularyBatchBot{index}"),
            BATCH_LOCALE,
            &row.phrases,
        )
        .await;
        let id_of = |entry: Entry| match entry {
            Entry::Held(at) => text(&items[at], "itemId"),
            Entry::Unheld(item_id) => item_id.to_string(),
        };
        let named: Vec<String> = row.entries.iter().copied().map(id_of).collect();

        let (status, deleted) = call(
            &router,
            "POST",
            &batch_delete_uri(&bot_id, "DRAFT", BATCH_LOCALE),
            Some(batch_delete_body(&named)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected BatchDeleteCustomVocabularyItem to answer 200, got {status} \
             {deleted:?}",
            row.case
        );
        assert_eq!(
            (
                text(&deleted, "botId"),
                text(&deleted, "botVersion"),
                text(&deleted, "localeId")
            ),
            (bot_id.clone(), "DRAFT".to_string(), BATCH_LOCALE.to_string()),
            "case {:?}: the call must report the vocabulary it was called on, got {deleted:?}",
            row.case
        );

        // The items it removed, as they were held, in the order the request named them.
        let expected_removed: Vec<Value> = row.removed.iter().map(|at| items[*at].clone()).collect();
        assert_eq!(
            member(&deleted, "resources"),
            Value::from(expected_removed),
            "case {:?}: expected the items at {:?} to be reported as removed, got {deleted:?}",
            row.case,
            row.removed
        );

        // And one entry per entry it could not apply, under the code and the sentence for why.
        let expected_refused: Vec<(String, String, String)> = row
            .refused
            .iter()
            .map(|(entry, error_code)| {
                let item_id = id_of(*entry);
                let message = expected_message(&item_id);
                (item_id, (*error_code).to_string(), message)
            })
            .collect();
        assert_eq!(
            refused_entries(&deleted),
            expected_refused,
            "case {:?}: expected the refused entries {expected_refused:?}, got {deleted:?}",
            row.case
        );

        // What was removed is gone from the listing, and nothing else of the locale is.
        let (status, left) = listed_vocabulary(&router, row.case, &bot_id, BATCH_LOCALE).await;
        let expected_kept: Vec<Value> = row.kept.iter().map(|at| items[*at].clone()).collect();
        assert_eq!(
            (status, left),
            (200, expected_kept),
            "case {:?}: expected the items at {:?} to be all the locale still holds",
            row.case,
            row.kept
        );

        // The vocabulary itself stays, even where the batch removed every item of it.
        let (status, metadata) = call(
            &router,
            "GET",
            &vocabulary_metadata_uri(&bot_id, BATCH_LOCALE),
            None,
        )
        .await;
        assert_eq!(
            (status, text(&metadata, "localeId")),
            (200, BATCH_LOCALE.to_string()),
            "case {:?}: the locale must still hold a custom vocabulary, got {status} \
             {metadata:?}",
            row.case
        );

        // A second call naming the same entries finds nothing left to remove: the first
        // occurrence of each id is one the vocabulary no longer holds, and a repeat of it is
        // an id this very request already named.
        let (status, again) = call(
            &router,
            "POST",
            &batch_delete_uri(&bot_id, "DRAFT", BATCH_LOCALE),
            Some(batch_delete_body(&named)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the second call to answer 200, got {status} {again:?}",
            row.case
        );
        assert_eq!(
            member(&again, "resources"),
            json!([]),
            "case {:?}: the second call must remove nothing, got {again:?}",
            row.case
        );
        let mut seen: Vec<String> = Vec::new();
        let expected_again: Vec<(String, String, String)> = named
            .iter()
            .map(|item_id| {
                let error_code = if seen.contains(item_id) {
                    DUPLICATE_INPUT
                } else {
                    seen.push(item_id.clone());
                    RESOURCE_DOES_NOT_EXIST
                };
                (
                    item_id.clone(),
                    error_code.to_string(),
                    expected_message(item_id),
                )
            })
            .collect();
        assert_eq!(
            refused_entries(&again),
            expected_again,
            "case {:?}: expected every entry of the second call to be refused as \
             {expected_again:?}, got {again:?}",
            row.case
        );
    }
}

/// A batch delete naming a locale that holds no custom vocabulary at all is refused as the
/// resource this service does not hold, and removes nothing.
///
/// RULE: the vocabulary a batch is applied to is the one the request PATH names — the bot,
/// the bot version and the locale together — so a path no vocabulary of this store hangs off
/// is answered with the modelled `ResourceNotFoundException` (HTTP 404) and the sentence this
/// service states for a resource it does not hold, whatever part of the path failed to
/// resolve.
#[tokio::test]
async fn a_vocabulary_batch_delete_naming_no_vocabulary_is_refused_and_removes_nothing() {
    let router = emulator();
    let (bot_id, items) = hosted_vocabulary(
        &router,
        "the locale that holds a vocabulary",
        "VocabularyBatchRefusalBot",
        BATCH_LOCALE,
        &["Tulips", "Roses"],
    )
    .await;
    let named = vec![text(&items[0], "itemId")];

    // One row per path this store holds no custom vocabulary under.
    let misses: Vec<(&str, String)> = vec![
        (
            "a bot the store does not hold",
            batch_delete_uri("ABCDEFGHIJ", "DRAFT", BATCH_LOCALE),
        ),
        (
            "a numbered version the bot does not hold",
            batch_delete_uri(&bot_id, "7", BATCH_LOCALE),
        ),
        (
            "a locale of this bot that was never created",
            batch_delete_uri(&bot_id, "DRAFT", OTHER_BATCH_LOCALE),
        ),
        (
            "a locale id no supported locale carries",
            batch_delete_uri(&bot_id, "DRAFT", "xx_XX"),
        ),
    ];

    for (what, uri) in &misses {
        let (status, response) = call(&router, "POST", uri, Some(batch_delete_body(&named))).await;
        assert_eq!(
            status, 404,
            "case {what:?}: expected HTTP 404, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceNotFoundException",
            "case {what:?}: expected ResourceNotFoundException, got {response:?}"
        );
        assert_eq!(
            text(&response, "message"),
            state::RESOURCE_NOT_FOUND_MESSAGE,
            "case {what:?}: expected the sentence this service states for a resource it does \
             not hold, got {response:?}"
        );
    }

    // None of the refusals removed anything from the vocabulary the store does hold.
    let (status, left) = listed_vocabulary(&router, "after the refusals", &bot_id, BATCH_LOCALE).await;
    assert_eq!(
        (status, left),
        (200, items),
        "the refusals must leave the stored vocabulary exactly as it was"
    );
}

/// A batch delete reaches only the vocabulary of the locale its path names.
///
/// RULE: an `itemId` names an item of ONE locale's custom vocabulary, so the same id presented
/// against another locale — or another bot — is an id that vocabulary does not hold, and every
/// item of it stays.
#[tokio::test]
async fn a_vocabulary_batch_delete_touches_only_the_locale_its_path_names() {
    let router = emulator();
    let phrases = ["Tulips", "Roses", "Lilies"];
    let (bot_id, here) = hosted_vocabulary(
        &router,
        "the locale the batch names",
        "ScopedVocabularyBot",
        BATCH_LOCALE,
        &phrases,
    )
    .await;
    // The same phrases in another locale of the same bot, and in the same locale of another
    // bot: each vocabulary mints its own ids.
    let beside = imported_vocabulary(
        &router,
        "another locale of the same bot",
        &bot_id,
        OTHER_BATCH_LOCALE,
        &phrases,
    )
    .await;
    let (other_bot_id, elsewhere) = hosted_vocabulary(
        &router,
        "the same locale of another bot",
        "OtherScopedVocabularyBot",
        BATCH_LOCALE,
        &phrases,
    )
    .await;

    let removed = text(&here[0], "itemId");
    let (status, deleted) = call(
        &router,
        "POST",
        &batch_delete_uri(&bot_id, "DRAFT", BATCH_LOCALE),
        Some(batch_delete_body(std::slice::from_ref(&removed))),
    )
    .await;
    assert_eq!(
        (status, member(&deleted, "resources")),
        (200, Value::from(vec![here[0].clone()])),
        "the batch must remove the item of the locale it names, got {status} {deleted:?}"
    );

    // The id of an item of ANOTHER locale's vocabulary is an id this one does not hold.
    let borrowed = text(&beside[1], "itemId");
    let (status, refused) = call(
        &router,
        "POST",
        &batch_delete_uri(&bot_id, "DRAFT", BATCH_LOCALE),
        Some(batch_delete_body(std::slice::from_ref(&borrowed))),
    )
    .await;
    assert_eq!(
        (status, member(&refused, "resources")),
        (200, json!([])),
        "an id of another locale's vocabulary must remove nothing, got {status} {refused:?}"
    );
    assert_eq!(
        refused_entries(&refused),
        vec![(
            borrowed.clone(),
            RESOURCE_DOES_NOT_EXIST.to_string(),
            expected_message(&borrowed)
        )],
        "expected the id of another locale to be refused as one this vocabulary does not \
         hold, got {refused:?}"
    );

    // Only the named locale lost an item.
    let (status, left) = listed_vocabulary(&router, "the locale named", &bot_id, BATCH_LOCALE).await;
    assert_eq!(
        (status, left),
        (200, here[1..].to_vec()),
        "the named locale must have lost exactly the item the batch removed"
    );
    let (status, left) = listed_vocabulary(
        &router,
        "another locale of the same bot",
        &bot_id,
        OTHER_BATCH_LOCALE,
    )
    .await;
    assert_eq!(
        (status, left),
        (200, beside),
        "another locale of the same bot must keep every item"
    );
    let (status, left) = listed_vocabulary(
        &router,
        "the same locale of another bot",
        &other_bot_id,
        BATCH_LOCALE,
    )
    .await;
    assert_eq!(
        (status, left),
        (200, elsewhere),
        "the same locale of another bot must keep every item"
    );
}

// --- the listing and the deletion of the import jobs themselves --------------------------

/// A `botId` of the modelled `Id` shape (len 10..10, pattern `^[0-9a-zA-Z]+$`) that nothing
/// was ever created under, which is also an `importId` no job was recorded under.
const UNCREATED_ID: &str = "Zq7Lm4Xb2P";

/// List imports with `body` as the request, assert the listing was served and answer it.
async fn list_imports(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, listed) = call(router, "POST", IMPORTS_URI, Some(body.clone())).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListImports to answer 200, got {status} {listed:?}"
    );
    listed
}

/// Every `importId` a listing returned, in the order it returned them.
fn listed_import_ids(listed: &Value) -> Vec<String> {
    member(listed, "importSummaries")
        .as_array()
        .map(|entries| entries.iter().map(|entry| text(entry, "importId")).collect())
        .unwrap_or_default()
}

/// Start one import, assert it was accepted and answer the completed job's record.
async fn completed_import(
    router: &MultiServiceRouter,
    case: &str,
    import_id: &str,
    specification: Value,
    merge_strategy: &str,
) -> Value {
    let (status, started) = start_import(router, import_id, specification, merge_strategy).await;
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

/// `ListImports` is built from the import jobs this store holds — scoped by the identifiers
/// the request names, filtered by the kind of resource an import is of, ordered by the one
/// sortable attribute and paged — and a `DeleteImport` takes a job out of it while leaving
/// what that import created behind.
///
/// The rows differ along what the rule generalises over: which identifiers scope the
/// listing, and which kind of resource the filter admits.
#[tokio::test]
async fn the_import_jobs_of_a_bot_are_listed_scoped_filtered_and_paged() {
    let router = emulator();
    let case = "the imports of one bot";
    let host = fixture(&router, "ListedImportsBot").await;

    // Nothing has been imported yet, and this operation models no error for that: the
    // listing is the imports the store holds, which is none.
    let empty = list_imports(&router, "before any import", &json!({})).await;
    assert_eq!(
        listed_import_ids(&empty),
        Vec::<String>::new(),
        "an account that imported nothing has no imports to list, got {empty:?}"
    );

    // One import of each kind this surface records for a bot: the locale, the locale's
    // custom vocabulary, and a whole bot of its own, each out of an archive this service
    // itself wrote.
    let locale_archive = exported_archive(
        &router,
        case,
        json!({
            "botLocaleExportSpecification": {
                "botId": &host.bot_id,
                "botVersion": "DRAFT",
                "localeId": FILLED_LOCALE,
            },
        }),
    )
    .await;
    let locale_job = uploaded_archive(&router, case, &locale_archive).await;
    completed_import(
        &router,
        case,
        &locale_job,
        locale_import(&host.bot_id, FILLED_LOCALE),
        state::MERGE_STRATEGY_OVERWRITE,
    )
    .await;

    let vocabulary_job = uploaded_archive(
        &router,
        case,
        &vocabulary_archive("Phrase\tWeight\nListed\t1\n"),
    )
    .await;
    completed_import(
        &router,
        case,
        &vocabulary_job,
        vocabulary_import(&host.bot_id, FILLED_LOCALE),
        state::MERGE_STRATEGY_OVERWRITE,
    )
    .await;

    let bot_archive = exported_archive(
        &router,
        case,
        json!({ "botExportSpecification": { "botId": &host.bot_id, "botVersion": "DRAFT" } }),
    )
    .await;
    let bot_job = uploaded_archive(&router, case, &bot_archive).await;
    let imported = completed_import(
        &router,
        case,
        &bot_job,
        bot_import("ListedImportsTarget"),
        state::MERGE_STRATEGY_OVERWRITE,
    )
    .await;
    let imported_bot = text(&imported, "importedResourceId");

    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "every import of this account",
            json!({}),
            vec![
                locale_job.clone(),
                vocabulary_job.clone(),
                bot_job.clone(),
            ],
        ),
        (
            "the imports of the host bot's draft version",
            json!({ "botId": &host.bot_id, "botVersion": "DRAFT" }),
            vec![locale_job.clone(), vocabulary_job.clone()],
        ),
        (
            "the imports of the bot the bot import created",
            json!({ "botId": &imported_bot, "botVersion": "DRAFT" }),
            vec![bot_job.clone()],
        ),
        (
            "the imports of one locale of the host bot",
            json!({ "botId": &host.bot_id, "localeId": FILLED_LOCALE }),
            vec![locale_job.clone(), vocabulary_job.clone()],
        ),
        (
            "the imports of a locale nothing was imported into",
            json!({ "botId": &host.bot_id, "localeId": BARE_LOCALE }),
            Vec::new(),
        ),
        (
            "the imports of a bot nothing was imported for",
            json!({ "botId": UNCREATED_ID, "botVersion": "DRAFT" }),
            Vec::new(),
        ),
        (
            "the imports of a bot locale, by the kind of resource",
            json!({
                "filters": [{
                    "name": "ImportResourceType",
                    "operator": "EQ",
                    "values": [state::IMPORT_RESOURCE_TYPE_BOT_LOCALE],
                }],
            }),
            vec![locale_job.clone()],
        ),
        (
            "the imports whose kind contains a word, by the same filter",
            json!({
                "filters": [{
                    "name": "ImportResourceType",
                    "operator": "CO",
                    "values": ["Vocabulary"],
                }],
            }),
            vec![vocabulary_job.clone()],
        ),
    ];

    for (row, request, expected) in rows {
        let listed = list_imports(&router, row, &request).await;
        assert_eq!(
            listed_import_ids(&listed),
            expected,
            "case {row:?}: expected exactly the imports in scope, got {listed:?}"
        );
        for scoped in ["botId", "botVersion", "localeId"] {
            assert_eq!(
                member(&listed, scoped),
                member(&request, scoped),
                "case {row:?}: the listing must report the {scoped} the request named, got \
                 {listed:?}"
            );
        }
    }

    // Every summary is the stored job, member for member.
    let listed = list_imports(&router, case, &json!({ "botId": &host.bot_id })).await;
    let summary = member(&listed, "importSummaries")
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| text(entry, "importId") == vocabulary_job)
                .cloned()
        })
        .unwrap_or(Value::Null);
    assert_eq!(
        (
            text(&summary, "importStatus"),
            text(&summary, "mergeStrategy"),
            text(&summary, "importedResourceType"),
            text(&summary, "importedResourceId"),
            text(&summary, "importedResourceName"),
        ),
        (
            state::IMPORT_STATUS_COMPLETED.to_string(),
            state::MERGE_STRATEGY_OVERWRITE.to_string(),
            state::IMPORT_RESOURCE_TYPE_CUSTOM_VOCABULARY.to_string(),
            host.bot_id.clone(),
            FILLED_LOCALE.to_string(),
        ),
        "the summary of an import must report the job that was recorded, got {summary:?}"
    );
    assert!(
        summary.get("creationDateTime").is_some() && summary.get("lastUpdatedDateTime").is_some(),
        "the summary must report when the import was created and last updated, got {summary:?}"
    );

    // Descending order is the ascending order reversed, and paging one entry at a time walks
    // the same listing exactly once.
    let ascending = listed_import_ids(&list_imports(&router, case, &json!({})).await);
    let descending = listed_import_ids(
        &list_imports(
            &router,
            case,
            &json!({ "sortBy": { "attribute": "LastUpdatedDateTime", "order": "Descending" } }),
        )
        .await,
    );
    let mut reversed = ascending.clone();
    reversed.reverse();
    assert_eq!(
        descending, reversed,
        "a descending listing must be the ascending one reversed, got {descending:?}"
    );

    let mut paged: Vec<String> = Vec::new();
    let mut next_token = Value::Null;
    loop {
        let mut request = json!({ "maxResults": 1 });
        if let Some(token) = next_token.as_str() {
            request["nextToken"] = json!(token);
        }
        let page = list_imports(&router, "one import per page", &request).await;
        let ids = listed_import_ids(&page);
        assert!(
            ids.len() <= 1,
            "a page must hold at most the maxResults asked for, got {page:?}"
        );
        paged.extend(ids);
        next_token = member(&page, "nextToken");
        if next_token.as_str().is_none() {
            break;
        }
        assert!(
            paged.len() <= ascending.len(),
            "the paging must terminate, got {paged:?}"
        );
    }
    assert_eq!(
        paged, ascending,
        "paging must walk the whole listing exactly once, got {paged:?}"
    );

    // A deleted import is no longer one of the bot's imports; the locale that import created
    // is a resource of its own and stays.
    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("{IMPORTS_URI}/{locale_job}"),
        None,
    )
    .await;
    assert_eq!(
        (status, text(&deleted, "importStatus"), text(&deleted, "importId")),
        (
            202,
            state::IMPORT_STATUS_DELETING.to_string(),
            locale_job.clone()
        ),
        "expected DeleteImport to answer 202 deleting the job it was given, got {status} \
         {deleted:?}"
    );
    let listed = list_imports(&router, case, &json!({ "botId": &host.bot_id })).await;
    assert_eq!(
        listed_import_ids(&listed),
        vec![vocabulary_job.clone()],
        "a deleted import must no longer be listed, got {listed:?}"
    );
    let (status, described) = call(
        &router,
        "GET",
        &locale_uri(&host.bot_id, "DRAFT", FILLED_LOCALE),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the locale the deleted import created must stay, got {status} {described:?}"
    );

    // A read of the job this service DELETED states the sentence it gives a resource it no
    // longer holds, while an id it never recorded a job under keeps the import read's own.
    for (row, import_id, expected) in [
        (
            "the import this call deleted",
            locale_job.as_str(),
            state::RESOURCE_NOT_FOUND_MESSAGE,
        ),
        (
            "an importId no job was ever recorded under",
            UNCREATED_ID,
            state::IMPORT_NOT_FOUND_MESSAGE,
        ),
    ] {
        let (status, refused) =
            call(&router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        assert_eq!(
            (status, error_code(&refused), text(&refused, "message")),
            (
                404,
                "ResourceNotFoundException",
                expected.to_string()
            ),
            "case {row:?}: expected the 404 this read states for it, got {status} {refused:?}"
        );
    }
}

/// `ListImports` and `DeleteImport` refuse what they model a refusal for, and nothing else:
/// a sort attribute, a sort order, a filter name, a filter operator and a continuation token
/// outside what they admit are each the modelled `ValidationException` (HTTP 400), the page
/// size is served at both published bounds and refused outside them, and a `DeleteImport` of
/// an id no job carries is the modelled `PreconditionFailedException` (HTTP 412).
#[tokio::test]
async fn the_import_listing_refuses_only_what_it_models_a_refusal_for() {
    let router = emulator();

    // The rows differ in WHICH member carries a value the operation does not admit.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a sort attribute the model does not declare",
            json!({ "sortBy": { "attribute": "ImportStatus", "order": "Ascending" } }),
        ),
        (
            "a sort order the model does not declare",
            json!({ "sortBy": { "attribute": "LastUpdatedDateTime", "order": "Newest" } }),
        ),
        (
            "a filter name the model does not declare",
            json!({
                "filters": [{ "name": "ImportStatus", "operator": "EQ", "values": ["Completed"] }],
            }),
        ),
        (
            "a filter operator the model does not declare",
            json!({
                "filters": [{
                    "name": "ImportResourceType",
                    "operator": "NE",
                    "values": [state::IMPORT_RESOURCE_TYPE_BOT],
                }],
            }),
        ),
        (
            "a continuation token this operation never issued",
            json!({ "nextToken": "not-a-token" }),
        ),
    ];

    for (case, request) in rows {
        let (status, refused) = call(&router, "POST", IMPORTS_URI, Some(request.clone())).await;
        assert_eq!(
            (status, error_code(&refused)),
            (400, "ValidationException"),
            "case {case:?}: expected ListImports to refuse with the modelled 400, got {status} \
             {refused:?}"
        );
    }

    // The page size carries the modelled range 1..1000, so the rows are both published
    // bounds and one past each.
    for (case, max_results, expected) in [
        ("the published minimum page size", 1, 200),
        ("the published maximum page size", 1000, 200),
        ("one below the published minimum", 0, 400),
        ("one above the published maximum", 1001, 400),
    ] {
        let (status, answered) = call(
            &router,
            "POST",
            IMPORTS_URI,
            Some(json!({ "maxResults": max_results })),
        )
        .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected} for maxResults {max_results}, got {status} \
             {answered:?}"
        );
    }

    // A delete of an id no job carries names the resource the request path carried, which is
    // the sentence this service states for one, and models no `ResourceNotFoundException`.
    // The sentence is stated here as the wire text a client branches on, so a drift of the
    // template away from what the service words this refusal with fails here too.
    let (status, refused) = call(
        &router,
        "DELETE",
        &format!("{IMPORTS_URI}/{UNCREATED_ID}"),
        None,
    )
    .await;
    assert_eq!(
        (status, error_code(&refused), text(&refused, "message")),
        (
            412,
            "PreconditionFailedException",
            format!("Import with id {UNCREATED_ID} in the request path does not exist.")
        ),
        "expected DeleteImport to refuse an unknown id with the modelled 412 and this \
         service's request-path sentence, got {status} {refused:?}"
    );
    assert_eq!(
        text(&refused, "message"),
        state::request_path_resource_missing(state::IMPORT_LABEL, &[("id", UNCREATED_ID)]),
        "the sentence must be the one this crate words a missing request-path resource with, \
         got {refused:?}"
    );
}

// --- the batch update over the items the imported vocabulary holds ------------------------

/// See [`RESOURCE_DOES_NOT_EXIST`]: what an entry that would leave the vocabulary holding one
/// phrase twice reports, the modelled `phrase` of an item being "the unique phrase for the
/// custom vocabulary item" (`smithy_query(query="shape",shape="CustomVocabularyItem")`).
const RESOURCE_ALREADY_EXISTS: &str = "RESOURCE_ALREADY_EXISTS";

/// `BatchUpdateCustomVocabularyItem`'s URI: `PUT /bots/{botId}/botversions/{botVersion}
/// /botlocales/{localeId}/customvocabulary/DEFAULT/batchupdate`.
fn batch_update_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!(
        "/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}/customvocabulary\
         /DEFAULT/batchupdate"
    )
}

/// The body `BatchUpdateCustomVocabularyItem` takes: one `CustomVocabularyItem` per entry,
/// each naming the `itemId` of one item of the locale's vocabulary and the form that item is
/// to take.
fn batch_update_body(entries: &[Value]) -> Value {
    json!({ "customVocabularyItemList": entries })
}

/// One entry of a batch update as the request carries it. The optional members are sent only
/// where the row sets them, so a row that leaves one out sends an entry without it.
fn update_entry(
    item_id: &str,
    phrase: &str,
    weight: Option<i64>,
    display_as: Option<&str>,
) -> Value {
    let mut entry = json!({ "itemId": item_id, "phrase": phrase });
    let object = entry.as_object_mut().expect("the entry is a JSON object");
    if let Some(weight) = weight {
        object.insert("weight".to_string(), json!(weight));
    }
    if let Some(display_as) = display_as {
        object.insert("displayAs".to_string(), json!(display_as));
    }
    entry
}

/// One entry of a batch-update row: which item it names and the form that item is to take.
#[derive(Debug, Clone, Copy)]
struct UpdateEntry {
    target: Entry,
    phrase: &'static str,
    weight: Option<i64>,
    display_as: Option<&'static str>,
}

/// One entry of a batch-update row, spelled out in the order the request carries it.
fn entry(
    target: Entry,
    phrase: &'static str,
    weight: Option<i64>,
    display_as: Option<&'static str>,
) -> UpdateEntry {
    UpdateEntry {
        target,
        phrase,
        weight,
        display_as,
    }
}

/// One row of the batch-update table: the phrases the locale holds, the entries the request
/// names and what every one of them must report.
#[derive(Debug)]
struct BatchUpdate {
    case: &'static str,
    phrases: Vec<&'static str>,
    /// The entries the request names, in the order it names them.
    entries: Vec<UpdateEntry>,
    /// The entries, by index into `entries`, the call reports under `resources`, in order.
    applied: Vec<usize>,
    /// `(the entry, the modelled ErrorCode)` per entry the call reports under `errors`, in
    /// order.
    refused: Vec<(usize, &'static str)>,
}

/// The table every batch-update assertion runs over. The rows differ along what the rule
/// generalises over: how many items the locale holds, how many entries the request names (one
/// entry, the ten the modelled `UpdateCustomVocabularyItemsList` carries at most, and sizes
/// between), the order they are named in against the order the items were created in, which
/// optional members of an item an entry sets (the weight at both published bounds of the
/// modelled 0..3 range), whether an entry names an id the vocabulary holds or one it does
/// not, whether one id is named twice in the same request, and whether the phrase an entry
/// sets is free, held by the very item it names, or held by another item.
fn batch_update_cases() -> Vec<BatchUpdate> {
    vec![
        BatchUpdate {
            case: "one entry giving the only item the locale holds a new form",
            phrases: vec!["Tulips"],
            entries: vec![entry(Entry::Held(0), "Tulipa", Some(2), Some("Tulipa"))],
            applied: vec![0],
            refused: Vec::new(),
        },
        BatchUpdate {
            case: "entries naming held items in the reverse of the order they were created",
            phrases: vec!["Tulips", "Roses", "Lilies"],
            entries: vec![
                // The weight at both published bounds of the modelled 0..3 range.
                entry(Entry::Held(2), "Lilium", Some(3), None),
                entry(Entry::Held(0), "Tulipa", Some(0), Some("Tulipa")),
            ],
            applied: vec![0, 1],
            refused: Vec::new(),
        },
        BatchUpdate {
            case: "an entry setting neither of the item's optional members",
            phrases: vec!["Tulips", "Roses"],
            entries: vec![entry(Entry::Held(0), "Tulipa", None, None)],
            applied: vec![0],
            refused: Vec::new(),
        },
        BatchUpdate {
            case: "an id the vocabulary does not hold beside an id it does",
            phrases: vec!["Tulips", "Roses"],
            entries: vec![
                entry(Entry::Held(1), "Rosa", Some(1), None),
                entry(Entry::Unheld("Q0Q0Q0Q0Q0"), "Orchidea", Some(1), None),
            ],
            applied: vec![0],
            refused: vec![(1, RESOURCE_DOES_NOT_EXIST)],
        },
        BatchUpdate {
            case: "every entry naming an id the vocabulary does not hold",
            phrases: vec!["Tulips"],
            // The shortest and the longest id the modelled `ItemId` carries (len 1..32),
            // neither of them an id this store minted.
            entries: vec![
                entry(Entry::Unheld("1"), "Freesia", None, None),
                entry(
                    Entry::Unheld("ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"),
                    "Anemone",
                    Some(3),
                    Some("Anemone"),
                ),
            ],
            applied: Vec::new(),
            refused: vec![
                (0, RESOURCE_DOES_NOT_EXIST),
                (1, RESOURCE_DOES_NOT_EXIST),
            ],
        },
        BatchUpdate {
            // An id more than one entry names is applied for NONE of them and reported once,
            // so the vocabulary keeps the form it held for that item.
            case: "an id the vocabulary holds, named twice in one request",
            phrases: vec!["Tulips", "Roses"],
            entries: vec![
                entry(Entry::Held(1), "Rosa", Some(2), None),
                entry(Entry::Held(1), "Rosaceae", Some(3), None),
            ],
            applied: Vec::new(),
            refused: vec![(0, DUPLICATE_INPUT)],
        },
        BatchUpdate {
            case: "an entry setting a phrase another item of the vocabulary holds",
            phrases: vec!["Tulips", "Roses"],
            entries: vec![entry(Entry::Held(0), "Roses", Some(1), None)],
            applied: Vec::new(),
            refused: vec![(0, RESOURCE_ALREADY_EXISTS)],
        },
        BatchUpdate {
            case: "an entry setting the phrase the item it names already holds",
            phrases: vec!["Tulips"],
            entries: vec![entry(Entry::Held(0), "Tulips", Some(1), None)],
            applied: vec![0],
            refused: Vec::new(),
        },
        BatchUpdate {
            case: "the ten entries the modelled list carries at most",
            phrases: vec![
                "Tulips", "Roses", "Lilies", "Orchids", "Daisies", "Peonies", "Dahlias",
                "Freesias", "Anemones",
            ],
            entries: vec![
                entry(Entry::Held(8), "Anemone", Some(0), None),
                entry(Entry::Held(7), "Freesia", Some(1), Some("Freesia")),
                entry(Entry::Held(6), "Dahlia", Some(2), None),
                entry(Entry::Held(5), "Paeonia", Some(3), Some("Paeonia")),
                entry(Entry::Held(4), "Bellis", None, None),
                entry(Entry::Held(3), "Orchidea", Some(1), None),
                entry(Entry::Held(2), "Lilium", Some(2), Some("Lilium")),
                entry(Entry::Held(1), "Rosa", Some(3), None),
                entry(Entry::Unheld("Q0Q0Q0Q0Q0"), "Crocus", Some(1), None),
                entry(Entry::Held(0), "Tulipa", None, Some("Tulipa")),
            ],
            applied: vec![0, 1, 2, 3, 4, 5, 6, 7, 9],
            refused: vec![(8, RESOURCE_DOES_NOT_EXIST)],
        },
    ]
}

/// The sentence one refused entry of a batch UPDATE states, as this operation words it: the
/// fixed text with the id that entry named in it, and — where the reason is the phrase it
/// asked for — that phrase, and nothing else of the request. Which reason held is what the
/// entry's `errorCode` carries.
fn expected_update_message(error_code: &str, item_id: &str, phrase: &str) -> String {
    let because = match error_code {
        RESOURCE_DOES_NOT_EXIST => "because it does not exist.".to_string(),
        DUPLICATE_INPUT => {
            "because the input list contains a duplicate of this id.".to_string()
        }
        RESOURCE_ALREADY_EXISTS => format!("because the phrase {phrase} already exists."),
        other => panic!("no batch update states {other}"),
    };
    format!("Failed to update resource with id: {item_id} {because}")
}

/// A batch over the items of a locale's custom vocabulary applies EVERY ENTRY of its list on
/// its own and reports the outcome per entry.
///
/// RULE: `BatchUpdateCustomVocabularyItem` REPLACES the phrase, the weight and the display
/// form of the item each entry's `itemId` names in the vocabulary of the locale the path
/// names, and answers 200 reporting, per entry, either the item as it now stands (under
/// `resources`, in request order) or the modelled `ErrorCode` for why that entry could not be
/// applied — `RESOURCE_DOES_NOT_EXIST` for an id the vocabulary does not hold,
/// `DUPLICATE_INPUT` for an id MORE THAN ONE entry of the same request names (reported once
/// and applied for none of those entries), and
/// `RESOURCE_ALREADY_EXISTS` for a phrase another item of the vocabulary already holds — so
/// one entry that cannot be applied costs that entry and nothing else, what the call applied
/// is what `ListCustomVocabularyItems` then serves, and a request whose every entry is
/// refused changes nothing.
#[tokio::test]
async fn a_vocabulary_batch_update_reports_what_every_entry_of_the_request_did() {
    let router = emulator();

    for (index, row) in batch_update_cases().into_iter().enumerate() {
        let (bot_id, items) = hosted_vocabulary(
            &router,
            row.case,
            &format!("VocabularyUpdateBot{index}"),
            BATCH_LOCALE,
            &row.phrases,
        )
        .await;
        let id_of = |target: Entry| match target {
            Entry::Held(at) => text(&items[at], "itemId"),
            Entry::Unheld(item_id) => item_id.to_string(),
        };
        let sent: Vec<Value> = row
            .entries
            .iter()
            .map(|entry| {
                update_entry(
                    &id_of(entry.target),
                    entry.phrase,
                    entry.weight,
                    entry.display_as,
                )
            })
            .collect();

        // The items the call applied, as they now stand: an entry states the WHOLE form of
        // the item it names, so the item the call reports back is the entry it was sent.
        let expected_applied: Vec<Value> =
            row.applied.iter().map(|at| sent[*at].clone()).collect();
        // And one entry per entry it could not apply, under the code and the sentence for why.
        let expected_refused: Vec<(String, String, String)> = row
            .refused
            .iter()
            .map(|(at, error_code)| {
                let item_id = id_of(row.entries[*at].target);
                let message =
                    expected_update_message(error_code, &item_id, row.entries[*at].phrase);
                (item_id, (*error_code).to_string(), message)
            })
            .collect();
        // What the locale holds afterwards: every item it held, with the ones the call applied
        // in the form their entry stated.
        let mut expected_held = items.clone();
        for at in &row.applied {
            if let Entry::Held(held_at) = row.entries[*at].target {
                expected_held[held_at] = sent[*at].clone();
            }
        }

        let uri = batch_update_uri(&bot_id, "DRAFT", BATCH_LOCALE);
        // The same request twice: an entry states the form an item is to take rather than a
        // change to apply to it, so the second call answers what the first did and leaves the
        // same vocabulary behind.
        for attempt in ["the first call", "the same request again"] {
            let (status, updated) =
                call(&router, "PUT", &uri, Some(batch_update_body(&sent))).await;
            assert_eq!(
                status, 200,
                "case {:?} ({attempt}): expected BatchUpdateCustomVocabularyItem to answer \
                 200, got {status} {updated:?}",
                row.case
            );
            assert_eq!(
                (
                    text(&updated, "botId"),
                    text(&updated, "botVersion"),
                    text(&updated, "localeId")
                ),
                (bot_id.clone(), "DRAFT".to_string(), BATCH_LOCALE.to_string()),
                "case {:?} ({attempt}): the call must report the vocabulary it was called on, \
                 got {updated:?}",
                row.case
            );
            assert_eq!(
                member(&updated, "resources"),
                Value::from(expected_applied.clone()),
                "case {:?} ({attempt}): expected the entries at {:?} to be reported as \
                 applied, got {updated:?}",
                row.case,
                row.applied
            );
            assert_eq!(
                refused_entries(&updated),
                expected_refused,
                "case {:?} ({attempt}): expected the refused entries {expected_refused:?}, got \
                 {updated:?}",
                row.case
            );

            let (status, left) = listed_vocabulary(&router, row.case, &bot_id, BATCH_LOCALE).await;
            assert_eq!(
                (status, left),
                (200, expected_held.clone()),
                "case {:?} ({attempt}): expected the locale to hold exactly {expected_held:?}",
                row.case
            );
        }

        // The vocabulary itself stays, whatever its entries did.
        let (status, metadata) = call(
            &router,
            "GET",
            &vocabulary_metadata_uri(&bot_id, BATCH_LOCALE),
            None,
        )
        .await;
        assert_eq!(
            (status, text(&metadata, "localeId")),
            (200, BATCH_LOCALE.to_string()),
            "case {:?}: the locale must still hold a custom vocabulary, got {status} \
             {metadata:?}",
            row.case
        );
    }
}

/// A batch update naming a locale that holds no custom vocabulary at all is refused as the
/// resource this service does not hold, and updates nothing.
///
/// RULE: the vocabulary a batch is applied to is the one the request PATH names — the bot, the
/// bot version and the locale together — so a path no vocabulary of this store hangs off is
/// answered with the modelled `ResourceNotFoundException` (HTTP 404) and the sentence this
/// service states for a resource it does not hold, whatever part of the path failed to
/// resolve; and an `itemId` of ANOTHER locale's vocabulary is an id the named one does not
/// hold.
#[tokio::test]
async fn a_vocabulary_batch_update_naming_no_vocabulary_is_refused_and_updates_nothing() {
    let router = emulator();
    let (bot_id, items) = hosted_vocabulary(
        &router,
        "the locale that holds a vocabulary",
        "VocabularyUpdateRefusalBot",
        BATCH_LOCALE,
        &["Tulips", "Roses"],
    )
    .await;
    let sent = vec![update_entry(
        &text(&items[0], "itemId"),
        "Tulipa",
        Some(2),
        None,
    )];

    // One row per path this store holds no custom vocabulary under.
    let misses: Vec<(&str, String)> = vec![
        (
            "a bot the store does not hold",
            batch_update_uri("ABCDEFGHIJ", "DRAFT", BATCH_LOCALE),
        ),
        (
            "a numbered version the bot does not hold",
            batch_update_uri(&bot_id, "7", BATCH_LOCALE),
        ),
        (
            "a locale of this bot that was never created",
            batch_update_uri(&bot_id, "DRAFT", OTHER_BATCH_LOCALE),
        ),
        (
            "a locale id no supported locale carries",
            batch_update_uri(&bot_id, "DRAFT", "xx_XX"),
        ),
    ];

    for (what, uri) in &misses {
        let (status, response) = call(&router, "PUT", uri, Some(batch_update_body(&sent))).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "message")),
            (
                404,
                "ResourceNotFoundException",
                state::RESOURCE_NOT_FOUND_MESSAGE.to_string()
            ),
            "case {what:?}: expected the 404 this service states for a resource it does not \
             hold, got {status} {response:?}"
        );
    }

    // An id of another locale's vocabulary is an id this one does not hold: the vocabulary the
    // batch names is the one the path names, not every vocabulary of the bot.
    let beside = imported_vocabulary(
        &router,
        "another locale of the same bot",
        &bot_id,
        OTHER_BATCH_LOCALE,
        &["Tulips", "Roses"],
    )
    .await;
    let borrowed = text(&beside[1], "itemId");
    let (status, refused) = call(
        &router,
        "PUT",
        &batch_update_uri(&bot_id, "DRAFT", BATCH_LOCALE),
        Some(batch_update_body(&[update_entry(
            &borrowed, "Rosa", None, None,
        )])),
    )
    .await;
    assert_eq!(
        (status, member(&refused, "resources")),
        (200, json!([])),
        "an id of another locale's vocabulary must apply nothing, got {status} {refused:?}"
    );
    assert_eq!(
        refused_entries(&refused),
        vec![(
            borrowed.clone(),
            RESOURCE_DOES_NOT_EXIST.to_string(),
            expected_update_message(RESOURCE_DOES_NOT_EXIST, &borrowed, "Rosa")
        )],
        "expected the id of another locale to be refused as one this vocabulary does not hold, \
         got {refused:?}"
    );

    // None of the refusals changed anything either locale holds.
    let (status, here) = listed_vocabulary(&router, "after the refusals", &bot_id, BATCH_LOCALE).await;
    assert_eq!(
        (status, here),
        (200, items),
        "the refusals must leave the named locale's vocabulary exactly as it was"
    );
    let (status, there) = listed_vocabulary(
        &router,
        "after the refusals",
        &bot_id,
        OTHER_BATCH_LOCALE,
    )
    .await;
    assert_eq!(
        (status, there),
        (200, beside),
        "the refusals must leave the other locale's vocabulary exactly as it was"
    );
}
