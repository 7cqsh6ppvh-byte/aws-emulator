// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the identity a `ListWorkflowBuildVersions` entry states about
//! itself in its own tag map.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handlers — so what is asserted is what a
//! signed AWS SDK request observes.
//!
//! The rule under test: a listed workflow build version reports, in the entry's `tags` map,
//! the tags its create carried PLUS this service's own statement of that entry's identity —
//! `resourceArn`, which is the ARN of the very build version the entry stands for, and
//! `internalId`, the opaque identifier the service assigned that build version when it was
//! created. `internalId` belongs to the resource rather than to the call, so it is the same on
//! every later listing of that build version and differs between two build versions.
//!
//! Both keys are ones the modelled `TagKey` admits (`len 1..128`, pattern
//! `^(?!aws:)[a-zA-Z0-9\s_.:/=+\-@]*$`, from
//! `smithy_query(query="shape",shape="TagKey",model_path="services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json")`),
//! so they travel in the same `TagMap` the caller's tags do.
//!
//! The rows span what the rule generalises over: the stage the workflow was created for
//! (`BUILD`, `TEST`, `DISTRIBUTION`), how many tags the create carried (none, one, several),
//! whether the create itself supplied the key the service states, the semantic version, how
//! many build versions one name+version pair holds, and a name whose ARN carries a normalized
//! form of it. Paging and a delete of a sibling build version are driven as their own cases.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The tag key a listed entry's own build version ARN travels under.
pub(crate) const RESOURCE_ARN_TAG: &str = "resourceArn";

/// The tag key the identifier this service assigned the build version travels under.
pub(crate) const INTERNAL_ID_TAG: &str = "internalId";

/// A workflow document whose single step is one this service accepts.
fn document(step: &str) -> String {
    format!(
        "name: Identity\nschemaVersion: 1.0\nsteps:\n  - name: {step}\n    \
         action: LaunchInstance\n    onFailure: Abort\n"
    )
}

/// One emulator, mounted exactly as the router mounts it.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
}

/// Status and parsed body of one call signed for [`REGION`].
pub(crate) async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{REGION}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    let request = builder.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// The version ARN of one stage, name and version pattern in [`REGION`].
pub(crate) fn version_arn(stage: &str, name: &str, version: &str) -> String {
    format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:workflow/{stage}/{name}/{version}")
}

/// `CreateWorkflow` for one build version, answering the ARN it minted.
///
/// `token` is this create's own client token, and it names the step the document declares as
/// well: two creates of one name+version pair have to differ in their configuration, since "if
/// the configuration is identical to the latest build version, the request fails because that
/// workflow configuration already exists" (`CreateWorkflow`'s own documentation).
pub(crate) async fn given_workflow(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    workflow_type: &str,
    version: &str,
    tags: Option<&Value>,
    token: &str,
) -> String {
    let mut body = json!({
        "name": name,
        "semanticVersion": version,
        "type": workflow_type,
        "clientToken": token,
        "data": document(token),
    });
    if let Some(tags) = tags {
        body["tags"] = tags.clone();
    }
    let (status, created) = call(router, "PUT", "/CreateWorkflow", Some(&body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the create of {name:?} {version:?} to be accepted, got \
         {status} with {created}"
    );
    created
        .get("workflowBuildVersionArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The entries one `ListWorkflowBuildVersions` call reports, and the token it answered.
pub(crate) async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
) -> (Vec<Value>, Option<String>) {
    let (status, answered) = call(router, "POST", "/ListWorkflowBuildVersions", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {answered}"
    );
    let entries = answered["workflowSummaryList"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a workflowSummaryList in {answered}"));
    let token = answered
        .get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string);
    (entries, token)
}

/// One tag of a listed entry, as the listing reports it.
fn tag(case: &str, entry: &Value, key: &str) -> String {
    entry
        .pointer(&format!("/tags/{key}"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the entry to carry the tag {key:?}, got {entry}")
        })
        .to_string()
}

/// The ARN a listed entry reports for itself.
pub(crate) fn listed_arn(case: &str, entry: &Value) -> String {
    entry
        .get("arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected the entry to report its arn, got {entry}"))
        .to_string()
}

/// Assert the identity `entry` states about itself: the ARN tag is the entry's OWN ARN and the
/// internal id is a non-empty value. Answers that internal id, so a caller can compare it.
fn asserted_identity(case: &str, entry: &Value) -> String {
    let arn = listed_arn(case, entry);
    let reported = tag(case, entry, RESOURCE_ARN_TAG);
    assert_eq!(
        reported, arn,
        "case {case:?}: expected the {RESOURCE_ARN_TAG:?} tag to be the entry's own arn \
         ({arn:?}), got {reported:?}"
    );
    let internal_id = tag(case, entry, INTERNAL_ID_TAG);
    assert!(
        !internal_id.is_empty(),
        "case {case:?}: expected a non-empty {INTERNAL_ID_TAG:?} tag, got {internal_id:?}"
    );
    internal_id
}

/// What one row of the table below creates and then lists.
struct Row<'row> {
    case: &'row str,
    name: &'row str,
    /// The ARN's normalized form of `name`.
    normalized: &'row str,
    workflow_type: &'row str,
    version: &'row str,
    /// The tags the creates carry, or `None` for a create that carries the member not at all.
    tags: Option<Value>,
    /// The pairs the listing must still report for each entry, whatever the service adds.
    kept: Vec<(&'row str, &'row str)>,
    /// How many build versions of that name+version pair the row creates.
    builds: usize,
}

