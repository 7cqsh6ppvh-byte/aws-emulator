// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for where the identity a `ListWorkflowBuildVersions` entry states
//! about itself STOPS: the workflow's own tag surface, and what a tag mutation does to it.
//!
//! The rule the listing itself follows — each entry reports the resource's tags plus
//! `resourceArn` (the ARN of the very build version the entry stands for) and `internalId` (the
//! identifier the service assigned that build version at create time) — is owned by
//! `workflow_summary_identity_tags.rs`, whose harness this suite drives rather than repeating.
//! What is asserted here is the other half of that rule:
//!
//! * those two entries are the LISTING's statement about the entry it carries, so a request
//!   that already names the build version — the single read `GetWorkflow`, and the tag listing
//!   `ListTagsForResource` — reports the tags the resource carries and neither of them;
//! * `internalId` belongs to the resource rather than to a call, so writing and removing the
//!   resource's tags (`TagResource`, `UntagResource`) moves what the listing reports for the
//!   caller's keys and leaves the identity it states untouched, on that build version and on
//!   its siblings alike;
//! * the service's two entries are written last, so a caller that writes those very keys onto
//!   the resource gets them back from the resource's own tag surface while the listing keeps
//!   stating the entry's own ARN and the service's own identifier.
//!
//! The rows span what the rule generalises over: the stage the workflow was created for
//! (`BUILD`, `TEST`, `DISTRIBUTION`), how many tags the create carried (none, one, several
//! across the modelled `TagKey`/`TagValue` character set), whether the caller supplied the keys
//! the service states, the semantic version, and how many build versions one name+version pair
//! holds.
//!
//! A served tag mutation answers [`TAG_MUTATION_SUCCESS_STATUS`]; the status and the body it
//! carries are owned by `tag_mutation_no_content.rs`.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::untag_resource::{encode_label, tag_object};
use crate::workflow_summary_identity_tags::{
    call, emulator, given_workflow, listed, listed_arn, version_arn, INTERNAL_ID_TAG,
    RESOURCE_ARN_TAG,
};

/// The status a SERVED tag mutation answers: both tagging mutations' modelled output structures
/// declare no member, so the answer carries nothing to parse and is 204 No Content.
const TAG_MUTATION_SUCCESS_STATUS: u16 = 204;

/// The `tags` member of one response object, as a map. An object that carries no `tags` carries
/// no tags, which is the empty map.
fn tags_of(case: &str, value: &Value) -> BTreeMap<String, String> {
    match value.get("tags") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(key, value)| {
                let text = value.as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: expected text for the tag {key:?}, got {value}")
                });
                (key.clone(), text.to_string())
            })
            .collect(),
        Some(other) => panic!("case {case:?}: expected tags to be a map, got {other}"),
    }
}

/// The pairs as the map an assertion compares against, so key order never matters.
fn tag_map(tags: &[(&str, &str)]) -> BTreeMap<String, String> {
    tags.iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// The entry of `entries` that stands for the build version `arn` names.
fn entry_for<'list>(case: &str, entries: &'list [Value], arn: &str) -> &'list Value {
    entries
        .iter()
        .find(|entry| listed_arn(case, entry) == arn)
        .unwrap_or_else(|| panic!("case {case:?}: expected an entry for {arn:?}, got {entries:?}"))
}

