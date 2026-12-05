// SPDX-License-Identifier: CC0-1.0

//! The ROUTING a write may leave an endpoint serving.
//!
//! RULE: only a revision the service reports `Active` is "ready to serve traffic"
//! (`RevisionState`), and `Failed` — "the revision build failed" — is terminal: nothing
//! moves a revision out of it again. So a write that would leave an endpoint's
//! `revisionWeights` naming a revision whose build FAILED conflicts with the current state
//! of the resource. It is refused `409 ConflictException` with the sentence this service
//! states the rule in, whichever write path carries the weights, the stored endpoint is
//! left exactly as it was, and the address it publishes keeps serving. A weight naming a
//! revision that is still BUILDING is NOT refused: the clock moves that revision on by
//! itself.
//!
//! Where an endpoint's `autoDeploymentMode` decides its routing instead, the weights a
//! request names are not what the endpoint is left serving — the mode routes it onto the
//! newest revision that BUILT — so there is nothing for the rule to refuse there, which
//! the create table below pins as well. What a create asks for through the mode is the
//! function's LATEST revision, though, since that is the revision the mode promises to
//! serve: a create that asks for the mode, and a create that names no weights at all and
//! is given that revision by this service, are both refused the same way while that
//! revision's build has failed.
//!
//! Every request goes over the same router the emulator boots, with Amazon S3 mounted
//! beside this service on one engine: the revisions whose builds fail here are revisions
//! whose deployment packages really are not archives.

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_lambdaweb_lambdaweb::state::endpoint_plane::serve_request;
use service_com_amazonaws_lambdaweb_lambdaweb::state::service_state;

use super::revision_build_outcome::{archive, create_bucket, stage_object, BUCKET};
use super::web_function_endpoint::poll_until_active;
use super::web_function_lifecycle::{build_config, role_arn, Emulator, Reply};

/// The region every request here signs with.
const REGION: &str = "us-east-1";

/// The package every revision that BUILDS here is built from: a Node.js server, so an
/// endpoint serving such a revision answers a request with what that code produced.
const SERVING_PACKAGE: &str = "routing-serving.zip";

/// The package every revision whose build FAILS here is built from: bytes that are no
/// archive at all.
const BROKEN_PACKAGE: &str = "routing-broken.zip";

/// A deployment package whose code is an HTTP server, so a request to the address an
/// endpoint serving it publishes is answered by that code.
fn serving_application() -> Vec<u8> {
    archive(&[(
        "index.js",
        br#"
const http = require('http');
http.createServer((req, res) => {
  res.writeHead(200, { 'content-type': 'text/plain' });
  res.end('the revision answered');
}).listen(Number(process.env.PORT) || 8080);
"#,
    )])
}

