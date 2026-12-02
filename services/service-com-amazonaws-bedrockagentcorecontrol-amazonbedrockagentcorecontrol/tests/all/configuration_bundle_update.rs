// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateConfigurationBundle`: "Updates a configuration
//! bundle by creating a new version with the specified changes. Each update creates a
//! new version in the version history."
//!
//! Every test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handlers are all exercised. The store is the one shared
//! engine, so what one request writes is what the next request reads, and each commit is
//! read back through `GetConfigurationBundle` (the latest version on a branch) and
//! `GetConfigurationBundleVersion` (one version by id).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

// The one reading of what a WRITE stores for a submitted component configuration — every
// scalar leaf as its string rendering — owned by the suite that pins that rule.
use crate::configuration_bundle_component_values::stored_components;

/// The region the tests sign for.
const REGION: &str = "us-east-1";

/// The branch a version belongs to when neither the request nor its parent names one,
/// which `VersionLineageMetadata$branchName` documents: "If not specified, inherits the
/// parent's branch or defaults to `mainline`".
const DEFAULT_BRANCH: &str = "mainline";

/// A `clientToken` inside the modelled `ClientToken` constraints (len 33..256,
/// `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,256}$`, `smithy_query
/// operation=UpdateConfigurationBundle`).
fn client_token(seed: &str) -> String {
    let token = format!("{seed}{}", "0".repeat(40));
    token[..40].to_string()
}

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service in `region`. It is what the router
/// routes on, and what the handlers read the ARN region from.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{region}/bedrock-agentcore/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization(REGION))
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// `CreateConfigurationBundle`: `POST /configuration-bundles/create`.
async fn create_bundle(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    send(router, "POST", "/configuration-bundles/create", Some(body)).await
}

/// `UpdateConfigurationBundle`: `PUT /configuration-bundles/{bundleId}`
/// (`smithy_query operation=UpdateConfigurationBundle`).
async fn update_bundle(
    router: &MultiServiceRouter,
    bundle_id: &str,
    body: &Value,
) -> (u16, Value) {
    send(
        router,
        "PUT",
        &format!("/configuration-bundles/{bundle_id}"),
        Some(body),
    )
    .await
}

/// `GetConfigurationBundle`: `GET /configuration-bundles/{bundleId}`, with the optional
/// `branchName` as an `@httpQuery`.
async fn get_bundle(
    router: &MultiServiceRouter,
    bundle_id: &str,
    branch_name: Option<&str>,
) -> (u16, Value) {
    let uri = match branch_name {
        Some(branch) => format!(
            "/configuration-bundles/{bundle_id}?branchName={}",
            branch.replace('/', "%2F")
        ),
        None => format!("/configuration-bundles/{bundle_id}"),
    };
    send(router, "GET", &uri, None).await
}

/// `GetConfigurationBundleVersion`:
/// `GET /configuration-bundles/{bundleId}/versions/{versionId}`.
async fn get_version(
    router: &MultiServiceRouter,
    bundle_id: &str,
    version_id: &str,
) -> (u16, Value) {
    send(
        router,
        "GET",
        &format!("/configuration-bundles/{bundle_id}/versions/{version_id}"),
        None,
    )
    .await
}

/// The error code `restJson1` puts in `__type` / `x-amzn-errortype`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `ConfigurationBundleVersion`'s pattern,
/// `^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$` (`smithy_query
/// shape=ConfigurationBundleVersion`), checked by hand because this crate carries no
/// regex engine.
fn is_modelled_version_id(version_id: &str) -> bool {
    let groups: Vec<&str> = version_id.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(width, group)| group.len() == *width)
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

/// The initial components every bundle in these tests is created with.
fn initial_components() -> Value {
    json!({"agent": {"configuration": {"model": "a-model", "temperature": 0}}})
}

/// Create one bundle and answer its `(bundleId, bundleArn, initial versionId)`.
async fn seeded_bundle(
    router: &MultiServiceRouter,
    bundle_name: &str,
    extra: &Value,
) -> (String, String, String) {
    let mut body = json!({
        "bundleName": bundle_name,
        "components": initial_components(),
        "description": "the first commit",
        "commitMessage": "initial import",
    });
    for (member, value) in extra.as_object().expect("the row's members are an object") {
        body[member] = value.clone();
    }
    let (status, created) = create_bundle(router, &body).await;
    assert_eq!(
        status, 201,
        "seeding {bundle_name:?}: expected HTTP 201 from CreateConfigurationBundle, got \
         {status} ({created})"
    );
    (
        text(&created, "bundleId"),
        text(&created, "bundleArn"),
        text(&created, "versionId"),
    )
}