/// The tags the `GetWorkflow` read of `arn` reports.
async fn tags_from_get(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (status, body) = call(
        router,
        "GET",
        &format!("/GetWorkflow?workflowBuildVersionArn={arn}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the read of {arn:?} to answer HTTP 200, got {status} with {body}"
    );
    let workflow = body
        .get("workflow")
        .unwrap_or_else(|| panic!("case {case:?}: expected a workflow in {body}"));
    tags_of(case, workflow)
}

/// The tags the `ListTagsForResource` call for `arn` reports. The ARN rides in the URI path, as
/// the modelled `@httpLabel` puts it, percent-encoded the way a non-greedy label is.
async fn tags_from_tag_listing(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (status, body) = call(router, "GET", &format!("/tags/{}", encode_label(arn)), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the tag listing of {arn:?} to answer HTTP 200, got {status} \
         with {body}"
    );
    tags_of(case, &body)
}

/// `TagResource` writing `tags` onto `arn`.
async fn tag_resource(router: &MultiServiceRouter, case: &str, arn: &str, tags: &[(&str, &str)]) {
    let (status, body) = call(
        router,
        "POST",
        &format!("/tags/{}", encode_label(arn)),
        Some(&json!({ "tags": tag_object(tags) })),
    )
    .await;
    assert_eq!(
        status, TAG_MUTATION_SUCCESS_STATUS,
        "case {case:?}: expected the tagging of {arn:?} to answer HTTP \
         {TAG_MUTATION_SUCCESS_STATUS}, got {status} with {body}"
    );
}

/// `UntagResource` taking `keys` off `arn`: the modelled `tagKeys` list is an `@httpQuery`
/// member, so each key travels as its own `tagKeys` parameter.
async fn untag_resource(router: &MultiServiceRouter, case: &str, arn: &str, keys: &[&str]) {
    let query = keys
        .iter()
        .map(|key| format!("tagKeys={}", encode_label(key)))
        .collect::<Vec<_>>()
        .join("&");
    let (status, body) = call(
        router,
        "DELETE",
        &format!("/tags/{}?{query}", encode_label(arn)),
        None,
    )
    .await;
    assert_eq!(
        status, TAG_MUTATION_SUCCESS_STATUS,
        "case {case:?}: expected the untagging of {arn:?} to answer HTTP \
         {TAG_MUTATION_SUCCESS_STATUS}, got {status} with {body}"
    );
}

/// Assert the WHOLE tag map a listed entry reports: the `resource_tags` the resource carries,
/// with the entry's own ARN under [`RESOURCE_ARN_TAG`] and a non-empty [`INTERNAL_ID_TAG`]
/// written over them, and nothing else. Answers that identifier, so a caller can compare it
/// across calls.
fn asserted_listed_tags(
    case: &str,
    entry: &Value,
    resource_tags: &BTreeMap<String, String>,
) -> String {
    let arn = listed_arn(case, entry);
    let reported = tags_of(case, entry);
    let internal_id = reported
        .get(INTERNAL_ID_TAG)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the entry for {arn:?} to carry the tag \
                 {INTERNAL_ID_TAG:?}, got {reported:?}"
            )
        })
        .clone();
    assert!(
        !internal_id.is_empty(),
        "case {case:?}: expected a non-empty {INTERNAL_ID_TAG:?} tag for {arn:?}, got \
         {internal_id:?}"
    );
    let mut expected = resource_tags.clone();
    expected.insert(RESOURCE_ARN_TAG.to_string(), arn.clone());
    expected.insert(INTERNAL_ID_TAG.to_string(), internal_id.clone());
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the entry for {arn:?} to report the resource's tags plus its \
         own identity ({expected:?}), got {reported:?}"
    );
    internal_id
}

/// The value the row whose create claims [`RESOURCE_ARN_TAG`] writes under it: deliberately a
/// well-formed build version ARN of ANOTHER Region, account, stage, name and version, so it is
/// not the ARN of any entry this suite lists whatever Region the calls are signed for — which
/// is the whole point of the row, and why it is coupled to none of this suite's constants.
const ANOTHER_BUILD_VERSION_ARN: &str =
    "arn:aws:imagebuilder:eu-west-1:000000000001:workflow/distribution/elsewhere/9.9.9/9";

/// What one row of the table below creates, and the tags its creates carry.
struct Row<'row> {
    case: &'row str,
    name: &'row str,
    workflow_type: &'row str,
    version: &'row str,
    tags: &'row [(&'row str, &'row str)],
    builds: usize,
}

