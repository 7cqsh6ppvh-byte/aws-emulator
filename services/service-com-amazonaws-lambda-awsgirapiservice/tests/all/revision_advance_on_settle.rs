// SPDX-License-Identifier: CC0-1.0

//! What a function's `RevisionId` does when an update SETTLES, and what `PublishVersion`
//! answers when nothing has changed since the last version.
//!
//! RULE 1: `RevisionId` names ONE state of a Lambda function, so it advances at every call
//! that changes which state that is — and an update is TWO such changes: the call that
//! accepts it (answered with the in-flight revision, `LastUpdateStatus` `InProgress`) and the
//! settle the clock owes, after which the function a caller reads is not the one the update
//! was accepted on. So the settled revision differs from both the pre-update one and the one
//! the update's own answer carried, and a precondition taken from that answer is stale by the
//! time the update completes.
//!
//! RULE 2: "Lambda doesn't publish a version if the function's configuration and code haven't
//! changed since the last version" — the call answers that existing version instead of
//! minting one. What the rule compares is the function's code and configuration; a
//! `Description` is neither until the request states one, so a publish that overrides none
//! asks for nothing the existing version does not already hold and is answered with it.
//!
//! If the revision did not advance on settle, two concurrent updaters could both pass a
//! precondition that should have failed one of them; if every publish minted a version,
//! callers publishing defensively on every deploy would inflate the version space and move an
//! alias's current version with no code change behind it.
//!
//! The rows differ along what each rule generalises over: the CALL that opens the update
//! window (`UpdateFunctionCode` and `UpdateFunctionConfiguration`, one per row), and — for
//! the publish — whether the request overrides the description, whether that override is the
//! one the last version froze, and whether the code changed in between.
//!
//! Nothing here sleeps: the clock-owed `Pending` -> `Active` and `InProgress` ->
//! `Successful` moves are brought forward by moving the stored due instants into the past.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, make_update_due, package_bytes, router_on,
    zip_file, Answer, ROLE,
};

/// Where the function operations are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The refusal a `RevisionId` precondition that did not hold gets.
const PRECONDITION_STATUS: u16 = 412;

/// The body of an answer, for a failing assertion to report.
fn body_of(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The `RevisionId` an answer describing a function carries.
fn revision_of(case: &str, answer: &Answer) -> String {
    answer
        .string("RevisionId")
        .unwrap_or_else(|| panic!("case {case:?}: expected a RevisionId, got {}", body_of(answer)))
}

/// `GetFunctionConfiguration`, which is how a caller reads the function's current revision.
async fn read_configuration(router: &MultiServiceRouter, name: &str) -> Answer {
    let uri = format!("{FUNCTIONS_URI}/{name}/configuration");
    json_call(router, "GET", &uri, &Value::Null).await
}

/// `PublishVersion` with `body`.
async fn publish(router: &MultiServiceRouter, name: &str, body: &Value) -> Answer {
    let uri = format!("{FUNCTIONS_URI}/{name}/versions");
    json_call(router, "POST", &uri, body).await
}

/// Create the function `name`, with its activation already due.
async fn given_function(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Description": "the function itself",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "the function {name:?} must be created, got {} {}",
        created.status,
        body_of(&created)
    );
    make_activation_due(engine);
}

/// One row: the update that opens the window, and the request that drives it.
struct UpdateCase {
    case: &'static str,
    method: &'static str,
    suffix: &'static str,
    body: Value,
}

/// Every call that mutates a function and opens an update window.
fn update_cases() -> Vec<UpdateCase> {
    vec![
        UpdateCase {
            case: "update-function-code",
            method: "PUT",
            suffix: "code",
            body: json!({ "ZipFile": zip_file(&package_bytes(96)) }),
        },
        UpdateCase {
            case: "update-function-configuration",
            method: "PUT",
            suffix: "configuration",
            body: json!({ "Timeout": 11 }),
        },
    ]
}

