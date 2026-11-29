// SPDX-License-Identifier: CC0-1.0

//! What an `UpdateWebFunctionEndpoint` does with the `revisionWeights` it names, in each
//! auto-deployment mode an endpoint can be in.
//!
//! RULE: an update of an endpoint changes exactly the members the request names ("Omit
//! this field to keep the current …"), so a `revisionWeights` it carries is the routing
//! the endpoint serves from then on — whichever `autoDeploymentMode` the endpoint is in.
//! The switch that mode owes ("the endpoint automatically serves the newest revision",
//! `AutoDeploymentMode`) is an EVENT: it is taken where the mode is WRITTEN — by a create
//! in that mode, and by an update that turns it on — and again when a NEWER revision
//! becomes the newest one that built, never because somebody read the endpoint.
//!
//! Every assertion goes over the wire, and every routing a write reports is read back
//! through `GetWebFunctionEndpoint`, so a routing no later reader of the same endpoint
//! reports cannot pass. The tables span what the rule generalises over: the mode the
//! endpoint is in, how many revisions the requested weights name and with what split
//! (including the published bounds of `RevisionWeight$weight`, `@range(1..100)`), whether
//! the weights name the newest revision, whether the update names other members beside
//! them, and whether it turns the mode on.

use std::time::Duration;

use serde_json::{json, Value};

use super::revision_build_outcome::{archive, create_bucket, stage_object, BUCKET};
use super::web_function_lifecycle::{build_config, role_arn, Emulator, Reply};

/// The region every request here signs with.
const REGION: &str = "us-east-1";

/// The deployment package every revision below is built from: a real archive, so every
/// build settles `Active` and every revision is one an endpoint may serve.
const PACKAGE: &str = "auto-deployment-weights.zip";

/// `PUT /web-functions` with an initial revision built from [`PACKAGE`].
async fn create_function(emulator: &Emulator, name: &str) -> Reply {
    emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({
                "functionName": name,
                "revisionConfig": {
                    "buildConfig": build_config("nodejs24.x", BUCKET, PACKAGE, None),
                    "serviceConfig": { "executionRoleArn": role_arn(name) },
                },
            })),
        )
        .await
}

/// `POST /web-functions/{name}/revisions` built from [`PACKAGE`].
async fn create_revision(emulator: &Emulator, name: &str) -> Reply {
    emulator
        .send(
            "POST",
            &format!("/web-functions/{name}/revisions"),
            REGION,
            Some(json!({
                "buildConfig": build_config("nodejs24.x", BUCKET, PACKAGE, None),
                "serviceConfig": { "executionRoleArn": role_arn(name) },
            })),
        )
        .await
}

/// `PUT /web-functions/{name}/endpoints` — `CreateWebFunctionEndpoint`.
async fn create_endpoint(emulator: &Emulator, name: &str, body: Value) -> Reply {
    emulator
        .send(
            "PUT",
            &format!("/web-functions/{name}/endpoints"),
            REGION,
            Some(body),
        )
        .await
}

/// `PATCH /web-functions/{name}/endpoints/{endpointName}` —
/// `UpdateWebFunctionEndpoint` (model: `smithy_query(query="operation",
/// operation="UpdateWebFunctionEndpoint")`).
async fn update_endpoint(
    emulator: &Emulator,
    name: &str,
    endpoint_name: &str,
    body: Value,
) -> Reply {
    emulator
        .send(
            "PATCH",
            &format!("/web-functions/{name}/endpoints/{endpoint_name}"),
            REGION,
            Some(body),
        )
        .await
}

/// `GET /web-functions/{name}/endpoints/{endpointName}` — the read every write below is
/// held to.
async fn get_endpoint(emulator: &Emulator, name: &str, endpoint_name: &str) -> Value {
    let read = emulator
        .send(
            "GET",
            &format!("/web-functions/{name}/endpoints/{endpoint_name}"),
            REGION,
            None,
        )
        .await;
    assert_eq!(
        read.status, 200,
        "GetWebFunctionEndpoint {name}/{endpoint_name}: expected 200, got {} with {:?}",
        read.status, read.body
    );
    read.body
}

