// SPDX-License-Identifier: CC0-1.0

//! The ORDER `ListBackupPlanVersions` reports a plan's versions in, driven as
//! real HTTP through the router.
//!
//! The rule under test: a listing of a versioned resource's version metadata
//! reports the versions the resource still holds MOST RECENT FIRST — the
//! version in force (the one a read naming no version answers from, and so the
//! only one carrying no `DeletionDate`: "the date and time a backup plan is
//! deleted", `smithy_query(query="doc",shape="BackupPlansListMember",
//! member="DeletionDate")`) leads the list, and every version an update
//! superseded follows it in descending recency — and the page window and its
//! cursor are computed over that order, so the version in force is also the
//! first member of the first page at any page size. The model states no
//! ordering for `BackupPlanVersionsList`
//! (`smithy_query(query="operation",operation="ListBackupPlanVersions")`); the
//! order above is what AWS reports, and it is what lets a client read member 0
//! to discover the version a later `GetBackupPlan` or `UpdateBackupPlan` acts
//! on.
//!
//! Once the plan's deletion is recorded the version it held current is no
//! longer one the plan holds ("deleting a backup plan deletes the current
//! version of a backup plan. Previous versions, if any, will still exist",
//! `smithy_query(query="doc",shape="DeleteBackupPlan")`), so the listing then
//! leads with the newest version the plan still holds.
//!
//! The rows differ in how many versions the plan holds, in the page size the
//! walk asks for and in whether the plan's deletion has been recorded — what
//! the rule generalises over; the behavioural instance (one update, so one
//! superseded version behind the one in force) is one row.
//!
//! The request harness is the one this service's suites share: `router`,
//! `create_vault` from `vault_and_backup_job.rs` and the four plan bindings,
//! the plan body and the small body readers from `plan_version_listing.rs`, so
//! there is ONE wire path and ONE spelling of each call for the service's
//! suites.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use super::plan_version_listing::{
    create_plan, delete_plan, list_versions, listed, listed_version_ids, plan_body, text,
    update_plan, VAULT,
};
use super::vault_and_backup_job::{call, create_vault, router};

/// How many versions each row's plan holds: one (nothing superseded it), two
/// (the behavioural instance), and longer histories.
const VERSION_COUNTS: &[usize] = &[1, 2, 3, 5];

/// A plan given `versions` bodies in all — one create and then one update per
/// further version — answered with the plan's id and the `VersionId` of every
/// stored version, OLDEST FIRST, in the order they were stored.
async fn given_plan_with_versions(
    router: &MultiServiceRouter,
    case: &str,
    versions: usize,
) -> (String, Vec<String>) {
    let (status, vault) = create_vault(router, VAULT, "{}").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateBackupVault 200, got {status} {vault:?}"
    );
    let name = format!("ordered-plan-{versions}");
    let (status, created) = create_plan(router, &plan_body(&name, 60)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateBackupPlan 200, got {status} {created:?}"
    );
    let plan_id = text(&created, "BackupPlanId");
    let mut stored = vec![text(&created, "VersionId")];
    for update in 1..versions {
        let start_window = 60 + i64::try_from(update).unwrap_or_default() * 60;
        let (status, updated) = update_plan(router, &plan_id, &plan_body(&name, start_window)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected UpdateBackupPlan 200, got {status} {updated:?}"
        );
        stored.push(text(&updated, "VersionId"));
    }
    assert_eq!(
        stored.len(),
        versions,
        "case {case:?}: expected {versions} stored versions, got {stored:?}"
    );
    (plan_id, stored)
}

/// The order the listing reports `stored` in: most recent first.
fn newest_first(stored: &[String]) -> Vec<String> {
    stored.iter().rev().cloned().collect()
}

/// A listing's `CreationDate`s do not increase as the list is walked, which is
/// what "most recent first" means for the instants themselves. (Instants are
/// reported to the millisecond, so two versions stored inside one millisecond
/// carry the same instant; the identifier order asserted beside this is the
/// strict check.)
fn assert_creation_dates_do_not_increase(case: &str, page: &Value) {
    let instants: Vec<f64> = listed(page)
        .iter()
        .map(|version| {
            version
                .get("CreationDate")
                .and_then(Value::as_f64)
                .unwrap_or(f64::NAN)
        })
        .collect();
    for pair in instants.windows(2) {
        assert!(
            pair[0] >= pair[1],
            "case {case:?}: expected the listing's creation instants to not increase, got \
             {instants:?} in {page:?}"
        );
    }
}