/// RULE 1 (above): the settled revision differs from the pre-update one AND from the one the
/// update's own answer carried, so a precondition taken from that answer is stale once the
/// update has settled, while the settled one is served.
#[tokio::test]
async fn a_settled_update_mints_a_revision_of_its_own() {
    for case in update_cases() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let name = case.case;
        given_function(&router, &engine, name).await;

        let before = revision_of(name, &read_configuration(&router, name).await);

        let uri = format!("{FUNCTIONS_URI}/{name}/{}", case.suffix);
        let accepted = json_call(&router, case.method, &uri, &case.body).await;
        assert_eq!(
            accepted.status,
            200,
            "case {name:?}: expected 200 from the update, got {} {}",
            accepted.status,
            body_of(&accepted)
        );
        let in_flight = revision_of(name, &accepted);
        assert_ne!(
            in_flight, before,
            "case {name:?}: accepting an update must advance the revision, got {in_flight:?} \
             for both"
        );
        // While the update is in flight the function stands at the revision the update
        // answered: a READ reports, it does not advance.
        let reading = read_configuration(&router, name).await;
        assert_eq!(
            (
                revision_of(name, &reading),
                reading.string("LastUpdateStatus")
            ),
            (in_flight.clone(), Some("InProgress".to_string())),
            "case {name:?}: expected the in-flight revision and status, got {}",
            body_of(&reading)
        );

        // The settle the clock owes, brought forward.
        make_update_due(&engine);
        let settled_read = read_configuration(&router, name).await;
        let settled = revision_of(name, &settled_read);
        assert_eq!(
            settled_read.string("LastUpdateStatus"),
            Some("Successful".to_string()),
            "case {name:?}: expected the settled status, got {}",
            body_of(&settled_read)
        );
        assert!(
            settled != before && settled != in_flight,
            "case {name:?}: expected the settled revision to differ from both the pre-update \
             {before:?} and the in-flight {in_flight:?} one, got {settled:?}"
        );
        // It is minted ONCE: every read after the settle reports the same revision.
        assert_eq!(
            revision_of(name, &read_configuration(&router, name).await),
            settled,
            "case {name:?}: a read must report the settled revision, not mint another"
        );

        // The revision the update's own answer carried is stale now, and the refusal writes
        // nothing.
        let refused = publish(&router, name, &json!({ "RevisionId": in_flight })).await;
        assert_eq!(
            refused.status,
            PRECONDITION_STATUS,
            "case {name:?}: expected {PRECONDITION_STATUS} for the in-flight revision, got {} {}",
            refused.status,
            body_of(&refused)
        );
        assert_eq!(
            revision_of(name, &read_configuration(&router, name).await),
            settled,
            "case {name:?}: a refused precondition must leave the revision it found"
        );
        // The settled one is served.
        let published = publish(&router, name, &json!({ "RevisionId": settled })).await;
        assert_eq!(
            published.status,
            201,
            "case {name:?}: expected 201 at the settled revision, got {} {}",
            published.status,
            body_of(&published)
        );
    }
}

/// RULE 2 (above): publishing with nothing changed since the last version answers that
/// version rather than minting one, whatever description that version froze — and a change to
/// the code, or an override naming a different description, is a new version.
#[tokio::test]
async fn publishing_with_nothing_changed_answers_the_version_already_held() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let name = "republish";
    given_function(&router, &engine, name).await;

    /// One round: what the publish states, and the version it must answer.
    struct Round {
        case: &'static str,
        /// The code the function is given before the publish, when the round changes it.
        code: Option<usize>,
        body: Value,
        version: &'static str,
    }

    let rounds = vec![
        Round {
            case: "the first publish of the function's own configuration",
            code: None,
            body: json!({}),
            version: "1",
        },
        Round {
            case: "publishing again with nothing changed",
            code: None,
            body: json!({}),
            version: "1",
        },
        Round {
            case: "a publish overriding the description the version froze",
            code: None,
            body: json!({ "Description": "the function itself" }),
            version: "1",
        },
        Round {
            case: "a publish overriding a description that version does not hold",
            code: None,
            body: json!({ "Description": "the second snapshot" }),
            version: "2",
        },
        Round {
            case: "the same override again",
            code: None,
            body: json!({ "Description": "the second snapshot" }),
            version: "2",
        },
        Round {
            case: "no override at all, after the version froze one",
            code: None,
            body: json!({}),
            version: "2",
        },
        Round {
            case: "a publish after the code changed",
            code: Some(128),
            body: json!({}),
            version: "3",
        },
        Round {
            case: "publishing again with nothing changed since that one",
            code: None,
            body: json!({}),
            version: "3",
        },
    ];

    for round in rounds {
        if let Some(size) = round.code {
            let updated = json_call(
                &router,
                "PUT",
                &format!("{FUNCTIONS_URI}/{name}/code"),
                &json!({ "ZipFile": zip_file(&package_bytes(size)) }),
            )
            .await;
            assert_eq!(
                updated.status,
                200,
                "case {:?}: the code update must be accepted, got {} {}",
                round.case,
                updated.status,
                body_of(&updated)
            );
            make_update_due(&engine);
            // The settle is read back, so the publish below runs against the function the
            // clock has already brought up to date.
            let settled = read_configuration(&router, name).await;
            assert_eq!(
                settled.string("LastUpdateStatus"),
                Some("Successful".to_string()),
                "case {:?}: the update must have settled, got {}",
                round.case,
                body_of(&settled)
            );
        }
        let answer = publish(&router, name, &round.body).await;
        assert_eq!(
            answer.status,
            201,
            "case {:?}: expected 201, got {} {}",
            round.case,
            answer.status,
            body_of(&answer)
        );
        assert_eq!(
            answer.string("Version").as_deref(),
            Some(round.version),
            "case {:?}: expected version {:?}, got {}",
            round.case,
            round.version,
            body_of(&answer)
        );
    }

    // The versions the function HOLDS are the ones the rounds minted and no more: a publish
    // that answered an existing version persisted no second copy of it.
    let listed = json_call(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/versions"),
        &Value::Null,
    )
    .await;
    let held: Vec<String> = listed.json()["Versions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry["Version"].as_str().map(str::to_string))
        .filter(|version| version != "$LATEST")
        .collect();
    assert_eq!(
        held,
        vec!["1".to_string(), "2".to_string(), "3".to_string()],
        "expected exactly the versions the rounds minted, got {}",
        body_of(&listed)
    );
}
