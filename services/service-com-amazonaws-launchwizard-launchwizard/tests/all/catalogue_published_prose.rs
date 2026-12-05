// SPDX-License-Identifier: CC0-1.0

//! Cover for the PROSE and the MEMBERSHIP of the read-only reference catalogue the Launch
//! Wizard catalogue reads answer from, driven over HTTP through the same router the
//! production emulator serves with.
//!
//! RULE: a reference catalogue the API only reads reports, for every entry and every
//! deployment pattern it publishes, the text published for THAT row, held per row — a
//! description says what the row deploys rather than restating the row's own display name
//! or its entry's, an entry carries the owner the catalogue publishes for it and no owner
//! member at all where the catalogue publishes none — and every workload the catalogue
//! publishes is served by the per-workload pattern listing, so the not-found refusal
//! belongs to a name the catalogue publishes nothing under.
//!
//! The rows span the WHOLE catalogue rather than the entries one report cites: both kinds
//! of entry (the applications Launch Wizard deploys itself and the AWS Solutions Library
//! solutions it deploys for their owners), two to eight patterns each, every form the
//! pattern names take, and the entry whose patterns differ along one dimension alone —
//! read off the listing itself, so an entry added to the catalogue is covered here without
//! this suite being edited.

use serde_json::{json, Value};
use service_com_amazonaws_launchwizard_launchwizard::state::WORKLOAD_NOT_FOUND_MESSAGE;

use crate::deployment_lifecycle::create;
use crate::harness::{catalogue, Harness};

/// The routes the model binds the catalogue reads to.
const WORKLOADS_PATH: &str = "/listWorkloads";
/// See [`WORKLOADS_PATH`].
const PATTERNS_PATH: &str = "/listWorkloadDeploymentPatterns";
/// See [`WORKLOADS_PATH`].
const PATTERN_PATH: &str = "/getWorkloadDeploymentPattern";
/// See [`WORKLOADS_PATH`].
const DEPLOYMENT_PATH: &str = "/getDeployment";