/// `PUT /web-functions` with an initial revision built from [`SERVING_PACKAGE`], reporting
/// that revision's id.
async fn create_function(emulator: &Emulator, name: &str) -> String {
    let created = emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({
                "functionName": name,
                "revisionConfig": {
                    "buildConfig": build_config("nodejs24.x", BUCKET, SERVING_PACKAGE, None),
                    "serviceConfig": { "executionRoleArn": role_arn(name) },
                },
            })),
        )
        .await;
    assert_eq!(
        created.status, 202,
        "{name}: CreateWebFunction expected 202, got {} with {:?}",
        created.status, created.body
    );
    created
        .field("revision")
        .and_then(|revision| revision.get("revisionId"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the create reports its initial revision, got {:?}", created.body))
        .to_string()
}

/// `POST /web-functions/{name}/revisions` built from the object `key`, reporting the new
/// revision's id.
async fn create_revision(emulator: &Emulator, name: &str, key: &str) -> String {
    let created = emulator
        .send(
            "POST",
            &format!("/web-functions/{name}/revisions"),
            REGION,
            Some(json!({
                "buildConfig": build_config("nodejs24.x", BUCKET, key, None),
                "serviceConfig": { "executionRoleArn": role_arn(name) },
            })),
        )
        .await;
    assert_eq!(
        created.status, 202,
        "{name}: CreateWebFunctionRevision expected 202, got {} with {:?}",
        created.status, created.body
    );
    created
        .string("revisionId")
        .unwrap_or_else(|| panic!("the create reports the new revision, got {:?}", created.body))
}

/// Poll `GetWebFunctionRevision` until the revision's build has settled, and report the
/// state it settled in.
///
/// The end of a build is owed to the CLOCK, so this waits for the CONDITION: it looks
/// again until the revision has left `Pending`, or until a deadline far longer than the
/// service's own span has passed.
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
            "{name}/{revision_id}: GetWebFunctionRevision expected 200, got {} with {:?}",
            read.status, read.body
        );
        let state = read.string("state").unwrap_or_default();
        if state != "Pending" {
            return state;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{name}/{revision_id}: the build never settled, last read {:?}",
            read.body
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A revision of `name` built from `key` whose build has settled in `expected`.
async fn settled_revision(
    emulator: &Emulator,
    name: &str,
    key: &str,
    expected: &str,
) -> String {
    let revision_id = create_revision(emulator, name, key).await;
    let settled = poll_until_settled(emulator, name, &revision_id).await;
    assert_eq!(
        settled, expected,
        "{name}/{revision_id}: expected the build to settle {expected}, got {settled}"
    );
    revision_id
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

/// `PATCH /web-functions/{name}/endpoints/{endpoint}` — `UpdateWebFunctionEndpoint`.
async fn update_endpoint(
    emulator: &Emulator,
    name: &str,
    endpoint_name: &str,
    patch: Value,
) -> Reply {
    emulator
        .send(
            "PATCH",
            &format!("/web-functions/{name}/endpoints/{endpoint_name}"),
            REGION,
            Some(patch),
        )
        .await
}

/// `GET /web-functions/{name}/endpoints/{endpoint}` — `GetWebFunctionEndpoint`.
async fn read_endpoint(emulator: &Emulator, name: &str, endpoint_name: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!("/web-functions/{name}/endpoints/{endpoint_name}"),
            REGION,
            None,
        )
        .await
}

/// The `revisionWeights` member of an answer, as a reader of the endpoint is served it.
fn weights_of(body: &Value) -> Value {
    body.get("revisionWeights").cloned().unwrap_or(Value::Null)
}

/// A `revisionWeights` list naming each revision with the share beside it.
fn weights(shares: &[(&String, i64)]) -> Value {
    Value::Array(
        shares
            .iter()
            .map(|(revision_id, weight)| json!({ "revisionId": revision_id, "weight": weight }))
            .collect(),
    )
}

/// The sentence this service refuses a deployment of a revision whose build FAILED with:
/// the revision and the state it is in, that it cannot be deployed, the rule itself, and
/// what the caller can do about it — the same sentence the mode switch is refused with.
fn not_deployable(revision_id: &str) -> String {
    format!(
        "The revision {revision_id} is in Failed state and cannot be deployed. Only revisions \
         in Active state can be deployed. Create a new revision."
    )
}

/// The same refusal, for the revision the SERVICE picked rather than one a weight named:
/// the function's latest revision, which is how a caller that named no revision at all is
/// told which one cannot be deployed — the sentence the mode switch on the update path is
/// refused with.
fn latest_not_deployable(revision_id: &str) -> String {
    format!(
        "The latest revision {revision_id} is in Failed state and cannot be deployed. Only \
         revisions in Active state can be deployed. Create a new revision."
    )
}

/// The members every endpoint here is created with: an endpoint that handles its own
/// authorization (so a request to its published address presents no credential of its
/// own) with the routing fixed until a caller changes it.
fn endpoint_body(endpoint_name: &str, revision_weights: Value) -> Value {
    json!({
        "endpointName": endpoint_name,
        "endpointType": "HomeRegion",
        "authType": "ApplicationManaged",
        "autoDeploymentMode": "Disabled",
        "revisionWeights": revision_weights,
    })
}

/// The status the address `endpoint_name` publishes answers a request with, served by the
/// decision the core's listener hands every request there — read out of the ONE store
/// this service's handlers write.
async fn published_status(emulator: &Emulator, name: &str, endpoint_name: &str) -> u16 {
    let request = ::http::Request::builder()
        .method("GET")
        .uri("/")
        .body(Vec::new())
        .expect("a well-formed request");
    let state = service_state(&**emulator.engine()).expect("this service's store");
    serve_request(&state, name, endpoint_name, &request)
        .await
        .status()
        .as_u16()
}

/// One row of the update table: the weights the `PATCH` names, and the revision the
/// refusal has to name — `None` for a row the service accepts.
struct UpdateRow {
    case: &'static str,
    weights: Value,
    refused: Option<String>,
}

/// RULE, on the update path: a `revisionWeights` list an update names is the routing the
/// endpoint serves from there on, so it may not name a revision whose build FAILED —
/// that is refused `409 ConflictException`, exactly as switching the endpoint onto such a
/// revision through `autoDeploymentMode` is, and the refused endpoint keeps serving.
#[tokio::test]
async fn an_update_never_weights_an_endpoint_onto_a_revision_whose_build_failed() {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(&emulator, SERVING_PACKAGE, serving_application()).await;
    stage_object(&emulator, BROKEN_PACKAGE, b"not a zip archive".to_vec()).await;

    let name = "update-routing";
    let built = create_function(&emulator, name).await;
    assert_eq!(
        poll_until_settled(&emulator, name, &built).await,
        "Active",
        "{name}/{built}: the initial revision has to build"
    );
    // Two revisions whose builds failed, so a row can name one of them or both, and a
    // newer revision that BUILT, so the function's newest revision is one an endpoint can
    // serve and no row is refused for the mode's sake.
    let failed = settled_revision(&emulator, name, BROKEN_PACKAGE, "Failed").await;
    let failed_again = settled_revision(&emulator, name, BROKEN_PACKAGE, "Failed").await;
    let newer = settled_revision(&emulator, name, SERVING_PACKAGE, "Active").await;

    // The rows differ along what the rule generalises over: how many weights the request
    // names, which position the failed revision takes, how large a share it is given, and
    // whether the revisions named have built at all. The recorded case is the first row.
    let rows: Vec<UpdateRow> = vec![
        UpdateRow {
            case: "the failed revision at full weight",
            weights: weights(&[(&failed, 100)]),
            refused: Some(failed.clone()),
        },
        UpdateRow {
            case: "the failed revision as the canary share, behind one that built",
            weights: weights(&[(&built, 99), (&failed, 1)]),
            refused: Some(failed.clone()),
        },
        UpdateRow {
            case: "the failed revision first, with the larger share",
            weights: weights(&[(&failed, 70), (&newer, 30)]),
            refused: Some(failed.clone()),
        },
        UpdateRow {
            case: "two weights, both naming a revision whose build failed",
            weights: weights(&[(&failed_again, 50), (&failed, 50)]),
            refused: Some(failed_again.clone()),
        },
        UpdateRow {
            case: "one revision that built, at full weight",
            weights: weights(&[(&newer, 100)]),
            refused: None,
        },
        UpdateRow {
            case: "two revisions that built, split unevenly",
            weights: weights(&[(&built, 40), (&newer, 60)]),
            refused: None,
        },
    ];

    // Every REFUSED row is driven against one endpoint: a refused update changes nothing,
    // which is what the row asserts, so the endpoint it was refused on is the baseline of
    // the row after it.
    let refused_endpoint = "refused";
    let baseline = weights(&[(&built, 100)]);
    let created = create_endpoint(
        &emulator,
        name,
        endpoint_body(refused_endpoint, baseline.clone()),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the baseline endpoint must be created, got {} with {:?}",
        created.status, created.body
    );
    poll_until_active(&emulator, name, refused_endpoint).await;

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let Some(revision_id) = &row.refused else {
            // An accepted row gets an endpoint of its own, since it moves the routing it
            // is accepted for.
            let endpoint_name = format!("accepted-{index}");
            let created = create_endpoint(
                &emulator,
                name,
                endpoint_body(&endpoint_name, baseline.clone()),
            )
            .await;
            assert_eq!(
                created.status, 202,
                "case {case:?}: the endpoint must be created, got {} with {:?}",
                created.status, created.body
            );
            let accepted =
                update_endpoint(&emulator, name, &endpoint_name, json!({ "revisionWeights": row.weights }))
                    .await;
            assert_eq!(
                accepted.status, 202,
                "case {case:?}: expected 202, got {} with {:?}",
                accepted.status, accepted.body
            );
            assert_eq!(
                weights_of(&accepted.body),
                row.weights,
                "case {case:?}: expected the update to report {:?}, got {:?}",
                row.weights,
                accepted.body
            );
            let read = read_endpoint(&emulator, name, &endpoint_name).await;
            assert_eq!(
                weights_of(&read.body),
                row.weights,
                "case {case:?}: expected the stored endpoint to serve {:?}, got {:?}",
                row.weights,
                read.body
            );
            continue;
        };

        let refused = update_endpoint(
            &emulator,
            name,
            refused_endpoint,
            json!({ "revisionWeights": row.weights }),
        )
        .await;
        assert_eq!(
            refused.status, 409,
            "case {case:?}: expected 409, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error(),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {:?}",
            refused.body
        );
        assert_eq!(
            refused.string("message"),
            Some(not_deployable(revision_id)),
            "case {case:?}: expected the message {:?}, got {:?}",
            not_deployable(revision_id),
            refused.body
        );

        // The refused update is no update of the endpoint: it still serves the routing it
        // was serving, and reports no update at all.
        let read = read_endpoint(&emulator, name, refused_endpoint).await;
        assert_eq!(
            weights_of(&read.body),
            baseline,
            "case {case:?}: a refused update must leave the routing at {baseline:?}, got {:?}",
            read.body
        );
        assert_eq!(
            read.body
                .get("updateStatus")
                .cloned()
                .unwrap_or(Value::Null),
            Value::Null,
            "case {case:?}: a refused update is no update of the endpoint, got {:?}",
            read.body
        );
        // And the consequence the refusal exists for: the address the endpoint publishes
        // is still served by the revision it is weighted onto.
        let status = published_status(&emulator, name, refused_endpoint).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the published address must still be served, got {status}"
        );
    }
}

