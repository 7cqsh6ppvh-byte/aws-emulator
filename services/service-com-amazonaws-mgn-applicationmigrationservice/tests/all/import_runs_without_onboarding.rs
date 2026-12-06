// SPDX-License-Identifier: CC0-1.0

//! The mgn inventory IMPORT flow on a store nothing has onboarded, end to end over HTTP.
//!
//! THE RULE UNDER TEST: this service's account gate refuses exactly an account it holds no
//! initialization of, and the ONE account this emulator presents credentials for — the
//! account every request to it is signed for — is an onboarded account, so it is initialized
//! from the moment the store exists. A client's FIRST `StartImport`, with no
//! `InitializeService` ahead of it, is therefore answered by the operation's own contract:
//! the modelled 202 with the task that echoes the object it was pointed at, which settles
//! `SUCCEEDED` and whose per-entity counts are the records the import placed, and the
//! `@idempotencyToken` contract (the same arguments answer the first import, different
//! arguments are refused `ConflictException`) holds on that first call too. The modelled
//! `UninitializedAccountException` (HTTP 400) is left for an account this service holds no
//! record of — which is what the last test shows, by taking the served account's record back
//! out and putting it back.
//!
//! The rows differ along what the rule generalises over: WHICH object the import is pointed
//! at, WHICH columns its sheet carries and how many rows it has, whether the request carries
//! a `clientToken` and `tags` at all, and how many waves and applications the sheet places —
//! the recorded one-row `mgn:wave:name,mgn:app:name,mgn:app:description` sheet being the
//! first row. What this suite adds to `inventory_import.rs` is the PRECONDITION: every
//! emulator here is a store nothing has called, so the import flow is driven from a client's
//! very first request.
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives, and every record an import places
//! is read back through this service's own listings. The harness (`Imports`, which mounts the
//! object store beside this service on one engine) is the one `inventory_import.rs` defines.

use serde_json::{json, Value};

use crate::application_lifecycle::error_code;
use crate::inventory_import::{
    by_name, counts, is_import_id, Imports, BUCKET, RUNNING_STATUSES,
};

/// The modelled refusal of an account this service holds no initialization of, and the status
/// the model states for it (`smithy_query(query="operation",operation="StartImport")`:
/// `UninitializedAccountException`, `httpError` 400).
const UNINITIALIZED: &str = "UninitializedAccountException";
const UNINITIALIZED_STATUS: u16 = 400;

/// The status the model states for a started import
/// (`smithy_query(query="operation",operation="StartImport")`: `http.code` 202).
const STARTED_STATUS: u16 = 202;