#[tokio::test]
async fn the_tag_surface_of_a_build_version_reports_the_callers_tags_alone() {
    let rows = [
        Row {
            case: "a build workflow with one tag and two build versions",
            name: "surface-build",
            workflow_type: "BUILD",
            version: "1.0.0",
            tags: &[("sim2real", "probe")],
            builds: 2,
        },
        Row {
            case: "a test workflow created with no tags at all",
            name: "surface-test",
            workflow_type: "TEST",
            version: "1.0.0",
            tags: &[],
            builds: 1,
        },
        Row {
            case: "a distribution workflow whose create claimed both keys the service states",
            name: "surface-distribution",
            workflow_type: "DISTRIBUTION",
            version: "2.3.4",
            tags: &[
                (RESOURCE_ARN_TAG, ANOTHER_BUILD_VERSION_ARN),
                (INTERNAL_ID_TAG, "caller-supplied"),
                ("cost center", "eng/platform"),
                ("empty", ""),
            ],
            builds: 3,
        },
    ];

    for row in &rows {
        let router = emulator();
        let created = if row.tags.is_empty() {
            None
        } else {
            Some(tag_object(row.tags))
        };
        let mut minted: Vec<String> = Vec::new();
        for build in 1..=row.builds {
            minted.push(
                given_workflow(
                    &router,
                    row.case,
                    row.name,
                    row.workflow_type,
                    row.version,
                    created.as_ref(),
                    &format!("{}-{build}", row.name),
                )
                .await,
            );
        }

        let stage = row.workflow_type.to_lowercase();
        let reference = json!({ "workflowVersionArn": version_arn(&stage, row.name, row.version) });
        let (entries, _) = listed(&router, row.case, &reference).await;
        assert_eq!(
            entries.len(),
            row.builds,
            "case {:?}: expected {} listed build version(s), got {entries:?}",
            row.case,
            row.builds
        );

        let resource_tags = tag_map(row.tags);
        for arn in &minted {
            let entry = entry_for(row.case, &entries, arn);
            let internal_id = asserted_listed_tags(row.case, entry, &resource_tags);
            if let Some(claimed) = resource_tags.get(INTERNAL_ID_TAG) {
                assert_ne!(
                    &internal_id, claimed,
                    "case {:?}: expected the service's own {INTERNAL_ID_TAG:?} for {arn:?}, not \
                     the caller's {claimed:?}",
                    row.case
                );
            }

            // The requests that already name the build version are told only what the resource
            // carries: neither of the listing's two entries is part of the resource's tags.
            let from_get = tags_from_get(&router, row.case, arn).await;
            assert_eq!(
                from_get, resource_tags,
                "case {:?}: expected the read of {arn:?} to report {resource_tags:?}, got \
                 {from_get:?}",
                row.case
            );
            let from_tag_listing = tags_from_tag_listing(&router, row.case, arn).await;
            assert_eq!(
                from_tag_listing, resource_tags,
                "case {:?}: expected the tag listing of {arn:?} to report {resource_tags:?}, got \
                 {from_tag_listing:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_tag_mutation_moves_the_tags_and_not_the_identity_the_listing_states() {
    let case = "two build versions of one name, the first one tagged and untagged";
    let router = emulator();
    let name = "surface-mutated";
    let created = tag_object(&[("sim2real", "probe")]);
    let first = given_workflow(
        &router,
        case,
        name,
        "BUILD",
        "1.0.0",
        Some(&created),
        "surface-mutated-1",
    )
    .await;
    let second = given_workflow(
        &router,
        case,
        name,
        "BUILD",
        "1.0.0",
        Some(&created),
        "surface-mutated-2",
    )
    .await;
    let reference = json!({ "workflowVersionArn": version_arn("build", name, "1.0.0") });
    let at_create = tag_map(&[("sim2real", "probe")]);

    let (entries, _) = listed(&router, case, &reference).await;
    let first_id = asserted_listed_tags(case, entry_for(case, &entries, &first), &at_create);
    let second_id = asserted_listed_tags(case, entry_for(case, &entries, &second), &at_create);

    // A tagging call writes the RESOURCE's tags: the listed entry reports them, still with the
    // identity it already stated, and the sibling build version is untouched.
    tag_resource(
        &router,
        case,
        &first,
        &[("sim2real", "replaced"), ("stage", "prod")],
    )
    .await;
    let tagged = tag_map(&[("sim2real", "replaced"), ("stage", "prod")]);
    let (entries, _) = listed(&router, case, &reference).await;
    let after_tagging = asserted_listed_tags(case, entry_for(case, &entries, &first), &tagged);
    assert_eq!(
        after_tagging, first_id,
        "case {case:?}: the identity belongs to the resource, so tagging {first:?} must leave it \
         at {first_id:?}, got {after_tagging:?}"
    );
    let sibling = asserted_listed_tags(case, entry_for(case, &entries, &second), &at_create);
    assert_eq!(
        sibling, second_id,
        "case {case:?}: expected the sibling {second:?} to keep {second_id:?}, got {sibling:?}"
    );

    // An untagging call takes the key off the resource, and the entry still states its identity.
    untag_resource(&router, case, &first, &["sim2real"]).await;
    let untagged = tag_map(&[("stage", "prod")]);
    let (entries, _) = listed(&router, case, &reference).await;
    let after_untagging = asserted_listed_tags(case, entry_for(case, &entries, &first), &untagged);
    assert_eq!(
        after_untagging, first_id,
        "case {case:?}: expected the untagged {first:?} to keep {first_id:?}, got \
         {after_untagging:?}"
    );

    // A caller that writes the keys the service states writes its own tags: the resource's tag
    // surface reports what it wrote, and the listing keeps stating the entry's own identity.
    tag_resource(
        &router,
        case,
        &first,
        &[
            (RESOURCE_ARN_TAG, second.as_str()),
            (INTERNAL_ID_TAG, "caller-supplied"),
        ],
    )
    .await;
    let claimed = tag_map(&[
        ("stage", "prod"),
        (RESOURCE_ARN_TAG, second.as_str()),
        (INTERNAL_ID_TAG, "caller-supplied"),
    ]);
    let reported = tags_from_tag_listing(&router, case, &first).await;
    assert_eq!(
        reported, claimed,
        "case {case:?}: expected the resource's tags to be {claimed:?}, got {reported:?}"
    );
    let (entries, _) = listed(&router, case, &reference).await;
    let after_claiming = asserted_listed_tags(case, entry_for(case, &entries, &first), &claimed);
    assert_eq!(
        after_claiming, first_id,
        "case {case:?}: expected the listing to keep stating {first_id:?} for {first:?}, got \
         {after_claiming:?}"
    );
}