/// Every version of a live plan is reported most recent first: the version in
/// force leads and carries no `DeletionDate`, and it is the version a read that
/// names none answers from.
#[tokio::test]
async fn the_listing_leads_with_the_version_in_force() {
    for &versions in VERSION_COUNTS {
        let case = format!("{versions} version(s) held");
        // One router per row: each row's plan is the only plan its account
        // holds, so no row can see another row's versions.
        let router = router();
        let (plan_id, stored) = given_plan_with_versions(&router, &case, versions).await;

        let (status, page) = list_versions(&router, &plan_id, "").await;
        assert_eq!(
            (status, listed_version_ids(&page)),
            (200, newest_first(&stored)),
            "case {case:?}: expected every version most recent first, got {status} {page:?}"
        );
        assert_creation_dates_do_not_increase(&case, &page);

        let members = listed(&page);
        let leading = members.first().expect("a held plan reports its versions");
        assert_eq!(
            leading.get("DeletionDate"),
            None,
            "case {case:?}: the version in force leads the listing and carries no DeletionDate, \
             got {leading:?}"
        );
        for (position, superseded) in members.iter().enumerate().skip(1) {
            assert!(
                superseded.get("DeletionDate").is_some(),
                "case {case:?} / member {position}: every version behind the one in force was \
                 superseded, so it reports a DeletionDate, got {superseded:?}"
            );
        }

        // ...and the leading member is the version a read naming none answers
        // from — what makes member 0 the version a later update acts on.
        let (status, current) = call(&router, "GET", &format!("/backup/plans/{plan_id}"), None).await;
        assert_eq!(
            (status, text(&current, "VersionId")),
            (200, text(leading, "VersionId")),
            "case {case:?}: expected the listing to lead with the plan's current version, got \
             {status} {current:?} against {leading:?}"
        );
    }
}

/// The page window and the cursor are computed over that same order: the first
/// page leads with the version in force at any page size, and walking the
/// cursors visits every version exactly once, most recent first.
#[tokio::test]
async fn every_page_size_leads_its_first_page_with_the_version_in_force() {
    for &versions in VERSION_COUNTS {
        for page_size in [1, 2, 3] {
            let case = format!("{versions} version(s) held, pages of {page_size}");
            let router = router();
            let (plan_id, stored) = given_plan_with_versions(&router, &case, versions).await;
            let expected = newest_first(&stored);

            let (status, first) =
                list_versions(&router, &plan_id, &format!("maxResults={page_size}")).await;
            assert_eq!(
                (status, listed_version_ids(&first).first().cloned()),
                (200, expected.first().cloned()),
                "case {case:?}: expected the first page to lead with the version in force, got \
                 {status} {first:?}"
            );

            let mut seen = listed_version_ids(&first);
            let mut token = first
                .get("NextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            while let Some(cursor) = token {
                let (status, page) = list_versions(
                    &router,
                    &plan_id,
                    &format!("maxResults={page_size}&nextToken={cursor}"),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected ListBackupPlanVersions 200, got {status} {page:?}"
                );
                seen.extend(listed_version_ids(&page));
                token = page
                    .get("NextToken")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            assert_eq!(
                seen, expected,
                "case {case:?}: walking the cursors must visit every version exactly once, most \
                 recent first"
            );
        }
    }
}

/// Once the plan's deletion is recorded, the version it held current is no
/// longer one it holds, so the listing leads with the newest version it still
/// holds — and every member then reports a `DeletionDate`.
#[tokio::test]
async fn a_deleted_plan_leads_with_the_newest_version_it_still_holds() {
    for &versions in VERSION_COUNTS {
        let case = format!("{versions} version(s) held, deletion recorded");
        let router = router();
        let (plan_id, stored) = given_plan_with_versions(&router, &case, versions).await;

        let (status, deleted) = delete_plan(&router, &plan_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteBackupPlan 200, got {status} {deleted:?}"
        );

        let (status, page) = list_versions(&router, &plan_id, "").await;
        let held = &stored[..versions - 1];
        assert_eq!(
            (status, listed_version_ids(&page)),
            (200, newest_first(held)),
            "case {case:?}: expected the versions the updates superseded, most recent first, and \
             not the one the deletion took, got {status} {page:?}"
        );
        assert_creation_dates_do_not_increase(&case, &page);
        for (position, reported) in listed(&page).iter().enumerate() {
            assert!(
                reported.get("DeletionDate").is_some(),
                "case {case:?} / member {position}: the plan holds no version in force, so every \
                 member reports a DeletionDate, got {reported:?}"
            );
        }
    }
}