/// A member of a JSON object as a string, or the empty string when it is absent.
fn text(object: &Value, name: &str) -> String {
    object
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The whole `revisionWeights` list an endpoint reports: the revisions it serves and the
/// share of the traffic each takes.
fn weights_of(endpoint: &Value) -> Value {
    endpoint
        .get("revisionWeights")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Poll `GetWebFunctionRevision` until the revision's build has SETTLED and report the
/// state it settled in.
///
/// The end of a build is owed to the CLOCK, so the test waits for the CONDITION: it looks
/// again until it holds, or until a deadline far longer than the service's own span has
/// passed. Nothing here is decided by how fast the host runs.
async fn poll_until_settled(emulator: &Emulator, name: &str, revision_id: &str) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let read = emulator
            .send(
                "GET",
                &format!("/web-functions/{name}/revisions/{revision_id}"),
                REGION,
                None,
            )
            .await;
        assert_eq!(
            read.status, 200,
            "GetWebFunctionRevision {name}/{revision_id}: expected 200, got {} with {:?}",
            read.status, read.body
        );
        let state = text(&read.body, "state");
        if state != "Pending" {
            return state;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the revision {name}/{revision_id} never settled, last read {:?}",
            read.body
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// One more revision of `name`, built and settled `Active` — the revision the
/// auto-deployment mode follows once it has built.
async fn settled_revision(emulator: &Emulator, name: &str) -> String {
    let created = create_revision(emulator, name).await;
    assert_eq!(
        created.status, 202,
        "{name}: CreateWebFunctionRevision expected 202, got {} with {:?}",
        created.status, created.body
    );
    let revision_id = text(&created.body, "revisionId");
    let settled = poll_until_settled(emulator, name, &revision_id).await;
    assert_eq!(
        settled, "Active",
        "{name}/{revision_id}: the build must settle Active, got {settled}"
    );
    revision_id
}

/// A function of `name` carrying `count` revisions, every build settled `Active`.
/// Reports the revision ids in creation order, oldest first.
async fn function_with_revisions(emulator: &Emulator, name: &str, count: usize) -> Vec<String> {
    let created = create_function(emulator, name).await;
    assert_eq!(
        created.status, 202,
        "{name}: CreateWebFunction expected 202, got {} with {:?}",
        created.status, created.body
    );
    let initial = text(
        created.field("revision").unwrap_or(&Value::Null),
        "revisionId",
    );
    let settled = poll_until_settled(emulator, name, &initial).await;
    assert_eq!(
        settled, "Active",
        "{name}/{initial}: the initial build must settle Active, got {settled}"
    );
    let mut revisions = vec![initial];
    while revisions.len() < count {
        revisions.push(settled_revision(emulator, name).await);
    }
    revisions
}

/// An emulator with the object store the builds fetch [`PACKAGE`] from, with that package
/// staged.
async fn emulator_with_package() -> Emulator {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(
        &emulator,
        PACKAGE,
        archive(&[("index.mjs", b"export const handler = () => 'served';")]),
    )
    .await;
    emulator
}

/// One row of the update table: the mode the endpoint is created in, the body the update
/// sends and the routing the endpoint has to serve afterwards — both built from the
/// function's revision ids, oldest first.
struct UpdateRow {
    case: &'static str,
    mode: &'static str,
    patch: fn(&[String]) -> Value,
    expected: fn(&[String]) -> Value,
    /// The `autoDeploymentMode` the endpoint reports once the update has been applied.
    expected_mode: &'static str,
}

/// RULE: an update of an endpoint stores the `revisionWeights` it names — whichever
/// `autoDeploymentMode` the endpoint is in — and every other member keeps its stored
/// value; an update that turns the auto-deployment mode ON instead routes the endpoint
/// onto the newest revision that built, because that switch is taken where the mode is
/// written. Either way the update's own answer is the routing every later reader of the
/// same endpoint reports.
#[tokio::test]
async fn an_update_stores_the_revision_weights_it_names_in_either_mode() {
    let emulator = emulator_with_package().await;
    let name = "update-weights-modes";
    // Two revisions, both ready to serve traffic: the newest is the one the mode follows,
    // the older one is the revision a canary or blue-green split keeps traffic on.
    let revisions = function_with_revisions(&emulator, name, 2).await;
    assert_ne!(
        revisions[0], revisions[1],
        "two revisions of one function must not share an id, got {revisions:?}"
    );

    let rows: [UpdateRow; 10] = [
        UpdateRow {
            // The recorded case: an endpoint in the mode, asked for a canary split.
            case: "the mode on, a canary split across both revisions",
            mode: "LatestRevision",
            patch: |revisions| {
                json!({ "revisionWeights": [
                    { "revisionId": revisions[0], "weight": 70 },
                    { "revisionId": revisions[1], "weight": 30 },
                ]})
            },
            expected: |revisions| {
                json!([
                    { "revisionId": revisions[0], "weight": 70 },
                    { "revisionId": revisions[1], "weight": 30 },
                ])
            },
            expected_mode: "LatestRevision",
        },
        UpdateRow {
            case: "the mode on, the traffic moved onto the older revision",
            mode: "LatestRevision",
            patch: |revisions| {
                json!({ "revisionWeights": [{ "revisionId": revisions[0], "weight": 100 }] })
            },
            expected: |revisions| json!([{ "revisionId": revisions[0], "weight": 100 }]),
            expected_mode: "LatestRevision",
        },
        UpdateRow {
            // `RevisionWeight$weight` is `@range(1..100)` (model: shape
            // `RevisionWeight`), so the published bounds are weights a split may carry.
            case: "the mode on, the smallest and the largest weight the model allows",
            mode: "LatestRevision",
            patch: |revisions| {
                json!({ "revisionWeights": [
                    { "revisionId": revisions[0], "weight": 1 },
                    { "revisionId": revisions[1], "weight": 100 },
                ]})
            },
            expected: |revisions| {
                json!([
                    { "revisionId": revisions[0], "weight": 1 },
                    { "revisionId": revisions[1], "weight": 100 },
                ])
            },
            expected_mode: "LatestRevision",
        },
        UpdateRow {
            case: "the mode on, an even split across both revisions beside another member",
            mode: "LatestRevision",
            patch: |revisions| {
                json!({
                    "description": "a split and a description at once",
                    "revisionWeights": [
                        { "revisionId": revisions[0], "weight": 50 },
                        { "revisionId": revisions[1], "weight": 50 },
                    ],
                })
            },
            expected: |revisions| {
                json!([
                    { "revisionId": revisions[0], "weight": 50 },
                    { "revisionId": revisions[1], "weight": 50 },
                ])
            },
            expected_mode: "LatestRevision",
        },
        UpdateRow {
            case: "the mode on, the newest revision named at full weight",
            mode: "LatestRevision",
            patch: |revisions| {
                json!({ "revisionWeights": [{ "revisionId": revisions[1], "weight": 100 }] })
            },
            expected: |revisions| json!([{ "revisionId": revisions[1], "weight": 100 }]),
            expected_mode: "LatestRevision",
        },
        UpdateRow {
            case: "the mode on, no weights named at all",
            mode: "LatestRevision",
            patch: |_| json!({ "description": "no weights named" }),
            // The endpoint keeps the routing the mode gave it at its create.
            expected: |revisions| json!([{ "revisionId": revisions[1], "weight": 100 }]),
            expected_mode: "LatestRevision",
        },
        UpdateRow {
            case: "the mode off, a canary split across both revisions",
            mode: "Disabled",
            patch: |revisions| {
                json!({ "revisionWeights": [
                    { "revisionId": revisions[0], "weight": 70 },
                    { "revisionId": revisions[1], "weight": 30 },
                ]})
            },
            expected: |revisions| {
                json!([
                    { "revisionId": revisions[0], "weight": 70 },
                    { "revisionId": revisions[1], "weight": 30 },
                ])
            },
            expected_mode: "Disabled",
        },
        UpdateRow {
            case: "the mode off, the traffic moved onto the newest revision",
            mode: "Disabled",
            patch: |revisions| {
                json!({ "revisionWeights": [{ "revisionId": revisions[1], "weight": 100 }] })
            },
            expected: |revisions| json!([{ "revisionId": revisions[1], "weight": 100 }]),
            expected_mode: "Disabled",
        },
        UpdateRow {
            case: "the mode off, no weights named at all",
            mode: "Disabled",
            patch: |_| json!({ "description": "the mode stays off" }),
            // "Revision routing stays fixed until you change it": the create's own
            // routing, which is the newest revision at full weight.
            expected: |revisions| json!([{ "revisionId": revisions[1], "weight": 100 }]),
            expected_mode: "Disabled",
        },
        UpdateRow {
            // The one update that does NOT store the weights it names: it turns the mode
            // on, and that switch is taken where the mode is written, exactly as a create
            // in that mode takes it.
            case: "the update turns the mode on and names the older revision",
            mode: "Disabled",
            patch: |revisions| {
                json!({
                    "autoDeploymentMode": "LatestRevision",
                    "revisionWeights": [{ "revisionId": revisions[0], "weight": 100 }],
                })
            },
            expected: |revisions| json!([{ "revisionId": revisions[1], "weight": 100 }]),
            expected_mode: "LatestRevision",
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let endpoint_name = format!("ep-{index}");
        let created = create_endpoint(
            &emulator,
            name,
            json!({
                "endpointName": endpoint_name,
                "endpointType": "HomeRegion",
                "authType": "IamAuth",
                "autoDeploymentMode": row.mode,
            }),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: CreateWebFunctionEndpoint expected 202, got {} with {:?}",
            created.status, created.body
        );
        // Whatever mode it is in, the endpoint starts out serving the newest revision:
        // the create named no weights of its own.
        let baseline = json!([{ "revisionId": revisions[1], "weight": 100 }]);
        assert_eq!(
            weights_of(&created.body),
            baseline,
            "case {case:?}: expected the baseline endpoint to serve {baseline:?}, got {:?}",
            created.body
        );

        let updated = update_endpoint(
            &emulator,
            name,
            &endpoint_name,
            (row.patch)(&revisions),
        )
        .await;
        assert_eq!(
            updated.status, 202,
            "case {case:?}: UpdateWebFunctionEndpoint expected 202, got {} with {:?}",
            updated.status, updated.body
        );
        let expected = (row.expected)(&revisions);
        assert_eq!(
            weights_of(&updated.body),
            expected,
            "case {case:?}: expected the update to report {expected:?}, got {:?}",
            updated.body
        );
        assert_eq!(
            text(&updated.body, "autoDeploymentMode"),
            row.expected_mode,
            "case {case:?}: expected the mode {:?}, got {:?}",
            row.expected_mode,
            updated.body
        );

        // The read-back, which is what the update's answer is held to — and a further
        // read, because nothing about the endpoint may move just because somebody looked
        // at it.
        for attempt in 1..=2 {
            let read = get_endpoint(&emulator, name, &endpoint_name).await;
            assert_eq!(
                weights_of(&read),
                expected,
                "case {case:?}: read {attempt} expected the stored endpoint to serve \
                 {expected:?}, got {read:?}"
            );
            assert_eq!(
                text(&read, "autoDeploymentMode"),
                row.expected_mode,
                "case {case:?}: read {attempt} reports another mode than the update did, \
                 got {read:?}"
            );
        }
    }
}

/// Poll `GetWebFunctionEndpoint` until the endpoint serves `expected`, and report whether
/// it ever did.
///
/// The switch an auto-deploying endpoint is owed follows the end of a revision's build,
/// which the CLOCK owes, so the test waits for the CONDITION rather than for a span: it
/// looks again until the endpoint serves that routing, or until a deadline far longer
/// than the service's own span has passed.
async fn poll_until_serving(
    emulator: &Emulator,
    name: &str,
    endpoint_name: &str,
    expected: &Value,
) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let read = get_endpoint(emulator, name, endpoint_name).await;
        if &weights_of(&read) == expected {
            return read;
        }
        if std::time::Instant::now() >= deadline {
            return read;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// RULE: the switch an endpoint in the `LatestRevision` mode is owed is taken when the
/// newest revision that BUILT becomes a different one — so a routing an update set on
/// that endpoint stands until then, and is then replaced by the new revision at full
/// weight, while an endpoint whose mode is `Disabled` keeps the routing it was given
/// ("revision routing stays fixed until you change it").
#[tokio::test]
async fn a_newer_revision_moves_an_auto_deploying_endpoint_off_the_weights_an_update_set() {
    let emulator = emulator_with_package().await;
    let name = "update-weights-then-deploy";
    let revisions = function_with_revisions(&emulator, name, 2).await;

    // (case, the mode the endpoint is in, whether a newer revision moves it)
    let endpoints: [(&str, &str, bool); 2] = [
        ("auto-deploying", "LatestRevision", true),
        ("fixed", "Disabled", false),
    ];
    let split = json!([
        { "revisionId": revisions[0], "weight": 60 },
        { "revisionId": revisions[1], "weight": 40 },
    ]);
    for (case, mode, _) in endpoints {
        let created = create_endpoint(
            &emulator,
            name,
            json!({
                "endpointName": case,
                "endpointType": "HomeRegion",
                "authType": "IamAuth",
                "autoDeploymentMode": mode,
            }),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: CreateWebFunctionEndpoint expected 202, got {} with {:?}",
            created.status, created.body
        );
        let updated = update_endpoint(
            &emulator,
            name,
            case,
            json!({ "revisionWeights": split }),
        )
        .await;
        assert_eq!(
            updated.status, 202,
            "case {case:?}: UpdateWebFunctionEndpoint expected 202, got {} with {:?}",
            updated.status, updated.body
        );
        assert_eq!(
            weights_of(&updated.body),
            split,
            "case {case:?}: expected the update to report {split:?}, got {:?}",
            updated.body
        );
    }

    // A third revision, which becomes the newest one that built: the auto-deploying
    // endpoint is moved onto it, the fixed one is not.
    let newest = settled_revision(&emulator, name).await;
    let deployed = json!([{ "revisionId": newest, "weight": 100 }]);
    // The endpoint the mode follows is polled until the switch that revision owes has
    // been taken; once it has, what every endpoint of the same function serves is
    // settled, so the rows below are read rather than waited for.
    let auto = poll_until_serving(&emulator, name, "auto-deploying", &deployed).await;
    assert_eq!(
        weights_of(&auto),
        deployed,
        "an auto-deploying endpoint must serve the newest revision that built, \
         expected {deployed:?}, got {auto:?}"
    );

    for (case, mode, follows) in endpoints {
        let expected = if follows { &deployed } else { &split };
        // Read twice: nothing about an endpoint moves because somebody looked at it.
        for attempt in 1..=2 {
            let read = get_endpoint(&emulator, name, case).await;
            assert_eq!(
                &weights_of(&read),
                expected,
                "case {case:?} in the {mode} mode: read {attempt} expected the endpoint to \
                 serve {expected:?}, got {read:?}"
            );
        }
    }
}