/// One row of the update table: the bundle it seeds, the update it sends, and what the
/// commit must then report. A struct rather than a tuple so each expectation is named
/// where it is asserted.
struct UpdateCase {
    case: &'static str,
    bundle_name: &'static str,
    /// The create members beyond the ones [`seeded_bundle`] always sends.
    create_extra: Value,
    /// The update members beyond `parentVersionIds`.
    update_extra: Value,
    expected_components: Value,
    expected_description: Value,
    expected_kms: Value,
    expected_branch: &'static str,
    /// The name the BUNDLE carries once the update is served.
    expected_name: &'static str,
}

/// One update commits a new version holding the primary parent's content with the
/// members the request supplied applied over it, on the branch the request named or the
/// parent's, and reads back through both readers.
///
/// The rows differ along what the rule generalises over: which members the update
/// supplies (components, description, name, KMS key, creation source), whether the
/// commit continues its parent's branch, names that branch explicitly, or starts a new
/// one, and what the bundle it updates already held. Sources for the members and their
/// documented defaults: `smithy_query
/// operation=UpdateConfigurationBundle,GetConfigurationBundle,GetConfigurationBundleVersion`
/// and `VersionLineageMetadata`.
#[tokio::test]
async fn an_update_commits_a_new_version_over_its_parent() {
    let router = router();

    let rotated_key = "arn:aws:kms:us-east-1:000000000000:key/22222222-2222-2222-2222-222222222222";
    let original_key = "arn:aws:kms:us-east-1:000000000000:key/11111111-1111-1111-1111-111111111111";

    let rows: [UpdateCase; 6] = [
        UpdateCase {
            case: "components replaced, every other member inherited",
            bundle_name: "replaced",
            create_extra: json!({}),
            update_extra: json!({
                "commitMessage": "swap the model",
                "components": {"agent": {"configuration": {"model": "another-model"}}},
            }),
            expected_components: json!({"agent": {"configuration": {"model": "another-model"}}}),
            expected_description: json!("the first commit"),
            expected_kms: Value::Null,
            expected_branch: DEFAULT_BRANCH,
            expected_name: "replaced",
        },
        UpdateCase {
            case: "only a description, so the components come from the parent",
            bundle_name: "described",
            create_extra: json!({}),
            update_extra: json!({
                "commitMessage": "document it",
                "description": "the evaluated agent",
            }),
            expected_components: initial_components(),
            expected_description: json!("the evaluated agent"),
            expected_kms: Value::Null,
            expected_branch: DEFAULT_BRANCH,
            expected_name: "described",
        },
        UpdateCase {
            case: "a rename, which the bundle carries and the version does not",
            bundle_name: "before_rename",
            create_extra: json!({}),
            update_extra: json!({"commitMessage": "rename it", "bundleName": "after_rename"}),
            expected_components: initial_components(),
            expected_description: json!("the first commit"),
            expected_kms: Value::Null,
            expected_branch: DEFAULT_BRANCH,
            expected_name: "after_rename",
        },
        UpdateCase {
            case: "a commit that starts a new branch from the mainline tip",
            bundle_name: "branching",
            create_extra: json!({}),
            update_extra: json!({
                "commitMessage": "try a new order",
                "branchName": "team/experiment-1",
                "components": {"pipeline": {"configuration": ["retrieve", "rerank", "generate"]}},
            }),
            expected_components: json!({
                "pipeline": {"configuration": ["retrieve", "rerank", "generate"]}
            }),
            expected_description: json!("the first commit"),
            expected_kms: Value::Null,
            expected_branch: "team/experiment-1",
            expected_name: "branching",
        },
        UpdateCase {
            case: "a key rotation and a named creation source",
            bundle_name: "rotating",
            create_extra: json!({"kmsKeyArn": original_key}),
            update_extra: json!({
                "commitMessage": "rotate the key",
                "kmsKeyArn": rotated_key,
                "createdBy": {
                    "name": "optimization-job",
                    "arn": "arn:aws:bedrock-agentcore:us-east-1:000000000000:job/one",
                },
            }),
            expected_components: initial_components(),
            expected_description: json!("the first commit"),
            expected_kms: json!(rotated_key),
            expected_branch: DEFAULT_BRANCH,
            expected_name: "rotating",
        },
        UpdateCase {
            case: "the parent's branch named explicitly, components emptied",
            bundle_name: "explicit",
            create_extra: json!({}),
            update_extra: json!({
                "commitMessage": "drop every component",
                "branchName": DEFAULT_BRANCH,
                "components": {},
            }),
            expected_components: json!({}),
            expected_description: json!("the first commit"),
            expected_kms: Value::Null,
            expected_branch: DEFAULT_BRANCH,
            expected_name: "explicit",
        },
    ];

    for row in rows {
        let UpdateCase {
            case,
            bundle_name,
            create_extra,
            update_extra,
            expected_components,
            expected_description,
            expected_kms,
            expected_branch,
            expected_name,
        } = row;
        let (bundle_id, bundle_arn, initial_version) =
            seeded_bundle(&router, bundle_name, &create_extra).await;
        let (_, before) = get_bundle(&router, &bundle_id, None).await;

        let mut body = json!({"parentVersionIds": [initial_version.clone()]});
        for (member, value) in update_extra
            .as_object()
            .expect("the row's members are an object")
        {
            body[member] = value.clone();
        }

        let (status, updated) = update_bundle(&router, &bundle_id, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateConfigurationBundle, got {status} \
             ({updated})"
        );
        assert_eq!(
            text(&updated, "bundleId"),
            bundle_id,
            "case {case:?}: the update reports the bundle it addressed, got {}",
            text(&updated, "bundleId")
        );
        assert_eq!(
            text(&updated, "bundleArn"),
            bundle_arn,
            "case {case:?}: the ARN the create minted does not change, got {}",
            text(&updated, "bundleArn")
        );
        let version_id = text(&updated, "versionId");
        assert!(
            is_modelled_version_id(&version_id),
            "case {case:?}: expected a versionId in the modelled UUID form, got {version_id:?}"
        );
        assert_ne!(
            version_id, initial_version,
            "case {case:?}: an update creates a NEW version, got {version_id:?}"
        );
        let updated_at = updated["updatedAt"].as_f64().unwrap_or_else(|| {
            panic!(
                "case {case:?}: updatedAt must be an epoch-seconds number, got {}",
                updated["updatedAt"]
            )
        });
        let created_at = before["createdAt"].as_f64().unwrap_or_default();
        assert!(
            updated_at >= created_at,
            "case {case:?}: expected updatedAt at or after the create instant \
             {created_at}, got {updated_at}"
        );

        // The committed version, read back by its own id.
        let (status, version) = get_version(&router, &bundle_id, &version_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetConfigurationBundleVersion, got \
             {status} ({version})"
        );
        assert_eq!(
            version["components"],
            stored_components(&expected_components),
            "case {case:?}: expected the committed components {expected_components}, got {}",
            version["components"]
        );
        assert_eq!(
            version["description"], expected_description,
            "case {case:?}: expected the description {expected_description}, got {}",
            version["description"]
        );
        assert_eq!(
            version["kmsKeyArn"], expected_kms,
            "case {case:?}: expected the kmsKeyArn {expected_kms}, got {}",
            version["kmsKeyArn"]
        );
        assert_eq!(
            version["lineageMetadata"]["parentVersionIds"],
            json!([initial_version.clone()]),
            "case {case:?}: expected the parent the request named, got {}",
            version["lineageMetadata"]["parentVersionIds"]
        );
        assert_eq!(
            version["lineageMetadata"]["branchName"],
            json!(expected_branch),
            "case {case:?}: expected the commit on branch {expected_branch:?}, got {}",
            version["lineageMetadata"]["branchName"]
        );
        assert_eq!(
            version["lineageMetadata"]["commitMessage"],
            body["commitMessage"],
            "case {case:?}: the commitMessage reads back as sent, got {}",
            version["lineageMetadata"]["commitMessage"]
        );
        assert_eq!(
            version["lineageMetadata"]["createdBy"],
            body.get("createdBy").cloned().unwrap_or(Value::Null),
            "case {case:?}: the creation source reads back as sent, got {}",
            version["lineageMetadata"]["createdBy"]
        );
        assert_eq!(
            text(&version, "bundleName"),
            expected_name,
            "case {case:?}: expected the bundle to carry the name {expected_name:?}, got {}",
            text(&version, "bundleName")
        );

        // The version the update built on is untouched: a commit adds history, it does
        // not rewrite it.
        let (status, parent) = get_version(&router, &bundle_id, &initial_version).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the parent version is still readable, got {status} ({parent})"
        );
        assert_eq!(
            parent["components"],
            stored_components(&initial_components()),
            "case {case:?}: the parent version keeps its own components, got {}",
            parent["components"]
        );
        assert_eq!(
            parent["description"],
            json!("the first commit"),
            "case {case:?}: the parent version keeps its own description, got {}",
            parent["description"]
        );

        // The latest version on the branch the commit landed on is the new one.
        let read_branch = (expected_branch != DEFAULT_BRANCH).then_some(expected_branch);
        let (status, latest) = get_bundle(&router, &bundle_id, read_branch).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetConfigurationBundle, got {status} \
             ({latest})"
        );
        assert_eq!(
            text(&latest, "versionId"),
            version_id,
            "case {case:?}: the branch tip is the version the update committed, got {}",
            text(&latest, "versionId")
        );
        assert_eq!(
            latest["components"],
            stored_components(&expected_components),
            "case {case:?}: the branch tip reports the committed components, got {}",
            latest["components"]
        );
        assert_eq!(
            latest["updatedAt"], updated["updatedAt"],
            "case {case:?}: the bundle is dated at the commit the update made, got {} \
             against {}",
            latest["updatedAt"], updated["updatedAt"]
        );
        assert_eq!(
            latest["createdAt"], before["createdAt"],
            "case {case:?}: the create instant does not move, got {} against {}",
            latest["createdAt"], before["createdAt"]
        );

        // A commit on a NEW branch leaves the branch it forked from where it was.
        if expected_branch != DEFAULT_BRANCH {
            let (status, mainline) = get_bundle(&router, &bundle_id, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the forked-from branch is still readable, got {status} \
                 ({mainline})"
            );
            assert_eq!(
                text(&mainline, "versionId"),
                initial_version,
                "case {case:?}: a commit on another branch does not move this one, got {}",
                text(&mainline, "versionId")
            );
        }
    }
}