/// What one sheet places: the summary counts per part, and each application with its
/// description and the name of the wave it must sit in.
struct Placed {
    waves: (i64, i64),
    applications: (i64, i64),
    servers: (i64, i64),
    wave_names: Vec<&'static str>,
    applications_placed: Vec<(&'static str, Option<&'static str>, Option<&'static str>)>,
}

/// One first-call case: the object the import is pointed at, the sheet staged there, the
/// members the request carries beside `s3BucketSource`, and what the sheet places.
struct FirstCall {
    case: &'static str,
    key: &'static str,
    sheet: &'static str,
    extra: Value,
    placed: Placed,
}

/// The first calls this suite spans. Each row is a different request and a different sheet,
/// so what is asserted is the contract rather than one object's answer.
fn first_calls() -> Vec<FirstCall> {
    vec![
        FirstCall {
            case: "the template's own headings, one row, no clientToken",
            key: "inventory/servers.csv",
            sheet: "mgn:wave:name,mgn:app:name,mgn:app:description\n\
                    cutover-wave,billing,the billing application\n",
            extra: json!({}),
            placed: Placed {
                waves: (1, 0),
                applications: (1, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![(
                    "billing",
                    Some("the billing application"),
                    Some("cutover-wave"),
                )],
            },
        },
        FirstCall {
            case: "a clientToken and tags, three rows across two waves",
            key: "plan/first.csv",
            sheet: "mgn:wave:name,mgn:app:name,mgn:app:description\n\
                    cutover-wave,billing,the billing application\n\
                    cutover-wave,search,\n\
                    pilot-wave,reporting,reports\n",
            extra: json!({"clientToken": "the-first-call-token", "tags": {"team": "migration"}}),
            placed: Placed {
                waves: (2, 0),
                applications: (3, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave", "pilot-wave"],
                applications_placed: vec![
                    ("billing", Some("the billing application"), Some("cutover-wave")),
                    ("search", None, Some("cutover-wave")),
                    ("reporting", Some("reports"), Some("pilot-wave")),
                ],
            },
        },
        FirstCall {
            case: "a sheet naming waves only",
            key: "plan/waves.csv",
            sheet: "mgn:wave:name\nfirst-wave\nsecond-wave\n",
            extra: json!({}),
            placed: Placed {
                waves: (2, 0),
                applications: (0, 0),
                servers: (0, 0),
                wave_names: vec!["first-wave", "second-wave"],
                applications_placed: vec![],
            },
        },
    ]
}

/// RULE: a client's FIRST request to this service may be the import itself — nothing is
/// onboarded ahead of it — and that import answers the modelled 202, settles `SUCCEEDED`
/// reporting the counts of what it placed, reports no error for a sheet it placed whole, and
/// the waves and applications it placed are the ones this service's own listings report.
#[tokio::test]
async fn the_import_flow_runs_on_a_store_nothing_has_onboarded() {
    for FirstCall {
        case,
        key,
        sheet,
        extra,
        placed,
    } in first_calls()
    {
        // A store nothing has called: no `InitializeService`, so this import is what a
        // client's very first request to this service is answered with.
        let emulator = Imports::fresh().await;
        emulator.stage(key, sheet).await;

        let (status, answer) = emulator.start(key, extra).await;
        assert_eq!(
            status, STARTED_STATUS,
            "case {case:?}: the first request of a store nothing has onboarded must start the \
             import, got {status} with {answer:?}"
        );
        assert_ne!(
            error_code(&answer),
            UNINITIALIZED,
            "case {case:?}: the account this emulator serves must never be told to onboard \
             itself, got {answer:?}"
        );

        let task = answer["importTask"].clone();
        let import_id = task["importID"].as_str().unwrap_or_default().to_string();
        assert!(
            is_import_id(&import_id),
            "case {case:?}: expected an importID matching ^import-[0-9a-zA-Z]{{17}}$, got \
             {import_id:?}"
        );
        assert_eq!(
            (
                task["s3BucketSource"]["s3Bucket"].as_str(),
                task["s3BucketSource"]["s3Key"].as_str(),
            ),
            (Some(BUCKET), Some(key)),
            "case {case:?}: the task must echo the object it was pointed at, got {task:?}"
        );
        assert!(
            RUNNING_STATUSES.contains(&task["status"].as_str().unwrap_or_default()),
            "case {case:?}: a task read straight after starting it is still running, got {:?}",
            task["status"]
        );

        let settled = emulator.settled(case, &import_id).await;
        assert_eq!(
            settled["status"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: an import whose sheet was served settles SUCCEEDED, got {settled:?}"
        );
        assert_eq!(
            (
                counts(&settled["summary"], "waves"),
                counts(&settled["summary"], "applications"),
                counts(&settled["summary"], "servers"),
            ),
            (placed.waves, placed.applications, placed.servers),
            "case {case:?}: expected the counts {:?}, got {settled:?}",
            (placed.waves, placed.applications, placed.servers)
        );
        let errors = emulator.list_import_errors(&import_id).await;
        assert_eq!(
            errors["items"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: an import that placed every row reports no errors, got {errors:?}"
        );

        // The records it placed are the ones this service's own listings report.
        let waves = emulator.waves().await;
        let names: Vec<&str> = waves
            .iter()
            .filter_map(|wave| wave["name"].as_str())
            .collect();
        assert_eq!(
            names, placed.wave_names,
            "case {case:?}: expected the waves {:?}, got {names:?}",
            placed.wave_names
        );
        let applications = emulator.applications().await;
        assert_eq!(
            applications.len(),
            placed.applications_placed.len(),
            "case {case:?}: expected {} applications, got {applications:?}",
            placed.applications_placed.len()
        );
        for (name, description, wave_name) in &placed.applications_placed {
            let application = by_name(&applications, name).unwrap_or_else(|| {
                panic!("case {case:?}: the application {name:?} is not in {applications:?}")
            });
            let expected_wave_id = wave_name.and_then(|wave_name| {
                by_name(&waves, wave_name).and_then(|wave| wave["waveID"].as_str())
            });
            assert_eq!(
                (
                    application["description"].as_str(),
                    application["waveID"].as_str(),
                ),
                (*description, expected_wave_id),
                "case {case:?}: application {name:?} expected description {description:?} in \
                 wave {wave_name:?}, got {application:?}"
            );
        }
    }
}

/// RULE: the `@idempotencyToken` contract holds on the first import of a store nothing has
/// onboarded — the token replayed with a DIFFERENT object is refused `ConflictException` with
/// AWS's fixed sentence for an inconsistent idempotent request and starts nothing, while the
/// token replayed unchanged answers the first import's id.
#[tokio::test]
async fn an_idempotency_token_holds_on_the_first_import_of_an_unonboarded_store() {
    // Two objects differing in the one argument the token is judged against, and two tokens,
    // so the refusal is shown to be about the arguments rather than about the second call.
    const FIRST_KEY: &str = "plan/first.csv";
    const OTHER_KEY: &str = "plan/second.csv";
    const TOKEN: &str = "an-idempotency-token";
    const OTHER_TOKEN: &str = "another-idempotency-token";

    let emulator = Imports::fresh().await;
    emulator
        .stage(
            FIRST_KEY,
            "mgn:wave:name,mgn:app:name,mgn:app:description\n\
             cutover-wave,billing,the billing application\n",
        )
        .await;
    emulator
        .stage(OTHER_KEY, "mgn:wave:name,mgn:app:name\nsecond-wave,search\n")
        .await;

    let case = "the first import of a store nothing has onboarded";
    let task = emulator
        .started(case, FIRST_KEY, json!({"clientToken": TOKEN}))
        .await;
    let import_id = task["importID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: StartImport answered no importID: {task:?}"))
        .to_string();
    let settled = emulator.settled(case, &import_id).await;
    assert_eq!(
        settled["status"].as_str(),
        Some("SUCCEEDED"),
        "case {case:?}: the first import settles SUCCEEDED, got {settled:?}"
    );

    let case = "the token replayed for another object";
    let (status, refused) = emulator
        .start(OTHER_KEY, json!({"clientToken": TOKEN}))
        .await;
    assert_eq!(
        (status, error_code(&refused)),
        (409, "ConflictException"),
        "case {case:?}: expected the modelled conflict, got {status} with {refused:?}"
    );
    assert_eq!(
        refused["message"].as_str(),
        Some(
            "Arguments on this idempotent request are inconsistent with arguments used in \
             previous request(s)."
        ),
        "case {case:?}: expected AWS's fixed sentence, got {:?}",
        refused["message"]
    );
    let listed = emulator.list_imports(&json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "case {case:?}: no second import may have been started, got {listed:?}"
    );

    let case = "the token replayed unchanged";
    let replayed = emulator
        .started(case, FIRST_KEY, json!({"clientToken": TOKEN}))
        .await;
    assert_eq!(
        replayed["importID"].as_str(),
        Some(import_id.as_str()),
        "case {case:?}: expected the first import's id, got {replayed:?}"
    );

    // Another token is another request, so the object the first token was used for is
    // imported again rather than refused.
    let case = "another token for the same object";
    let second = emulator
        .started(case, FIRST_KEY, json!({"clientToken": OTHER_TOKEN}))
        .await;
    assert_ne!(
        second["importID"].as_str(),
        Some(import_id.as_str()),
        "case {case:?}: a different token must start its own import, got {second:?}"
    );
    let listed = emulator.list_imports(&json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(2),
        "case {case:?}: exactly the two imports started must be listed, got {listed:?}"
    );
}

/// RULE: the gate reads the RECORD and nothing else — taking the served account's
/// initialization back out refuses the import flow with the modelled exception, and
/// `InitializeService` records it again — so what the tests above assert is that record's
/// doing rather than a fixed answer of these operations.
#[tokio::test]
async fn the_record_the_gate_reads_is_what_decides_the_import() {
    const KEY: &str = "inventory/servers.csv";

    // (case, operation, the request) — the gated entry points of the import flow, each well
    // formed, so the only thing that can refuse them is the account gate.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "StartImport, the staged sheet",
            "StartImport",
            json!({"s3BucketSource": {"s3Bucket": BUCKET, "s3Key": KEY}}),
        ),
        ("ListImports, no filters", "ListImports", json!({})),
        (
            "ListImportErrors, an id nothing holds",
            "ListImportErrors",
            json!({"importID": "import-00000000000000000"}),
        ),
    ];

    for (case, operation, request) in rows {
        let emulator = Imports::fresh().await;
        emulator
            .stage(KEY, "mgn:wave:name,mgn:app:name\ncutover-wave,billing\n")
            .await;
        emulator.withdraw_initialization();

        let (status, answer) = emulator.call(operation, &request).await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {case:?}: an account this service holds no initialization of must be refused, \
             got {status} with {answer:?}"
        );
        assert_eq!(
            answer["message"].as_str(),
            Some("Account not initialized"),
            "case {case:?}: expected this service's fixed sentence, got {:?}",
            answer["message"]
        );

        let (status, initialized) = emulator.call("InitializeService", &json!({})).await;
        assert_eq!(
            status, 204,
            "case {case:?}: InitializeService expected 204, got {status} with {initialized:?}"
        );
        let (status, answer) = emulator.call(operation, &request).await;
        assert_ne!(
            error_code(&answer),
            UNINITIALIZED,
            "case {case:?}: a re-initialized account must never be told it is uninitialized, \
             got {status} with {answer:?}"
        );
    }
}
