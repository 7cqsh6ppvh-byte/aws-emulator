// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests pinning that `ListWorkflowBuildVersions` is a REPORT of this
//! service's own store, recomputed per call: a create adds exactly the build version it minted
//! to every reference that admits it, and a delete takes exactly that build out of every
//! reference that reached it.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handlers — so what is asserted is what a
//! signed AWS SDK request observes. The harness (the mounted emulator, the signed call, the
//! create and the one-page read) is the one the sibling suite
//! [`crate::workflow_build_version_listing`] owns; what is added here is the walk over several
//! pages and the mutations between listings.
//!
//! The rule under test: for any reference, one listing reports exactly the build versions the
//! store holds for the calling Region that the reference admits — read as every versioned
//! reference of this service is, with `x` nodes standing for every value of that node ("The
//! version segments can contain wildcards (x) to match multiple versions of the workflow. If
//! you don't specify an ARN, the response lists build versions for all of the workflows in
//! your account" — the `workflowVersionArn` member's own documentation,
//! `smithy_query(query="operation",operation="ListWorkflowBuildVersions")`) — and the same set
//! however many pages it is walked in.
//!
//! The rows span what the rule generalises over: the form of the reference (an exact version,
//! a patch wildcard, a minor wildcard, every version, another stage, another name, no
//! reference at all), how many build versions one name+version pair holds, the page size the
//! walk uses, and which build versions the store still holds — every reference is re-asserted
//! after each create and after each delete, including the delete of the newest build of a
//! pair, of a middle build of that same pair, of the only build of a version and of the only
//! build of a stage.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::workflow_build_version_listing::{
    call, emulator, given_workflow, listed, version_arn, REGION,
};

/// One build version this suite staged: the ARN the create answered, and the stage, name and
/// version the store holds it under.
#[derive(Clone, Debug)]
struct Staged {
    arn: String,
    stage: &'static str,
    name: &'static str,
    version: &'static str,
}

/// `CreateWorkflow` for one build version of `stage`/`name`/`version`, answering the record the
/// store now holds. `step` is what makes each build of one name+version pair a configuration of
/// its own, so a repeat of the pair is a new build rather than a create collision.
async fn given_tracked_workflow(
    router: &MultiServiceRouter,
    stage: &'static str,
    name: &'static str,
    version: &'static str,
    step: &str,
) -> Staged {
    let token = format!("tracked-{stage}-{version}-{step}");
    let arn = given_workflow(router, name, stage, version, step, &token).await;
    assert!(
        !arn.is_empty(),
        "setup: expected the create of {stage} {name:?} {version:?} ({step}) to mint an ARN"
    );
    Staged {
        arn,
        stage,
        name,
        version,
    }
}

/// `DeleteWorkflow` for one staged build version.
async fn delete_workflow(router: &MultiServiceRouter, staged: &Staged) {
    let (status, deleted) = call(
        router,
        "DELETE",
        &format!("/DeleteWorkflow?workflowBuildVersionArn={}", staged.arn),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the delete of {:?} to be accepted, got {status} with {deleted}",
        staged.arn
    );
}

/// Every build version one reference reaches, walked through as many pages as `page_size`
/// takes, with the ARNs in the order the pages carried them.
///
/// The walk ends on the page that answers no token; a page count it cannot exceed stands in for
/// a listing that never stops answering one.
async fn walk_pages(
    router: &MultiServiceRouter,
    case: &str,
    reference: Option<&str>,
    page_size: Option<u32>,
) -> Vec<String> {
    let mut collected: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..64 {
        let mut body = json!({});
        if let Some(reference) = reference {
            body["workflowVersionArn"] = json!(reference);
        }
        if let Some(page_size) = page_size {
            body["maxResults"] = json!(page_size);
        }
        if let Some(token) = token.as_deref() {
            body["nextToken"] = json!(token);
        }
        let (status, answered, arns, next) = listed(router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for page {page}, got {status} with {answered}"
        );
        if let Some(page_size) = page_size {
            assert!(
                arns.len() <= page_size as usize,
                "case {case:?}: expected page {page} to carry at most {page_size} entries, got \
                 {arns:?}"
            );
        }
        let carried = arns.len();
        collected.extend(arns);
        token = next;
        if token.is_none() {
            return collected;
        }
        assert!(
            carried > 0,
            "case {case:?}: expected a token only while entries remain, got one after an empty \
             page {page}"
        );
    }
    panic!("case {case:?}: the listing never stopped answering a token; walked {collected:?}")
}