#[tokio::test]
async fn every_listed_build_version_states_its_own_identity_in_its_tags() {
    let rows = vec![
        Row {
            case: "a build workflow with one tag and two build versions",
            name: "identity-build",
            normalized: "identity-build",
            workflow_type: "BUILD",
            version: "1.0.0",
            tags: Some(json!({ "suite": "identity" })),
            kept: vec![("suite", "identity")],
            builds: 2,
        },
        Row {
            case: "a test workflow created with no tags at all",
            name: "identity-test",
            normalized: "identity-test",
            workflow_type: "TEST",
            version: "1.0.0",
            tags: None,
            kept: Vec::new(),
            builds: 1,
        },
        Row {
            case: "a distribution workflow with several tags",
            name: "identity-distribution",
            normalized: "identity-distribution",
            workflow_type: "DISTRIBUTION",
            version: "2.3.4",
            tags: Some(json!({ "team": "images", "tier": "gold", "owner": "sim2real" })),
            kept: vec![("team", "images"), ("tier", "gold"), ("owner", "sim2real")],
            builds: 1,
        },
        Row {
            case: "a create that supplied the key the service states for the entry",
            name: "identity-claimed-key",
            normalized: "identity-claimed-key",
            workflow_type: "BUILD",
            version: "3.0.0",
            tags: Some(json!({
                RESOURCE_ARN_TAG: "arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/elsewhere/9.9.9/9",
                "suite": "identity",
            })),
            kept: vec![("suite", "identity")],
            builds: 1,
        },
        Row {
            case: "a name whose ARN carries a normalized form of it",
            name: "Identity Probe",
            normalized: "identity-probe",
            workflow_type: "BUILD",
            version: "1.2.3",
            tags: Some(json!({ "suite": "identity" })),
            kept: vec![("suite", "identity")],
            builds: 3,
        },
    ];

    for row in &rows {
        let router = emulator();
        let mut minted: Vec<String> = Vec::new();
        for build in 1..=row.builds {
            minted.push(
                given_workflow(
                    &router,
                    row.case,
                    row.name,
                    row.workflow_type,
                    row.version,
                    row.tags.as_ref(),
                    &format!("identity-{}-{build}", row.normalized),
                )
                .await,
            );
        }

        let stage = row.workflow_type.to_lowercase();
        let (entries, _) = listed(
            &router,
            row.case,
            &json!({ "workflowVersionArn": version_arn(&stage, row.normalized, row.version) }),
        )
        .await;
        assert_eq!(
            entries.len(),
            row.builds,
            "case {:?}: expected {} listed build version(s), got {entries:?}",
            row.case,
            row.builds
        );

        let mut ids: Vec<String> = Vec::new();
        for entry in &entries {
            let internal_id = asserted_identity(row.case, entry);
            let arn = listed_arn(row.case, entry);
            assert!(
                minted.contains(&arn),
                "case {:?}: expected a build version the creates minted ({minted:?}), got {arn:?}",
                row.case
            );
            for (key, value) in &row.kept {
                let reported = tag(row.case, entry, key);
                assert_eq!(
                    reported, *value,
                    "case {:?}: expected the create's tag {key:?} kept as {value:?}, got \
                     {reported:?}",
                    row.case
                );
            }
            assert!(
                !ids.contains(&internal_id),
                "case {:?}: each build version carries an identifier of its own, but \
                 {internal_id:?} was reported twice",
                row.case
            );
            ids.push(internal_id);
        }
    }
}