/// A merge commit names both parents: "the target branch parent and the source branch
/// parent", with the first parent the latest version on the branch it lands on.
#[tokio::test]
async fn a_merge_commit_names_the_target_and_source_parents() {
    let router = router();
    let (bundle_id, _, mainline_v1) = seeded_bundle(&router, "merging", &json!({})).await;

    // A commit that starts the source branch from the mainline tip.
    let (status, branched) = update_bundle(
        &router,
        &bundle_id,
        &json!({
            "parentVersionIds": [mainline_v1.clone()],
            "branchName": "feature/one",
            "commitMessage": "work on a branch",
            "components": {"agent": {"configuration": {"model": "branch-model"}}},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the branch commit succeeds, got {status} ({branched})"
    );
    let branch_version = text(&branched, "versionId");

    // The merge: the target branch parent first (mainline's tip is still its initial
    // version), then the source branch parent.
    let (status, merged) = update_bundle(
        &router,
        &bundle_id,
        &json!({
            "parentVersionIds": [mainline_v1.clone(), branch_version.clone()],
            "branchName": DEFAULT_BRANCH,
            "commitMessage": "merge feature/one",
            "components": {"agent": {"configuration": {"model": "branch-model"}}},
        }),
    )
    .await;
    assert_eq!(status, 200, "the merge commit succeeds, got {status} ({merged})");
    let merge_version = text(&merged, "versionId");

    let (status, version) = get_version(&router, &bundle_id, &merge_version).await;
    assert_eq!(
        status, 200,
        "the merge commit reads back, got {status} ({version})"
    );
    assert_eq!(
        version["lineageMetadata"]["parentVersionIds"],
        json!([mainline_v1.clone(), branch_version.clone()]),
        "a merge commit keeps both parents in the order the request named them, got {}",
        version["lineageMetadata"]["parentVersionIds"]
    );
    assert_eq!(
        version["lineageMetadata"]["branchName"],
        json!(DEFAULT_BRANCH),
        "the merge lands on the target branch, got {}",
        version["lineageMetadata"]["branchName"]
    );

    // (case, the branch read, the version expected at its tip)
    let tips: [(&str, Option<&str>, &str); 2] = [
        ("the target branch", None, merge_version.as_str()),
        (
            "the source branch",
            Some("feature/one"),
            branch_version.as_str(),
        ),
    ];
    for (case, branch, expected) in tips {
        let (status, latest) = get_bundle(&router, &bundle_id, branch).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetConfigurationBundle, got {status} \
             ({latest})"
        );
        assert_eq!(
            text(&latest, "versionId"),
            expected,
            "case {case:?}: expected {expected} at the branch tip, got {}",
            text(&latest, "versionId")
        );
    }
}

/// What `UpdateConfigurationBundle` refuses, and that a refused update commits nothing:
/// a bundle it cannot resolve, a lineage the bundle does not hold or no commit shape
/// documents, a first parent another commit has already superseded, and a rename onto a
/// name this account already holds.
#[tokio::test]
async fn update_configuration_bundle_refuses_a_bad_lineage_or_a_held_name() {
    let router = router();
    let (bundle_id, _, first_version) = seeded_bundle(&router, "refusing", &json!({})).await;
    let (other_id, _, other_version) = seeded_bundle(&router, "neighbour", &json!({})).await;

    // One accepted commit, so the first version is no longer the mainline tip.
    let (status, accepted) = update_bundle(
        &router,
        &bundle_id,
        &json!({
            "parentVersionIds": [first_version.clone()],
            "commitMessage": "move the tip",
        }),
    )
    .await;
    assert_eq!(status, 200, "the first update succeeds, got {status} ({accepted})");
    let tip_version = text(&accepted, "versionId");

    // A versionId in the modelled UUID form that no version of this bundle holds.
    let absent_version = "00000000-0000-0000-0000-000000000000";

    // (case, the bundleId addressed, the request body, expected status, expected code)
    let rows: [(&str, &str, Value, u16, &str); 7] = [
        (
            "a bundleId no bundle holds",
            "absent-aaaaaaaaaa",
            json!({"parentVersionIds": [first_version.clone()], "commitMessage": "nope"}),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a parent no version of this bundle holds",
            bundle_id.as_str(),
            json!({"parentVersionIds": [absent_version], "commitMessage": "nope"}),
            400,
            "ValidationException",
        ),
        (
            "a parent belonging to another bundle",
            bundle_id.as_str(),
            json!({"parentVersionIds": [other_version.clone()], "commitMessage": "nope"}),
            400,
            "ValidationException",
        ),
        (
            "no parent at all",
            bundle_id.as_str(),
            json!({"parentVersionIds": [], "commitMessage": "nope"}),
            400,
            "ValidationException",
        ),
        (
            "more parents than a merge commit has",
            bundle_id.as_str(),
            json!({
                "parentVersionIds": [tip_version.clone(), first_version.clone(), absent_version],
                "commitMessage": "nope",
            }),
            400,
            "ValidationException",
        ),
        (
            "a first parent the branch has already moved past",
            bundle_id.as_str(),
            json!({"parentVersionIds": [first_version.clone()], "commitMessage": "nope"}),
            409,
            "ConflictException",
        ),
        (
            "a rename onto a name another bundle holds",
            bundle_id.as_str(),
            json!({
                "parentVersionIds": [tip_version.clone()],
                "commitMessage": "nope",
                "bundleName": "neighbour",
            }),
            409,
            "ConflictException",
        ),
    ];

    for (case, addressed, request, expected_status, expected_code) in rows {
        let (status, answered) = update_bundle(&router, addressed, &request).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status} from UpdateConfigurationBundle, \
             got {status} ({answered})"
        );
        assert_eq!(
            error_code(&answered),
            expected_code,
            "case {case:?}: expected {expected_code}, got {} ({answered})",
            error_code(&answered)
        );

        // Nothing was committed: the branch tip is still the accepted commit, and the
        // bundle still answers to the name it was created with.
        let (status, latest) = get_bundle(&router, &bundle_id, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the bundle is still readable, got {status} ({latest})"
        );
        assert_eq!(
            text(&latest, "versionId"),
            tip_version,
            "case {case:?}: a refused update commits nothing, got {}",
            text(&latest, "versionId")
        );
        assert_eq!(
            text(&latest, "bundleName"),
            "refusing",
            "case {case:?}: a refused update renames nothing, got {}",
            text(&latest, "bundleName")
        );
    }

    // The neighbour bundle a refused rename and a borrowed parent named is untouched.
    let (status, neighbour) = get_bundle(&router, &other_id, None).await;
    assert_eq!(
        status, 200,
        "the neighbour bundle is still readable, got {status} ({neighbour})"
    );
    assert_eq!(
        text(&neighbour, "versionId"),
        other_version,
        "the neighbour bundle gained no version, got {}",
        text(&neighbour, "versionId")
    );
}