/// What one reference selects: the stage, the name and the version pattern it carries.
#[derive(Clone, Copy, Debug)]
struct Selects {
    stage: &'static str,
    name: &'static str,
    version: &'static str,
}

/// One reference the assertions below walk: the case it stands for, the value
/// `workflowVersionArn` carries (`None` for the request that names no reference), and what it
/// selects (`None` for that same request, which reaches every workflow of the Region).
struct Reference {
    case: &'static str,
    arn: Option<String>,
    selects: Option<Selects>,
}

/// Whether the version `pattern` a reference carries admits the `assigned` version of a stored
/// build, read as this service reads every versioned reference: node by node, with `x` standing
/// for every value of that node.
fn version_admits(pattern: &str, assigned: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('.').collect();
    let assigned: Vec<&str> = assigned.split('.').collect();
    if pattern.len() != 3 || assigned.len() != 3 {
        return false;
    }
    pattern
        .iter()
        .zip(&assigned)
        .all(|(node, value)| *node == "x" || node == value)
}

/// The build versions of `held` the reference `selects` reaches, in the one order this store
/// holds its build versions in: ascending build version ARN. Every name+version pair staged
/// here holds at most three builds, so byte order over those ARNs and the order the builds were
/// created in are the same order.
fn expected_build_versions(held: &[Staged], selects: Option<Selects>) -> Vec<String> {
    let mut reached: Vec<String> = held
        .iter()
        .filter(|staged| match selects {
            None => true,
            Some(selects) => {
                staged.stage.eq_ignore_ascii_case(selects.stage)
                    && staged.name == selects.name
                    && version_admits(selects.version, staged.version)
            }
        })
        .map(|staged| staged.arn.clone())
        .collect();
    reached.sort();
    reached
}

/// One reference of the stage, name and version `selects` names, and what it selects.
fn reference(case: &'static str, selects: Selects) -> Reference {
    Reference {
        case,
        arn: Some(version_arn(
            REGION,
            selects.stage,
            selects.name,
            selects.version,
        )),
        selects: Some(selects),
    }
}

/// The references every assertion below walks. The wildcard forms are the ones the member's
/// pattern admits — `(?:[0-9]+|x)\.(?:[0-9]+|x)\.(?:[0-9]+|x)` from
/// `smithy_query(query="operation",operation="ListWorkflowBuildVersions")` — plus the request
/// that names no reference at all.
fn references() -> Vec<Reference> {
    vec![
        reference(
            "an exact version of one name",
            Selects {
                stage: "build",
                name: "tracking-alpha",
                version: "1.0.0",
            },
        ),
        reference(
            "a patch wildcard",
            Selects {
                stage: "build",
                name: "tracking-alpha",
                version: "1.0.x",
            },
        ),
        reference(
            "a minor wildcard",
            Selects {
                stage: "build",
                name: "tracking-alpha",
                version: "1.x.x",
            },
        ),
        reference(
            "every version of one name",
            Selects {
                stage: "build",
                name: "tracking-alpha",
                version: "x.x.x",
            },
        ),
        reference(
            "the TEST stage of that same name",
            Selects {
                stage: "test",
                name: "tracking-alpha",
                version: "x.x.x",
            },
        ),
        reference(
            "another name",
            Selects {
                stage: "build",
                name: "tracking-beta",
                version: "x.x.x",
            },
        ),
        Reference {
            case: "no reference at all",
            arn: None,
            selects: None,
        },
    ]
}

/// Which build version of one stage+name+version pair a delete row takes out.
#[derive(Clone, Copy, Debug)]
enum Pick {
    /// The newest build the pair holds.
    Newest,
    /// The build at this position among the ones the pair still holds, oldest first.
    Nth(usize),
}