#[tokio::test]
async fn the_identity_a_listing_states_belongs_to_the_resource_not_to_the_call() {
    let case = "two listings of the same two build versions, then a delete of the first";
    let router = emulator();
    let first = given_workflow(
        &router,
        case,
        "identity-stable",
        "BUILD",
        "1.0.0",
        Some(&json!({ "suite": "identity" })),
        "identity-stable-1",
    )
    .await;
    let second = given_workflow(
        &router,
        case,
        "identity-stable",
        "BUILD",
        "1.0.0",
        Some(&json!({ "suite": "identity" })),
        "identity-stable-2",
    )
    .await;

    let reference = json!({
        "workflowVersionArn": version_arn("build", "identity-stable", "1.0.x"),
    });
    let identities = |entries: &[Value]| -> Vec<(String, String)> {
        entries
            .iter()
            .map(|entry| (listed_arn(case, entry), asserted_identity(case, entry)))
            .collect()
    };

    let (entries, _) = listed(&router, case, &reference).await;
    let before = identities(&entries);
    assert_eq!(
        before.len(),
        2,
        "case {case:?}: expected both build versions listed, got {before:?}"
    );
    let (entries, _) = listed(&router, case, &reference).await;
    let again = identities(&entries);
    assert_eq!(
        again, before,
        "case {case:?}: a read reports the identity of the resource, so a second listing must \
         report {before:?}, got {again:?}"
    );

    // A delete takes one build version out of the listing and changes nothing about the
    // identity the others state.
    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("/DeleteWorkflow?workflowBuildVersionArn={first}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the delete of {first:?} to be accepted, got {status} with \
         {deleted}"
    );
    let (entries, _) = listed(&router, case, &reference).await;
    let after = identities(&entries);
    let kept: Vec<(String, String)> = before
        .iter()
        .filter(|(arn, _)| arn != &first)
        .cloned()
        .collect();
    assert_eq!(
        after, kept,
        "case {case:?}: expected the surviving build version {second:?} to state the identity \
         it already stated ({kept:?}), got {after:?}"
    );
}

#[tokio::test]
async fn each_page_states_the_identity_of_the_entry_that_page_carries() {
    let case = "a listing of every workflow of the Region, one entry per page";
    let router = emulator();
    let mut minted: Vec<String> = Vec::new();
    // Three resources that differ in stage, name and version, so the paged listing carries
    // entries of more than one workflow.
    for (index, (name, workflow_type, version)) in [
        ("identity-page-one", "BUILD", "1.0.0"),
        ("identity-page-one", "TEST", "1.0.0"),
        ("identity-page-two", "DISTRIBUTION", "4.5.6"),
    ]
    .into_iter()
    .enumerate()
    {
        minted.push(
            given_workflow(
                &router,
                case,
                name,
                workflow_type,
                version,
                Some(&json!({ "suite": "identity" })),
                &format!("identity-page-{index}"),
            )
            .await,
        );
    }

    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..minted.len() {
        let mut body = json!({ "maxResults": 1 });
        if let Some(token) = token.as_deref() {
            body["nextToken"] = json!(token);
        }
        let page_case = format!("{case}, page {page}");
        let (entries, next) = listed(&router, &page_case, &body).await;
        assert_eq!(
            entries.len(),
            1,
            "case {page_case:?}: expected one entry, got {entries:?}"
        );
        asserted_identity(&page_case, &entries[0]);
        walked.push(listed_arn(&page_case, &entries[0]));
        token = next;
    }
    walked.sort();
    let mut expected = minted.clone();
    expected.sort();
    assert_eq!(
        walked, expected,
        "case {case:?}: expected the pages to carry every build version {expected:?}, got \
         {walked:?}"
    );
}