/// One row of the create table: the mode the request asks for, the weights it names, and
/// the revision the refusal has to name — `None` for a row the service accepts, whose
/// endpoint then serves `serves`.
struct CreateRow {
    case: &'static str,
    /// The `autoDeploymentMode` the request carries, or `None` when it names none — the
    /// documented default is `Disabled`.
    mode: Option<&'static str>,
    weights: Value,
    refused: Option<String>,
    /// The routing an accepted row's endpoint has to serve.
    serves: Value,
}

/// RULE, on the create path: the same rule holds of the weights a create names, since
/// they are the routing the new endpoint serves — unless the endpoint's auto-deployment
/// mode decides that routing instead, which routes it onto the newest revision that BUILT
/// whatever the request named.
#[tokio::test]
async fn a_create_never_weights_an_endpoint_onto_a_revision_whose_build_failed() {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(&emulator, SERVING_PACKAGE, serving_application()).await;
    stage_object(&emulator, BROKEN_PACKAGE, b"not a zip archive".to_vec()).await;

    let name = "create-routing";
    let built = create_function(&emulator, name).await;
    assert_eq!(
        poll_until_settled(&emulator, name, &built).await,
        "Active",
        "{name}/{built}: the initial revision has to build"
    );
    let failed = settled_revision(&emulator, name, BROKEN_PACKAGE, "Failed").await;
    let newer = settled_revision(&emulator, name, SERVING_PACKAGE, "Active").await;

    // The rows differ along the mode the create asks for, the share the failed revision is
    // given, and whether the weights name a revision that built at all.
    let rows: Vec<CreateRow> = vec![
        CreateRow {
            case: "the failed revision at full weight, the mode off",
            mode: Some("Disabled"),
            weights: weights(&[(&failed, 100)]),
            refused: Some(failed.clone()),
            serves: Value::Null,
        },
        CreateRow {
            case: "the failed revision sharing traffic with one that built, no mode named",
            mode: None,
            weights: weights(&[(&newer, 80), (&failed, 20)]),
            refused: Some(failed.clone()),
            serves: Value::Null,
        },
        CreateRow {
            case: "the failed revision named while the mode decides the routing",
            mode: Some("LatestRevision"),
            weights: weights(&[(&failed, 100)]),
            refused: None,
            // The mode "automatically serves the newest revision" that built, which is
            // what the endpoint is left serving instead of the weights it was given.
            serves: weights(&[(&newer, 100)]),
        },
        CreateRow {
            case: "only revisions that built, the mode off",
            mode: Some("Disabled"),
            weights: weights(&[(&built, 25), (&newer, 75)]),
            refused: None,
            serves: weights(&[(&built, 25), (&newer, 75)]),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let endpoint_name = format!("created-{index}");
        let mut body = endpoint_body(&endpoint_name, row.weights.clone());
        match row.mode {
            Some(mode) => body["autoDeploymentMode"] = json!(mode),
            None => {
                body.as_object_mut()
                    .expect("the request body is an object")
                    .remove("autoDeploymentMode");
            }
        }
        let reply = create_endpoint(&emulator, name, body).await;
        let Some(revision_id) = &row.refused else {
            assert_eq!(
                reply.status, 202,
                "case {case:?}: expected 202, got {} with {:?}",
                reply.status, reply.body
            );
            assert_eq!(
                weights_of(&reply.body),
                row.serves,
                "case {case:?}: expected the create to report {:?}, got {:?}",
                row.serves,
                reply.body
            );
            let read = read_endpoint(&emulator, name, &endpoint_name).await;
            assert_eq!(
                weights_of(&read.body),
                row.serves,
                "case {case:?}: expected the stored endpoint to serve {:?}, got {:?}",
                row.serves,
                read.body
            );
            continue;
        };
        assert_eq!(
            reply.status, 409,
            "case {case:?}: expected 409, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error(),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("message"),
            Some(not_deployable(revision_id)),
            "case {case:?}: expected the message {:?}, got {:?}",
            not_deployable(revision_id),
            reply.body
        );
        // A refused create stores nothing: there is no endpoint under the name it asked
        // for.
        let read = read_endpoint(&emulator, name, &endpoint_name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused create must store no endpoint, got {} with {:?}",
            read.status, read.body
        );
    }
}

/// RULE, for the state the clock still moves: a `Failed` build is terminal, but `Pending`
/// is not — "the revision is being built" — so a weight naming a revision whose build has
/// not failed is accepted on both write paths, whether or not that build has settled yet.
#[tokio::test]
async fn a_weight_naming_a_revision_that_is_still_building_is_accepted() {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(&emulator, SERVING_PACKAGE, serving_application()).await;

    let name = "building-routing";
    let built = create_function(&emulator, name).await;
    // Deliberately NOT settled: the revision this names is one the clock is still working
    // on (or has just finished), which is a revision an endpoint may be pointed at.
    let building = create_revision(&emulator, name, SERVING_PACKAGE).await;

    let created = create_endpoint(
        &emulator,
        name,
        endpoint_body("building", weights(&[(&building, 100)])),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "a create weighted onto a revision that is still building expected 202, got {} with {:?}",
        created.status, created.body
    );
    assert_eq!(
        weights_of(&created.body),
        weights(&[(&building, 100)]),
        "the create must store the weights it was given, got {:?}",
        created.body
    );

    let updated = update_endpoint(
        &emulator,
        name,
        "building",
        json!({ "revisionWeights": weights(&[(&built, 50), (&building, 50)]) }),
    )
    .await;
    assert_eq!(
        updated.status, 202,
        "an update weighted onto a revision that is still building expected 202, got {} with {:?}",
        updated.status, updated.body
    );
    assert_eq!(
        weights_of(&updated.body),
        weights(&[(&built, 50), (&building, 50)]),
        "the update must store the weights it was given, got {:?}",
        updated.body
    );
}

/// One row of the latest-revision table: what the create asks for, and the refusal it has
/// to be answered with — `None` for a row the service accepts, whose endpoint then serves
/// `serves`.
struct LatestRow {
    case: &'static str,
    /// The `autoDeploymentMode` the request carries, or `None` when it names none — the
    /// documented default is `Disabled`.
    mode: Option<&'static str>,
    /// The `revisionWeights` the request carries, or `None` when it names none, which is
    /// when this service supplies the function's latest revision for it.
    weights: Option<Value>,
    refused: Option<String>,
    /// The routing an accepted row's endpoint has to serve.
    serves: Value,
}

/// RULE: the same rule holds of the routing this SERVICE picks for a create as of the
/// weights a create names — a create may not leave an endpoint deploying a revision whose
/// build FAILED. The service picks that routing two ways: a create that names no
/// `revisionWeights` is given the function's latest revision, and a create that asks for
/// `autoDeploymentMode: LatestRevision` asks for the revision that mode promises to serve,
/// which is the latest one too. While the latest revision's build has failed, either is
/// refused `409 ConflictException` with the sentence naming that revision as the latest
/// one, nothing is stored, and a create whose own weights name only revisions that built
/// is still accepted.
#[tokio::test]
async fn a_create_is_refused_while_the_latest_revision_it_would_deploy_failed_to_build() {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(&emulator, SERVING_PACKAGE, serving_application()).await;
    stage_object(&emulator, BROKEN_PACKAGE, b"not a zip archive".to_vec()).await;

    let name = "create-latest-routing";
    let built = create_function(&emulator, name).await;
    assert_eq!(
        poll_until_settled(&emulator, name, &built).await,
        "Active",
        "{name}/{built}: the initial revision has to build"
    );
    // The function's LATEST revision is one whose build failed, while an older revision
    // has built: nothing moves a revision out of `Failed` again, so the routing the
    // service itself would pick for a new endpoint is one that endpoint could never serve.
    let failed = settled_revision(&emulator, name, BROKEN_PACKAGE, "Failed").await;

    // The rows differ along what the rule generalises over: how the create reaches that
    // revision (through the mode, through the default this service supplies, or through a
    // weight of its own), whether the mode is named at all, and which revisions the
    // weights name.
    let rows: Vec<LatestRow> = vec![
        LatestRow {
            case: "the mode asked for, no weights named",
            mode: Some("LatestRevision"),
            weights: None,
            refused: Some(latest_not_deployable(&failed)),
            serves: Value::Null,
        },
        LatestRow {
            case: "the mode asked for, the weights naming only the revision that built",
            mode: Some("LatestRevision"),
            weights: Some(weights(&[(&built, 100)])),
            refused: Some(latest_not_deployable(&failed)),
            serves: Value::Null,
        },
        LatestRow {
            case: "the mode asked for, the weights naming the failed revision too",
            mode: Some("LatestRevision"),
            weights: Some(weights(&[(&built, 60), (&failed, 40)])),
            refused: Some(latest_not_deployable(&failed)),
            serves: Value::Null,
        },
        LatestRow {
            case: "no mode named, no weights named",
            mode: None,
            weights: None,
            refused: Some(latest_not_deployable(&failed)),
            serves: Value::Null,
        },
        LatestRow {
            case: "the mode off, no weights named",
            mode: Some("Disabled"),
            weights: None,
            refused: Some(latest_not_deployable(&failed)),
            serves: Value::Null,
        },
        LatestRow {
            // The noun follows how the request reached the revision: a weight names it
            // directly, so the refusal names it as a revision rather than as the latest.
            case: "the mode off, the weights naming the failed revision",
            mode: Some("Disabled"),
            weights: Some(weights(&[(&failed, 100)])),
            refused: Some(not_deployable(&failed)),
            serves: Value::Null,
        },
        LatestRow {
            case: "the mode off, the weights naming only the revision that built",
            mode: Some("Disabled"),
            weights: Some(weights(&[(&built, 100)])),
            refused: None,
            serves: weights(&[(&built, 100)]),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let endpoint_name = format!("latest-{index}");
        let mut body = json!({
            "endpointName": endpoint_name,
            "endpointType": "HomeRegion",
            "authType": "ApplicationManaged",
        });
        if let Some(mode) = row.mode {
            body["autoDeploymentMode"] = json!(mode);
        }
        if let Some(weights) = &row.weights {
            body["revisionWeights"] = weights.clone();
        }
        let reply = create_endpoint(&emulator, name, body).await;
        let Some(message) = &row.refused else {
            assert_eq!(
                reply.status, 202,
                "case {case:?}: expected 202, got {} with {:?}",
                reply.status, reply.body
            );
            assert_eq!(
                weights_of(&reply.body),
                row.serves,
                "case {case:?}: expected the create to report {:?}, got {:?}",
                row.serves,
                reply.body
            );
            let read = read_endpoint(&emulator, name, &endpoint_name).await;
            assert_eq!(
                weights_of(&read.body),
                row.serves,
                "case {case:?}: expected the stored endpoint to serve {:?}, got {:?}",
                row.serves,
                read.body
            );
            continue;
        };
        assert_eq!(
            reply.status, 409,
            "case {case:?}: expected 409, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error(),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("message").as_ref(),
            Some(message),
            "case {case:?}: expected the message {message:?}, got {:?}",
            reply.body
        );
        // A refused create stores nothing: there is no endpoint under the name it asked
        // for.
        let read = read_endpoint(&emulator, name, &endpoint_name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused create must store no endpoint, got {} with {:?}",
            read.status, read.body
        );
    }

    // The remedy the refusal states — "Create a new revision." — taken: once a newer
    // revision has BUILT it is the function's latest revision, and the very create that
    // was refused is accepted and serves it.
    let newer = settled_revision(&emulator, name, SERVING_PACKAGE, "Active").await;
    for (case, mode) in [
        ("the mode asked for", Some("LatestRevision")),
        ("no mode named", None),
    ] {
        let endpoint_name = format!("remedied-{}", mode.unwrap_or("default"));
        let mut body = json!({
            "endpointName": endpoint_name,
            "endpointType": "HomeRegion",
            "authType": "ApplicationManaged",
        });
        if let Some(mode) = mode {
            body["autoDeploymentMode"] = json!(mode);
        }
        let accepted = create_endpoint(&emulator, name, body).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: expected 202 once a newer revision built, got {} with {:?}",
            accepted.status, accepted.body
        );
        let expected = weights(&[(&newer, 100)]);
        assert_eq!(
            weights_of(&accepted.body),
            expected,
            "case {case:?}: expected the create to report {expected:?}, got {:?}",
            accepted.body
        );
        let read = read_endpoint(&emulator, name, &endpoint_name).await;
        assert_eq!(
            weights_of(&read.body),
            expected,
            "case {case:?}: expected the stored endpoint to serve {expected:?}, got {:?}",
            read.body
        );
    }
}

/// RULE, for the state the clock still moves: `Pending` is not terminal, so a create the
/// service picks the latest revision for is accepted while that revision is still
/// BUILDING — the endpoint is published serving the newest revision that has built so far,
/// and the auto-deployment mode moves it onto the building one once that revision is ready.
#[tokio::test]
async fn a_create_in_the_auto_deployment_mode_is_accepted_while_the_latest_revision_builds() {
    let emulator = Emulator::with_object_store();
    create_bucket(&emulator).await;
    stage_object(&emulator, SERVING_PACKAGE, serving_application()).await;

    let name = "create-latest-building";
    let built = create_function(&emulator, name).await;
    assert_eq!(
        poll_until_settled(&emulator, name, &built).await,
        "Active",
        "{name}/{built}: the initial revision has to build"
    );
    // Deliberately NOT settled: the function's latest revision is one the clock is still
    // working on, which is no conflict — it is becoming ready.
    let building = create_revision(&emulator, name, SERVING_PACKAGE).await;

    let endpoint_name = "building-latest";
    let created = create_endpoint(
        &emulator,
        name,
        json!({
            "endpointName": endpoint_name,
            "endpointType": "HomeRegion",
            "authType": "ApplicationManaged",
            "autoDeploymentMode": "LatestRevision",
        }),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "a create in the mode while the latest revision builds expected 202, got {} with {:?}",
        created.status, created.body
    );
    // Whichever side of that build's end the create landed on, it serves a revision that
    // HAS built: the older one while the newest is still building, the newest once it is.
    let serving_built = weights(&[(&built, 100)]);
    let serving_newest = weights(&[(&building, 100)]);
    let reported = weights_of(&created.body);
    assert!(
        reported == serving_built || reported == serving_newest,
        "the create must serve a revision that built, expected {serving_built:?} or \
         {serving_newest:?}, got {reported:?}"
    );

    // And the switch the mode owes: the endpoint ends up serving the revision that was
    // still building when it was created. Waiting for the CONDITION, with a deadline far
    // longer than the service's own span.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let read = read_endpoint(&emulator, name, endpoint_name).await;
        if weights_of(&read.body) == serving_newest {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the endpoint never moved onto the revision that was building, expected \
             {serving_newest:?}, last read {:?}",
            read.body
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