/// A replayed `clientToken` answers with the version it first committed and commits no
/// second one: "If this token matches a previous request, the service ignores the
/// request, but doesn't return an error." A fresh token on the same lineage is a request
/// of its own.
#[tokio::test]
async fn a_replayed_client_token_commits_one_version() {
    let router = router();
    let (bundle_id, _, first_version) = seeded_bundle(&router, "replaying", &json!({})).await;

    let token = client_token("idem");
    let body = json!({
        "parentVersionIds": [first_version.clone()],
        "commitMessage": "the one commit",
        "components": {"agent": {"configuration": {"model": "token-model"}}},
        "clientToken": token,
    });
    let (status, first) = update_bundle(&router, &bundle_id, &body).await;
    assert_eq!(status, 200, "the first update succeeds, got {status} ({first})");
    let committed = text(&first, "versionId");

    // (case, the replayed body)
    let replays: [(&str, Value); 2] = [
        ("the same request again", body.clone()),
        (
            "the same token with other members changed",
            json!({
                "parentVersionIds": [first_version.clone()],
                "commitMessage": "changed",
                "description": "changed",
                "clientToken": token.clone(),
            }),
        ),
    ];

    for (case, replayed) in replays {
        let (status, answered) = update_bundle(&router, &bundle_id, &replayed).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a replayed token is not an error, got {status} ({answered})"
        );
        assert_eq!(
            text(&answered, "versionId"),
            committed,
            "case {case:?}: a replayed token answers with the first version, got {}",
            text(&answered, "versionId")
        );
        assert_eq!(
            answered["updatedAt"], first["updatedAt"],
            "case {case:?}: a replayed token reports the first commit's instant, got {} \
             against {}",
            answered["updatedAt"], first["updatedAt"]
        );

        let (status, version) = get_version(&router, &bundle_id, &committed).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the committed version is readable, got {status} ({version})"
        );
        assert_eq!(
            version["components"],
            json!({"agent": {"configuration": {"model": "token-model"}}}),
            "case {case:?}: a replayed token overwrites nothing, got {}",
            version["components"]
        );
        assert_eq!(
            version["lineageMetadata"]["commitMessage"],
            json!("the one commit"),
            "case {case:?}: a replayed token keeps the first commit's message, got {}",
            version["lineageMetadata"]["commitMessage"]
        );

        let (status, latest) = get_bundle(&router, &bundle_id, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the bundle is readable, got {status} ({latest})"
        );
        assert_eq!(
            text(&latest, "versionId"),
            committed,
            "case {case:?}: a replayed token commits no second version, got {}",
            text(&latest, "versionId")
        );
    }

    // A fresh token on the tip the replays left is a commit of its own.
    let (status, second) = update_bundle(
        &router,
        &bundle_id,
        &json!({
            "parentVersionIds": [committed.clone()],
            "commitMessage": "a second commit",
            "clientToken": client_token("other"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a fresh token commits a new version, got {status} ({second})"
    );
    assert_ne!(
        text(&second, "versionId"),
        committed,
        "a fresh token commits a version of its own, got {}",
        text(&second, "versionId")
    );
}
