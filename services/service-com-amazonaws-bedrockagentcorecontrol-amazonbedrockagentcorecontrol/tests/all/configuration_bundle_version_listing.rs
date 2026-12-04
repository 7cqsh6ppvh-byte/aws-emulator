// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListConfigurationBundleVersions`: the version
//! history ONE configuration bundle holds, as a paginated, filterable listing.
//!
//! The rule under test: the listing reports every commit the addressed bundle
//! holds — the one `CreateConfigurationBundle` minted and every one
//! `UpdateConfigurationBundle` appended — projected onto the members
//! `ConfigurationBundleVersionSummary` declares off the same stored commit a
//! read of that version reports, narrowed by each member of the request's
//! `VersionFilter` conjunctively, in one deterministic order cut into pages of
//! at most `maxResults` entries that resume exactly where the previous page
//! ended; a `bundleId` this account holds no bundle for is the family's
//! modelled 404; and the listing writes nothing a later caller can see.
//!
//! Sources: `smithy_query(query="operation",operation="\
//! ListConfigurationBundleVersions,CreateConfigurationBundle,\
//! UpdateConfigurationBundle,GetConfigurationBundleVersion")` for the routes,
//! the success statuses, the `@httpQuery` members (`nextToken`, `maxResults`
//! range 1..100) and the modelled errors, and
//! `smithy_query(query="shape",shape="VersionFilter,\
//! ConfigurationBundleVersionSummary,BranchName")` for the filter's members and
//! the summary's.
//!
//! Every test drives the service the way the router does: an `http::Request`
//! through [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`),
//! the boundary constraint validation and the handlers are all exercised. The
//! store is the one shared engine, so what one request writes is what the next
//! request reads.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the tests sign for.
const REGION: &str = "us-east-1";

/// The account id every emulated ARN carries (`engine::mock_account_id`).
const ACCOUNT: &str = "000000000000";

/// The branch a version belongs to when neither the create nor its parent names
/// one, which the model documents on `CreateConfigurationBundleRequest$branchName`
/// ("Defaults to mainline if not specified").
const DEFAULT_BRANCH: &str = "mainline";

/// A second branch the history below forks onto, inside `BranchName`'s modelled
/// pattern (`^[a-zA-Z][a-zA-Z0-9_/-]{0,127}$`).
const FEATURE_BRANCH: &str = "team/experiment";

/// A `ConfigurationBundleId` inside the modelled pattern
/// (`^[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$`) that no bundle holds.
const UNHELD_BUNDLE_ID: &str = "absent-aaaaaaaaaa";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service in `region`. It is what the
/// router routes on, and what the handlers read the ARN region from.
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