/// The HTTP status and wire error code a name the catalogue publishes nothing under is
/// refused with (`ResourceNotFoundException`, `errorKind: client`, `httpError: 404`).
const NOT_FOUND: u16 = 404;
/// See [`NOT_FOUND`].
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// A string member of a reported record.
fn text(case: &str, record: &Value, member: &str) -> String {
    record[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be reported as text, got {record}"))
        .to_string()
}

/// The `workloads` the catalogue listing reports, in the order it reports them.
async fn listed_entries(harness: &Harness) -> Vec<Value> {
    let body = harness.ok("listWorkloads", WORKLOADS_PATH, json!({})).await;
    let listed = body["workloads"]
        .as_array()
        .unwrap_or_else(|| panic!("ListWorkloads must report a workloads list: {body}"))
        .clone();
    assert!(
        listed.len() >= 2,
        "the catalogue must publish more than one entry for these rows to span it, got {body}"
    );
    listed
}

/// The `workloadDeploymentPatterns` the per-workload listing reports for `workload`.
async fn patterns_of(harness: &Harness, workload: &str) -> Vec<Value> {
    let body = harness
        .ok(workload, PATTERNS_PATH, json!({"workloadName": workload}))
        .await;
    let listed = body["workloadDeploymentPatterns"]
        .as_array()
        .unwrap_or_else(|| panic!("case {workload:?}: no workloadDeploymentPatterns: {body}"))
        .clone();
    assert!(
        !listed.is_empty(),
        "case {workload:?}: a published entry must offer at least one deployment pattern"
    );
    listed
}

/// The texts a description would carry if it were COMPOSED out of the display names
/// around it rather than published for its own row: the row's own label, its entry's, and
/// the "<label> deployment for <entry>." restatement either of them yields.
///
/// A row whose description is one of these conveys nothing the caller cannot already read
/// off its display name, which is exactly what a catalogue's description is for.
fn composed_forms(display_name: &str, entry_display_name: &str) -> Vec<String> {
    vec![
        display_name.to_string(),
        entry_display_name.to_string(),
        format!("{display_name} deployment for {entry_display_name}."),
        format!("{display_name} deployment."),
        format!("{entry_display_name} deployment."),
        format!("{display_name} for {entry_display_name}."),
        format!("{display_name} deployment for {entry_display_name} on AWS."),
    ]
}

/// One text as the comparison against [`composed_forms`] reads it: its letters and digits,
/// lower-cased.
///
/// Compared this way rather than byte for byte, because a restatement of a display name is
/// a restatement whatever its capitalisation and punctuation — a check that only an exact
/// copy fails is defeated by one character of case.
fn comparable(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[tokio::test]
async fn no_published_description_is_composed_out_of_the_display_names_around_it() {
    let harness = Harness::new();
    for summary in listed_entries(&harness).await {
        let workload = text("listWorkloads", &summary, "workloadName");
        let entry_display_name = text(&workload, &summary, "displayName");
        let entry_description = text(&workload, &summary, "description");

        // An entry's own description is published text as much as a pattern's.
        for composed in composed_forms(&entry_display_name, &entry_display_name) {
            assert_ne!(
                comparable(&entry_description),
                comparable(&composed),
                "case {workload:?}: description must be the text published for the entry, \
                 not {composed:?}, got {entry_description:?}"
            );
        }

        for pattern_summary in patterns_of(&harness, &workload).await {
            let pattern = text(&workload, &pattern_summary, "deploymentPatternName");
            let case = format!("{workload}/{pattern}");
            let display_name = text(&case, &pattern_summary, "displayName");
            let description = text(&case, &pattern_summary, "description");
            for composed in composed_forms(&display_name, &entry_display_name) {
                assert_ne!(
                    comparable(&description),
                    comparable(&composed),
                    "case {case:?}: description must be the text published for the \
                     pattern, not {composed:?}, got {description:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_catalogue_reports_the_owner_it_publishes_per_entry_and_none_where_it_publishes_none() {
    let harness = Harness::new();
    let mut carried = Vec::new();
    let mut omitted = Vec::new();
    for summary in listed_entries(&harness).await {
        let workload = text("listWorkloads", &summary, "workloadName");
        match summary.get("workloadOwnerDisplayName") {
            None | Some(Value::Null) => omitted.push(workload),
            Some(Value::String(owner)) => {
                assert!(
                    !owner.trim().is_empty(),
                    "case {workload:?}: an entry that carries an owner must carry the name \
                     published for it, got {owner:?}"
                );
                carried.push(workload);
            }
            other => panic!(
                "case {workload:?}: workloadOwnerDisplayName must be reported as text, got \
                 {other:?}"
            ),
        }
    }
    // The member is published PER ENTRY, so the catalogue carries it for the entries it
    // publishes an owner for and leaves it out for the ones it does not — rather than
    // standing in one name for the whole catalogue.
    assert!(
        !carried.is_empty() && !omitted.is_empty(),
        "the catalogue publishes an owner per entry: expected entries both with and \
         without one, got carried {carried:?} and omitted {omitted:?}"
    );
}

#[tokio::test]
async fn every_published_entry_serves_its_patterns_and_a_deployment_of_each() {
    let harness = Harness::new();
    for workload in catalogue(&harness).await {
        for summary in patterns_of(&harness, &workload).await {
            let pattern = text(&workload, &summary, "deploymentPatternName");
            let case = format!("{workload}/{pattern}");

            // The pattern a client took out of the listing reads back as the same
            // record, with the schema a deployment of it is judged against.
            let read = harness
                .ok(
                    &case,
                    PATTERN_PATH,
                    json!({"workloadName": workload, "deploymentPatternName": pattern}),
                )
                .await;
            let data = read["workloadDeploymentPattern"].clone();
            for member in ["displayName", "description", "status"] {
                assert_eq!(
                    data[member], summary[member],
                    "case {case:?}: the pattern read's {member} must be the listing's, got \
                     {} vs {}",
                    data[member], summary[member]
                );
            }

            // And a published row backs a real deployment flow rather than a listing
            // alone: a create against it is accepted and reads back under the workload
            // and pattern it named.
            let id = create(&harness, &case, &workload, &pattern, &case).await;
            let deployment = harness
                .ok(&case, DEPLOYMENT_PATH, json!({"deploymentId": id}))
                .await;
            let record = deployment["deployment"].clone();
            for (member, named) in [
                ("workloadName", workload.as_str()),
                ("patternName", pattern.as_str()),
            ] {
                assert_eq!(
                    record[member].as_str(),
                    Some(named),
                    "case {case:?}: the deployment must read back under {member} {named:?}, \
                     got {}",
                    record[member]
                );
            }
        }
    }
}

#[tokio::test]
async fn a_name_the_catalogue_publishes_nothing_under_is_refused_with_the_fixed_message() {
    let harness = Harness::new();
    let published = catalogue(&harness).await;

    // The rows are names that LOOK like published ones, spanning the forms `WorkloadName`
    // admits (len 1..100, `^[A-Za-z][a-zA-Z0-9-_]*$`): every published name with a
    // character added, the same name in another case, a spelled-out form of an
    // abbreviated entry, and a plainly unknown name.
    let mut unpublished: Vec<(String, String)> = vec![
        ("plain unknown".to_string(), "NotAPublishedWorkload".to_string()),
        ("a spelled-out form of an abbreviated entry".to_string(),
         "RemoteDesktopGateway".to_string()),
        ("a published name lower-cased".to_string(), "rdgw".to_string()),
        ("minimum length 1".to_string(), "Q".to_string()),
    ];
    for name in &published {
        unpublished.push((
            format!("one character past the published name {name}"),
            format!("{name}x"),
        ));
    }
    for (label, absent) in unpublished {
        assert!(
            !published.contains(&absent),
            "case {label:?}: {absent:?} must not be a published entry for this row to \
             assert the refusal"
        );
        let body = harness
            .refused(
                &format!("unpublished workload ({label})"),
                PATTERNS_PATH,
                json!({"workloadName": &absent}),
                NOT_FOUND,
                NOT_FOUND_CODE,
            )
            .await;
        // One fixed message per kind of resource looked up, carrying nothing the caller
        // sent: the refusal says the workload is not there, and does not disclose through
        // its wording which names the catalogue holds.
        let message = body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message, WORKLOAD_NOT_FOUND_MESSAGE,
            "case {label:?}: expected the workload-lookup message {WORKLOAD_NOT_FOUND_MESSAGE:?}, \
             got {message:?}"
        );
        assert!(
            !message.contains(&absent),
            "case {label:?}: the refusal must not echo the requested name, got {message:?}"
        );
    }
}
