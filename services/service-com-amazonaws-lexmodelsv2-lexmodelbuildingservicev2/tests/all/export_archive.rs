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
//! * an import that cannot be applied leaves the store exactly as it was and reports the
//!   reasons on the job.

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

/// The address `CreateUploadUrl` hands out is one this emulator ANSWERS, and only for the
/// write it was issued for: two calls issue two ids, a `PUT` of the archive to the address
/// of an issued id is taken, a `PUT` to the address of an id this service never issued
/// reaches nothing, and the method the address was signed for is the only one it serves.
#[tokio::test]
async fn an_issued_upload_address_takes_the_archive_and_nothing_else() {
    let router = emulator();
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

    // (case, the method the request uses, the address it is sent to, the status expected)
    let never_issued = first_url.replace(&first, "0123456789");
    let cases: [(&str, &str, &str, u16); 4] = [
        ("the archive written to an issued address", "PUT", &first_url, 200),
        (
            "a second archive written to the same address, which replaces the first",
            "PUT",
            &first_url,
            200,
        ),
        (
            "an archive written to the address of an id nothing issued",
            "PUT",
            &never_issued,
            404,
        ),
        (
            "a read of an address issued for a write",
            "GET",
            &second_url,
            405,
        ),
    ];

    for (case, method, url, expected) in cases {
        let (status, body) = upload(&router, method, url, b"an archive").await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} {body:?}"
        );
    }
}

/// The base URL the verifying router below announces its addresses against, and the host
/// every request to it carries — so a signature is computed over the host the caller dialled.
const VERIFYING_BASE: &str = "https://models-v2-lex.us-east-1.amazonaws.com";

/// The Region the control-plane calls of that router are signed for.
const VERIFYING_REGION: &str = "us-east-1";

/// The signing name the emulator verifies a request to this service under.
const VERIFYING_SIGNING_NAME: &str = "lex";

/// The query field a pre-signed address carries its signature in.
const SIGNATURE_FIELD: &str = "X-Amz-Signature";

/// The query field a pre-signed address states its signed window in.
const EXPIRES_FIELD: &str = "X-Amz-Expires";

/// The header a caller must send with a pre-signed request to a service outside the Amazon
/// S3 family, which the framework's signer names on every URL it signs for a method that
/// sends a body (`smithy_server_runtime::SignedUrl::required_headers`).
const UNSIGNED_PAYLOAD: (&str, &str) = ("x-amz-content-sha256", "UNSIGNED-PAYLOAD");

/// One emulator holding this service, on a router that VERIFIES every request signature —
/// the `--auth on` path a developer runs the emulator on.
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
        service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::EmulatedService::new(engine),
    );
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
/// RULE: an address an operation hands the caller to write to later is a PRE-SIGNED one —
/// the signature travels in its query string rather than in an `Authorization` header — so
/// the plane serving it declares no scheme of its own and the emulator holds the write to
/// that signature: the address exactly as it was announced, carrying the unsigned-payload
/// marker the framework's signer requires of a body-sending pre-signed request, takes the
/// archive; an address whose signature is absent, rewritten, presented over another path or
/// outside its signed window takes nothing. A path alone is never a credential, however
/// unguessable it looks.
///
/// The rows differ along what the rule generalises over: HOW the presented address differs
/// from the one announced (the signature field dropped, one digit of it rewritten, the signed
/// window widened, the signature presented over ANOTHER issued id's path) and whether the
/// required header is sent at all. Every refusal is also shown to have stored nothing: the
/// import started under that id reports that no archive was uploaded.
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
            case: "the announced address without the required unsigned-payload header",
            url: announced.clone(),
            headers: Vec::new(),
            status: 403,
        },
        Presented {
            // An address carrying no pre-signed credential at all is not an address of this
            // plane: it names no operation of this service, so the framework answers it as
            // the unroutable request it is rather than as a refused credential.
            case: "the announced address with its signature dropped",
            url: rewritten(&announced, |field, pair| {
                (field != SIGNATURE_FIELD).then(|| pair.to_string())
            }),
            headers: vec![UNSIGNED_PAYLOAD],
            status: 501,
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
            headers: vec![UNSIGNED_PAYLOAD],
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
            headers: vec![UNSIGNED_PAYLOAD],
            status: 403,
        },
        Presented {
            case: "this address's signature presented over another issued id's path",
            url: other_url.replace(&other_id, &import_id),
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

    // And the address exactly as announced, with the header the framework's signer requires,
    // takes the archive: the issued id was consumed by the import above, so a freshly issued
    // one is what a caller writes to.
    let (status, issued) = signed_control(&router, "POST", UPLOAD_URL_URI, Value::Null).await;
    assert_eq!(status, 200, "expected a third issued address, got {issued:?}");
    let status = presigned_put(
        &router,
        &text(&issued, "uploadUrl"),
        b"an archive",
        &[UNSIGNED_PAYLOAD],
    )
    .await;
    assert_eq!(
        status, 200,
        "the address exactly as announced must take the archive, got {status}"
    );
}