/// Walk every reference, in one page and in pages of one and of two, and assert each reports
/// exactly the build versions `held` says the store holds for it.
async fn assert_listings_report(router: &MultiServiceRouter, moment: &str, held: &[Staged]) {
    for row in references() {
        let wanted = expected_build_versions(held, row.selects);
        // The same set, however many pages it is walked in: one page large enough for the whole
        // listing, and pages of one and of two entries.
        for page_size in [None, Some(1), Some(2)] {
            let case = format!("{moment}: {}, pages of {page_size:?}", row.case);
            let walked = walk_pages(router, &case, row.arn.as_deref(), page_size).await;
            assert_eq!(
                walked, wanted,
                "case {case:?}: expected the build versions {wanted:?}, got {walked:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_listing_reports_the_build_versions_the_store_holds_at_each_moment() {
    let router = emulator();

    // Staged one create at a time: after each one, every reference must report exactly what the
    // store now holds, so the entry a create adds is reached by every reference that admits it
    // and by no other.
    let mut held: Vec<Staged> = Vec::new();
    for (stage, name, version, step) in [
        ("BUILD", "tracking-alpha", "1.0.0", "first"),
        ("BUILD", "tracking-alpha", "1.0.0", "second"),
        ("BUILD", "tracking-alpha", "1.0.0", "third"),
        ("BUILD", "tracking-alpha", "1.1.0", "fourth"),
        ("BUILD", "tracking-alpha", "2.0.0", "fifth"),
        ("TEST", "tracking-alpha", "1.0.0", "sixth"),
        ("BUILD", "tracking-beta", "1.0.0", "seventh"),
    ] {
        held.push(given_tracked_workflow(&router, stage, name, version, step).await);
    }
    assert_listings_report(&router, "every build version created", &held).await;

    // Then deleted one at a time.
    // (case, the pair the delete names, which of that pair's builds it takes out)
    for (case, stage, name, version, pick) in [
        (
            "the newest build of a pair that holds three",
            "BUILD",
            "tracking-alpha",
            "1.0.0",
            Pick::Newest,
        ),
        (
            "a middle build of that same pair",
            "BUILD",
            "tracking-alpha",
            "1.0.0",
            Pick::Nth(1),
        ),
        (
            "the only build of one version",
            "BUILD",
            "tracking-alpha",
            "1.1.0",
            Pick::Nth(0),
        ),
        (
            "the only build of the TEST stage",
            "TEST",
            "tracking-alpha",
            "1.0.0",
            Pick::Nth(0),
        ),
    ] {
        let of_the_pair: Vec<Staged> = held
            .iter()
            .filter(|staged| {
                staged.stage == stage && staged.name == name && staged.version == version
            })
            .cloned()
            .collect();
        let removed = match pick {
            Pick::Newest => of_the_pair.last().cloned(),
            Pick::Nth(index) => of_the_pair.get(index).cloned(),
        }
        .unwrap_or_else(|| panic!("case {case:?}: expected a staged build version to delete"));
        delete_workflow(&router, &removed).await;
        held.retain(|staged| staged.arn != removed.arn);
        assert_listings_report(&router, case, &held).await;
    }
}

#[tokio::test]
async fn a_version_whose_builds_are_all_deleted_reports_none_until_one_is_created_again() {
    let router = emulator();

    let first = given_tracked_workflow(&router, "BUILD", "tracking-gamma", "3.1.4", "first").await;
    let second =
        given_tracked_workflow(&router, "BUILD", "tracking-gamma", "3.1.4", "second").await;
    let selects = Selects {
        stage: "build",
        name: "tracking-gamma",
        version: "3.1.4",
    };
    let reference = version_arn(REGION, selects.stage, selects.name, selects.version);

    let walked = walk_pages(&router, "both builds held", Some(&reference), None).await;
    let wanted = expected_build_versions(&[first.clone(), second.clone()], Some(selects));
    assert_eq!(
        walked, wanted,
        "case \"both builds held\": expected {wanted:?}, got {walked:?}"
    );

    for staged in [&first, &second] {
        delete_workflow(&router, staged).await;
    }

    // Nothing is held for the version any more, so the listing reports no entry and answers no
    // token for it — and the response still carries the modelled list member.
    let (status, answered) = call(
        &router,
        "POST",
        "/ListWorkflowBuildVersions",
        Some(&json!({ "workflowVersionArn": reference })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"every build deleted\": expected HTTP 200, got {status} with {answered}"
    );
    let entries = answered
        .get("workflowSummaryList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            panic!("case \"every build deleted\": expected a list member, got {answered}")
        });
    assert!(
        entries.is_empty(),
        "case \"every build deleted\": expected no entry, got {entries:?}"
    );
    let token = answered.get("nextToken").and_then(Value::as_str);
    assert_eq!(
        token, None,
        "case \"every build deleted\": expected no token, got {token:?}"
    );

    // A create after the deletes is reported by the same reference, under whichever build
    // version the store assigned it.
    let third = given_tracked_workflow(&router, "BUILD", "tracking-gamma", "3.1.4", "third").await;
    let walked = walk_pages(&router, "created again", Some(&reference), Some(1)).await;
    assert_eq!(
        walked,
        vec![third.arn.clone()],
        "case \"created again\": expected only {:?}, got {walked:?}",
        third.arn
    );
}