/// `UpdateConfigurationBundle`: `PUT /configuration-bundles/{bundleId}`, which
/// commits a new version onto the bundle's history.
async fn update_bundle(router: &MultiServiceRouter, bundle_id: &str, body: &Value) -> (u16, Value) {
    send(
        router,
        "PUT",
        &format!("/configuration-bundles/{bundle_id}"),
        Some(body),
    )
    .await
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

/// `ListConfigurationBundleVersions`:
/// `POST /configuration-bundles/{bundleId}/versions`, with `filter` in the body
/// and `maxResults`/`nextToken` as `@httpQuery` members.
async fn list_versions(
    router: &MultiServiceRouter,
    bundle_id: &str,
    filter: Option<&Value>,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> (u16, Value) {
    let mut query: Vec<String> = Vec::new();
    if let Some(max) = max_results {
        query.push(format!("maxResults={max}"));
    }
    if let Some(token) = next_token {
        query.push(format!("nextToken={token}"));
    }
    let uri = if query.is_empty() {
        format!("/configuration-bundles/{bundle_id}/versions")
    } else {
        format!(
            "/configuration-bundles/{bundle_id}/versions?{}",
            query.join("&")
        )
    };
    let body = match filter {
        Some(filter) => json!({"filter": filter}),
        None => json!({}),
    };
    send(router, "POST", &uri, Some(&body)).await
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

/// The `versions` a listing reported.
fn listed(body: &Value) -> Vec<Value> {
    body.get("versions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `versionId`s a listing reported, in the order it reported them.
fn listed_ids(body: &Value) -> Vec<String> {
    listed(body)
        .iter()
        .map(|version| text(version, "versionId"))
        .collect()
}

/// One commit of the history the tests build: the version it minted, the branch
/// it landed on and the creation source it claimed.
struct Commit {
    version_id: String,
    branch: String,
    created_by: Option<&'static str>,
}

/// Build one bundle with a history that spans what the rule generalises over:
/// several commits, two branches (the default one and a forked one), and
/// commits with and without a creation source.
///
/// Answers the bundle id and the commits in the order they were made.
async fn history(router: &MultiServiceRouter, bundle_name: &str) -> (String, Vec<Commit>) {
    let (status, created) = create_bundle(
        router,
        &json!({
            "bundleName": bundle_name,
            "components": {"agent": {"configuration": {"model": "a-model"}}},
            "createdBy": {"name": "user"},
            "commitMessage": "initial import",
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "the create of {bundle_name:?} succeeds, got {status} ({created})"
    );
    let bundle_id = text(&created, "bundleId");
    let mut commits = vec![Commit {
        version_id: text(&created, "versionId"),
        branch: DEFAULT_BRANCH.to_string(),
        created_by: Some("user"),
    }];

    // (the branch the commit names, the creation source it claims)
    let appended: [(Option<&str>, Option<&'static str>); 4] = [
        // No branch: "inherits the parent's branch", so this lands on the
        // default one.
        (None, Some("optimization-job")),
        // A fork off the default branch's tip.
        (Some(FEATURE_BRANCH), Some("user")),
        // A second commit on the fork, with no creation source at all.
        (Some(FEATURE_BRANCH), None),
        // Back onto the default branch, whose tip is still the second commit.
        (Some(DEFAULT_BRANCH), None),
    ];

    for (index, (branch, created_by)) in appended.into_iter().enumerate() {
        let branch_for_parent = branch.unwrap_or(DEFAULT_BRANCH);
        // "If the branch already exists, the first parent must be the latest
        // version on that branch"; a branch with no commit yet is forked from
        // the tip of the default one.
        let parent = commits
            .iter()
            .rev()
            .find(|commit| commit.branch == branch_for_parent)
            .or_else(|| {
                commits
                    .iter()
                    .rev()
                    .find(|commit| commit.branch == DEFAULT_BRANCH)
            })
            .expect("the history holds a parent to commit onto");
        let mut body = json!({
            "parentVersionIds": [parent.version_id.clone()],
            "commitMessage": format!("commit {}", index + 2),
            "components": {"agent": {"configuration": {"model": format!("model-{index}")}}},
        });
        if let Some(branch) = branch {
            body["branchName"] = json!(branch);
        }
        if let Some(name) = created_by {
            body["createdBy"] = json!({"name": name});
        }

        let (status, updated) = update_bundle(router, &bundle_id, &body).await;
        assert_eq!(
            status, 200,
            "commit {} of {bundle_name:?} succeeds, got {status} ({updated})",
            index + 2
        );
        commits.push(Commit {
            version_id: text(&updated, "versionId"),
            branch: branch_for_parent.to_string(),
            created_by,
        });
    }

    (bundle_id, commits)
}

/// The whole history of a bundle is reported, in commit order, with every
/// summary member projecting the same stored commit the read of that version
/// reports.
#[tokio::test]
async fn the_listing_reports_every_commit_of_the_bundle() {
    let router = router();
    let (bundle_id, commits) = history(&router, "listed_bundle").await;
    // A second bundle with its own history, so the listing is shown to report
    // the addressed bundle's versions and nobody else's.
    let (other_bundle, other_commits) = history(&router, "other_bundle").await;

    for (case, bundle_id, commits) in [
        ("the first bundle", bundle_id.as_str(), &commits),
        ("the second bundle", other_bundle.as_str(), &other_commits),
    ] {
        let (status, answered) = list_versions(&router, bundle_id, None, None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListConfigurationBundleVersions, got {status} \
             ({answered})"
        );
        assert_eq!(
            answered.get("nextToken").cloned().unwrap_or(Value::Null),
            Value::Null,
            "case {case:?}: a page holding the whole history resumes nothing, got {}",
            answered.get("nextToken").cloned().unwrap_or(Value::Null)
        );
        let expected: Vec<String> = commits
            .iter()
            .map(|commit| commit.version_id.clone())
            .collect();
        assert_eq!(
            listed_ids(&answered),
            expected,
            "case {case:?}: expected the bundle's commits in commit order, got {:?}",
            listed_ids(&answered)
        );

        for (commit, summary) in commits.iter().zip(listed(&answered)) {
            let version_id = &commit.version_id;
            assert_eq!(
                text(&summary, "bundleId"),
                bundle_id,
                "case {case:?} version {version_id}: the summary names the bundle that holds it, \
                 got {}",
                text(&summary, "bundleId")
            );
            assert_eq!(
                text(&summary, "bundleArn"),
                format!(
                    "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:configuration-bundle/{bundle_id}"
                ),
                "case {case:?} version {version_id}: expected the modelled \
                 ConfigurationBundleArn, got {}",
                text(&summary, "bundleArn")
            );

            // The summary and the read of that version project ONE stored
            // commit, so they cannot disagree.
            let (status, read) = get_version(&router, bundle_id, version_id).await;
            assert_eq!(
                status, 200,
                "case {case:?} version {version_id}: expected HTTP 200 reading the version, got \
                 {status} ({read})"
            );
            for member in ["bundleArn", "bundleId", "versionId", "lineageMetadata"] {
                assert_eq!(
                    summary[member], read[member],
                    "case {case:?} version {version_id}: the listing and the read agree on \
                     {member}, got {} against {}",
                    summary[member], read[member]
                );
            }
            assert_eq!(
                summary["versionCreatedAt"], read["versionCreatedAt"],
                "case {case:?} version {version_id}: versionCreatedAt is the commit's own \
                 instant, got {} against {}",
                summary["versionCreatedAt"], read["versionCreatedAt"]
            );
            assert_eq!(
                summary["lineageMetadata"]["branchName"],
                json!(commit.branch),
                "case {case:?} version {version_id}: expected the commit on branch {:?}, got {}",
                commit.branch,
                summary["lineageMetadata"]["branchName"]
            );
            assert_eq!(
                summary["lineageMetadata"]["createdBy"],
                commit
                    .created_by
                    .map_or(Value::Null, |name| json!({"name": name})),
                "case {case:?} version {version_id}: the creation source reads back as \
                 committed, got {}",
                summary["lineageMetadata"]["createdBy"]
            );
        }

        // A listing changes nothing a later caller sees.
        let (status, again) = list_versions(&router, bundle_id, None, None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 listing again, got {status} ({again})"
        );
        assert_eq!(
            again, answered,
            "case {case:?}: a listing does not change what the next listing reports, got {again}"
        );
    }
}

/// Each member of `VersionFilter` narrows the history, and the members combine.
///
/// The rows differ along which member filters (branch, creation source, latest
/// per branch), whether it matches many commits, one or none, and which
/// combinations of them are asked for at once. Source for the members and their
/// documented meaning: `smithy_query(query="shape",shape="VersionFilter")`.
#[tokio::test]
async fn a_version_filter_narrows_the_listing() {
    let router = router();
    let (bundle_id, commits) = history(&router, "filtered_bundle").await;

    let id = |index: usize| commits[index].version_id.clone();

    // (case, the filter, the commit indices expected, in commit order)
    let rows: [(&str, Option<Value>, Vec<usize>); 10] = [
        ("no filter at all", None, vec![0, 1, 2, 3, 4]),
        (
            "an empty filter narrows nothing",
            Some(json!({})),
            vec![0, 1, 2, 3, 4],
        ),
        (
            "the default branch",
            Some(json!({"branchName": DEFAULT_BRANCH})),
            vec![0, 1, 4],
        ),
        (
            "the forked branch",
            Some(json!({"branchName": FEATURE_BRANCH})),
            vec![2, 3],
        ),
        (
            "a branch no commit landed on",
            Some(json!({"branchName": "release-2024"})),
            vec![],
        ),
        (
            "a creation source two commits claim",
            Some(json!({"createdByName": "user"})),
            vec![0, 2],
        ),
        (
            "a creation source one commit claims",
            Some(json!({"createdByName": "optimization-job"})),
            vec![1],
        ),
        (
            "a creation source no commit claims",
            Some(json!({"createdByName": "system"})),
            vec![],
        ),
        (
            "the latest version of each branch",
            Some(json!({"latestPerBranch": true})),
            vec![3, 4],
        ),
        (
            "latestPerBranch false returns all versions",
            Some(json!({"latestPerBranch": false})),
            vec![0, 1, 2, 3, 4],
        ),
    ];

    for (case, filter, expected) in rows {
        let (status, answered) =
            list_versions(&router, &bundle_id, filter.as_ref(), None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListConfigurationBundleVersions, got {status} \
             ({answered})"
        );
        let expected: Vec<String> = expected.into_iter().map(id).collect();
        assert_eq!(
            listed_ids(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            listed_ids(&answered)
        );
    }

    // The members COMBINE: each one narrows what the others left.
    // (case, the filter, the commit indices expected)
    let combined: [(&str, Value, Vec<usize>); 4] = [
        (
            "the latest version of one named branch",
            json!({"branchName": DEFAULT_BRANCH, "latestPerBranch": true}),
            vec![4],
        ),
        (
            "the latest version of the forked branch",
            json!({"branchName": FEATURE_BRANCH, "latestPerBranch": true}),
            vec![3],
        ),
        (
            "a creation source on one branch",
            json!({"branchName": FEATURE_BRANCH, "createdByName": "user"}),
            vec![2],
        ),
        (
            "the latest per branch of the commits one source claims",
            json!({"createdByName": "user", "latestPerBranch": true}),
            vec![0, 2],
        ),
    ];

    for (case, filter, expected) in combined {
        let (status, answered) = list_versions(&router, &bundle_id, Some(&filter), None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListConfigurationBundleVersions, got {status} \
             ({answered})"
        );
        let expected: Vec<String> = expected.into_iter().map(id).collect();
        assert_eq!(
            listed_ids(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            listed_ids(&answered)
        );
    }
}

/// The listing pages: every page holds at most `maxResults` entries and resumes
/// exactly where the previous one ended, so walking the pages yields the whole
/// history once, in the order one unpaged call reports it.
///
/// The rows differ along the page size, from one entry per page through exactly
/// the history's length to the modelled ceiling, and along whether a filter
/// narrows what is paged.
#[tokio::test]
async fn the_listing_pages_over_the_history() {
    let router = router();
    let (bundle_id, _) = history(&router, "paged_bundle").await;

    let (status, whole) = list_versions(&router, &bundle_id, None, None, None).await;
    assert_eq!(status, 200, "the unpaged listing succeeds, got {status} ({whole})");
    let whole_ids = listed_ids(&whole);

    // (case, the filter, the page size, the ids expected over the whole walk).
    // `maxResults` has the modelled range 1..100, so the rows span its lower
    // bound, sizes around the history's own length and its published ceiling.
    let filtered: Vec<String> = {
        let (status, answered) = list_versions(
            &router,
            &bundle_id,
            Some(&json!({"branchName": DEFAULT_BRANCH})),
            None,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "the unpaged filtered listing succeeds, got {status} ({answered})"
        );
        listed_ids(&answered)
    };
    let rows: [(&str, Option<Value>, i32, &Vec<String>); 6] = [
        ("one entry per page", None, 1, &whole_ids),
        ("two entries per page", None, 2, &whole_ids),
        ("exactly the history's length", None, 5, &whole_ids),
        ("the modelled ceiling", None, 100, &whole_ids),
        (
            "one entry per page of a filtered history",
            Some(json!({"branchName": DEFAULT_BRANCH})),
            1,
            &filtered,
        ),
        (
            "two entries per page of a filtered history",
            Some(json!({"branchName": DEFAULT_BRANCH})),
            2,
            &filtered,
        ),
    ];

    for (case, filter, page_size, expected) in rows {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One page per entry at worst, plus one for the terminating page.
        for _ in 0..=expected.len() {
            let (status, page) = list_versions(
                &router,
                &bundle_id,
                filter.as_ref(),
                Some(page_size),
                token.as_deref(),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 for a page, got {status} ({page})"
            );
            let ids = listed_ids(&page);
            assert!(
                ids.len() <= usize::try_from(page_size).expect("a positive page size"),
                "case {case:?}: a page holds at most {page_size} entries, got {}",
                ids.len()
            );
            walked.extend(ids);
            token = page
                .get("nextToken")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the page walk ends, got a further token {token:?}"
        );
        assert_eq!(
            &walked, expected,
            "case {case:?}: expected the walk to report {expected:?} once, got {walked:?}"
        );
    }
}

/// What the listing refuses: a bundle this service does not hold, and a
/// `nextToken` it never issued.
#[tokio::test]
async fn the_listing_refuses_what_it_cannot_serve() {
    let router = router();
    let (bundle_id, _) = history(&router, "refusing_bundle").await;

    let (status, answered) = list_versions(&router, UNHELD_BUNDLE_ID, None, None, None).await;
    assert_eq!(
        status, 404,
        "a bundleId no bundle holds is the modelled 404, got {status} ({answered})"
    );
    assert_eq!(
        error_code(&answered),
        "ResourceNotFoundException",
        "expected ResourceNotFoundException, got {} ({answered})",
        error_code(&answered)
    );

    // (case, the token). The codec is hex over the store key the page ended on,
    // so each of these is a token no page of this service ever handed back.
    let rows: [(&str, &str); 3] = [
        ("a token that is not hex at all", "not-a-token"),
        ("a token with an odd number of hex digits", "abc"),
        ("hex that decodes to no text", "ff"),
    ];
    for (case, token) in rows {
        let (status, answered) =
            list_versions(&router, &bundle_id, None, Some(2), Some(token)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the modelled 400 for a token this service did not issue, got \
             {status} ({answered})"
        );
        assert_eq!(
            error_code(&answered),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {} ({answered})",
            error_code(&answered)
        );
    }

    // The refusals wrote nothing: the history is reported in full afterwards.
    let (status, answered) = list_versions(&router, &bundle_id, None, None, None).await;
    assert_eq!(
        status, 200,
        "the history is still listable, got {status} ({answered})"
    );
    assert_eq!(
        listed_ids(&answered).len(),
        5,
        "expected the five commits the history holds, got {:?}",
        listed_ids(&answered)
    );
}
