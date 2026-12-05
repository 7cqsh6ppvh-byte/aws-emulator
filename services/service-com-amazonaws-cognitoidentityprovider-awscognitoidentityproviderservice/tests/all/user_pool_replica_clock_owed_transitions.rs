// SPDX-License-Identifier: CC0-1.0

//! Who owes a secondary replica its transitions: the CLOCK, never a read.
//!
//! RULE under test: `ListUserPoolReplicas` reports a secondary replica's `Status`
//! computed from the STORED replica and the instant of the read, so the status a
//! client sees depends only on when it looks — a client that polls continuously
//! and a client that looks exactly ONCE, after the span, read the same status for
//! the same replica — and no read advances, removes or revives one. A created
//! replica is therefore listed continuously from the create (as `CREATING`, "the
//! replica is being created") until it settles `INACTIVE`, "the replica has been
//! created, but is not accepting requests for end-users"
//! (`smithy_query(query="doc",shape="UserPoolReplicaType",member="Status")`), and
//! stays listed under that status for every later read; a replica a delete has
//! started is listed as `DELETING` and then leaves the listing, whether or not
//! anyone was watching. The pool's own Region is listed throughout as its
//! `ACTIVE` `PRIMARY` replica.
//!
//! What only this suite reaches. The sibling suites (`user_pool_replicas`,
//! `user_pool_replica_end_to_end`, `user_pool_replica_deletion`, and
//! `core/router/tests/all/cognito_user_pool_replica_over_a_multi_region_key` /
//! `..._lifecycle_on_a_started_emulator`) drive each leg by WATCHING one replica
//! through it, so a status that only moved BECAUSE it was read, or an entry that
//! only disappeared because something polled it, would satisfy them. Here each
//! row drives TWO pools: one replica is polled through its span, and a twin
//! replica created just before it is not read at all until a single look taken
//! after the first one has settled. The twin's single look is what pins the
//! transition as owed to the clock rather than to the observation — and it is the
//! read a client whose own poll budget allows it only one look takes.
//!
//! Nothing here sleeps for a span: the only wait is a poll loop over the watched
//! replica's own CONDITION, so no row's outcome depends on how fast the host runs.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use cognito_idp::state::{
    REPLICA_ROLE_PRIMARY, REPLICA_ROLE_SECONDARY, REPLICA_STATUS_ACTIVE, REPLICA_STATUS_CREATING,
    REPLICA_STATUS_DELETING, REPLICA_STATUS_INACTIVE,
};
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

// The wire harness, the listing readers and the clock-owed wait are the shared
// replica harness's (`super::user_pool_replicas`), so this suite keeps no second
// copy of any of them.
use super::user_pool_replicas::{
    expected_entry, listed_entry, listed_status, ok, pool_in_tier, replicas, router, wait_for,
    PRIMARY_REGION,
};

/// How many times a settled replica is re-read, to pin that reading it changes
/// nothing a later caller sees.
const RE_READS: usize = 3;

/// One row: the Region the watched replica lives in, the Region its unwatched
/// twin lives in, the pool plan both pools are created on, the tags the creates
/// submit, and whether an update intervenes before the deletes.
struct Row {
    case: &'static str,
    watched_region: &'static str,
    unwatched_region: &'static str,
    tier: Option<&'static str>,
    tags: Option<Value>,
    /// The statuses an update asks for, in order, after the settle is pinned. A
    /// sequence ends `INACTIVE` because "you can only delete replicas that are
    /// in the INACTIVE status"
    /// (`smithy_query(query="doc",shape="DeleteUserPoolReplica")`).
    updates: &'static [&'static str],
}

/// The table. The rows differ along what the rule generalises over: which Region
/// holds each replica — one sorting after the pool's own Region and one before
/// it, so neither the listing's order nor a Region's name can carry a leg — the
/// feature plan the pools are on, whether the create submits the replica's own
/// tags, and whether a caller-requested status stands between the settle and the
/// delete.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a replica in a Region sorting after the pool's own, on the default plan",
            watched_region: "us-west-2",
            unwatched_region: "us-west-1",
            tier: None,
            tags: None,
            updates: &[],
        },
        Row {
            case: "replicas in Regions sorting before the pool's own, with tags of their own",
            watched_region: "eu-central-1",
            unwatched_region: "ap-southeast-2",
            tier: Some("ESSENTIALS"),
            tags: Some(json!({ "team": "identity" })),
            updates: &[],
        },
        Row {
            case: "a replica driven through ACTIVE and back before it is deleted",
            watched_region: "eu-west-1",
            unwatched_region: "ca-central-1",
            tier: Some("PLUS"),
            tags: Some(json!({})),
            updates: &[REPLICA_STATUS_ACTIVE, REPLICA_STATUS_INACTIVE],
        },
    ]
}

/// Create the secondary replica of `user_pool_id` in `region`, requiring the
/// create to answer the replica it stored in the status a replica being created
/// reports.
async fn create_replica(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    pool_arn: &str,
    region: &str,
    tags: Option<&Value>,
) {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    body.insert("RegionName".to_string(), json!(region));
    if let Some(tags) = tags {
        body.insert("UserPoolTags".to_string(), tags.clone());
    }
    let created = ok(router, "CreateUserPoolReplica", &Value::Object(body)).await;
    assert_eq!(
        created["UserPoolReplica"],
        expected_entry(
            pool_arn,
            region,
            REPLICA_STATUS_CREATING,
            REPLICA_ROLE_SECONDARY
        ),
        "case {case:?}: the create of the replica in {region} must answer the replica it \
         stored, got {created}"
    );
}

/// Start the deletion of the replica of `user_pool_id` in `region`, requiring
/// the delete to answer the replica on its way out.
async fn delete_replica(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    pool_arn: &str,
    region: &str,
) {
    let deleted = ok(
        router,
        "DeleteUserPoolReplica",
        &json!({ "UserPoolId": user_pool_id, "RegionName": region }),
    )
    .await;
    assert_eq!(
        deleted["UserPoolReplica"],
        expected_entry(
            pool_arn,
            region,
            REPLICA_STATUS_DELETING,
            REPLICA_ROLE_SECONDARY
        ),
        "case {case:?}: the delete of the replica in {region} must answer the replica it is \
         removing, got {deleted}"
    );
}

#[tokio::test]
async fn a_replica_settles_and_is_removed_for_a_client_that_never_polled_it() {
    for row in rows() {
        let case = row.case;
        let router = router();
        // Two pools: the replica of one is WATCHED through its span, the replica
        // of the other is not read at all until a single look afterwards. They
        // are separate pools because one listing serves every replica of a pool,
        // so a twin on the same pool would be observed by the watcher's own
        // reads.
        let (unwatched_pool, unwatched_arn) =
            pool_in_tier(&router, "replica-clock-unwatched", row.tier).await;
        let (watched_pool, watched_arn) =
            pool_in_tier(&router, "replica-clock-watched", row.tier).await;

        // The unwatched twin is created FIRST, so the instant the clock owes it
        // is no later than the watched replica's: once the watched one has
        // settled, the twin's transition is due as well.
        create_replica(
            &router,
            case,
            &unwatched_pool,
            &unwatched_arn,
            row.unwatched_region,
            row.tags.as_ref(),
        )
        .await;
        create_replica(
            &router,
            case,
            &watched_pool,
            &watched_arn,
            row.watched_region,
            row.tags.as_ref(),
        )
        .await;

        // The watched replica comes up CREATING and settles INACTIVE, and is
        // listed at every look on the way: a created replica never drops out of
        // the listing.
        let seen = wait_for(
            &router,
            case,
            &watched_pool,
            row.watched_region,
            Some(REPLICA_STATUS_INACTIVE),
        )
        .await;
        assert!(
            seen.iter().all(|status| matches!(
                status.as_deref(),
                Some(REPLICA_STATUS_CREATING | REPLICA_STATUS_INACTIVE)
            )),
            "case {case:?}: a replica coming up is listed as CREATING and then INACTIVE and \
             never missing, saw {seen:?}"
        );

        // ONE look at the twin nothing read: the clock owed it the same move, so
        // it reports the settled status on the first read it is ever given.
        let twin = listed_entry(&router, &unwatched_pool, row.unwatched_region).await;
        assert_eq!(
            twin,
            Some(expected_entry(
                &unwatched_arn,
                row.unwatched_region,
                REPLICA_STATUS_INACTIVE,
                REPLICA_ROLE_SECONDARY
            )),
            "case {case:?}: the replica in {} that nothing polled must report the settled \
             status on its first read, got {twin:?}",
            row.unwatched_region
        );

        // Reading it changes nothing a later caller sees: every re-read answers
        // what the first one did, and the pool's own Region stays its ACTIVE
        // PRIMARY replica throughout. The listing serves every Region exactly
        // once, ascending, so the expectation is built once and compared as is.
        let mut settled_listing = vec![
            expected_entry(
                &unwatched_arn,
                PRIMARY_REGION,
                REPLICA_STATUS_ACTIVE,
                REPLICA_ROLE_PRIMARY,
            ),
            expected_entry(
                &unwatched_arn,
                row.unwatched_region,
                REPLICA_STATUS_INACTIVE,
                REPLICA_ROLE_SECONDARY,
            ),
        ];
        settled_listing
            .sort_by_key(|entry| entry["RegionName"].as_str().unwrap_or_default().to_string());
        for look in 0..RE_READS {
            let listing = replicas(&router, &unwatched_pool).await;
            assert_eq!(
                listing, settled_listing,
                "case {case:?}: re-read {look} of a settled listing must report what the first \
                 read did, got {listing:?}"
            );
        }

        // A status a caller asked for stands on both replicas, and is what the
        // read after it reports: the clock owes no further move once a call has
        // set one.
        for asked in row.updates {
            for (pool, arn, region) in [
                (&unwatched_pool, &unwatched_arn, row.unwatched_region),
                (&watched_pool, &watched_arn, row.watched_region),
            ] {
                let answered = ok(
                    &router,
                    "UpdateUserPoolReplica",
                    &json!({ "UserPoolId": pool, "RegionName": region, "Status": asked }),
                )
                .await;
                assert_eq!(
                    answered["UserPoolReplica"],
                    expected_entry(arn, region, asked, REPLICA_ROLE_SECONDARY),
                    "case {case:?}: the update of the replica in {region} must answer the \
                     status it stored, got {answered}"
                );
                let reported = listed_status(&router, case, pool, region).await;
                assert_eq!(
                    reported.as_deref(),
                    Some(*asked),
                    "case {case:?}: the read after an update of {region} must report the \
                     stored status, got {reported:?}"
                );
            }
        }

        // The twin's deletion is started FIRST, for the same reason its create
        // was: once the watched replica has left the listing, the twin's removal
        // is due too.
        delete_replica(
            &router,
            case,
            &unwatched_pool,
            &unwatched_arn,
            row.unwatched_region,
        )
        .await;
        delete_replica(
            &router,
            case,
            &watched_pool,
            &watched_arn,
            row.watched_region,
        )
        .await;

        // The watched replica is listed as DELETING until the clock takes it
        // away, and then the Region is not listed at all.
        let seen = wait_for(&router, case, &watched_pool, row.watched_region, None).await;
        assert!(
            seen.iter()
                .all(|status| matches!(status.as_deref(), Some(REPLICA_STATUS_DELETING) | None)),
            "case {case:?}: a replica on its way out is listed as DELETING until it is gone, \
             saw {seen:?}"
        );

        // ONE look at the twin: a started deletion finishes on the clock, not on
        // a poll, so the Region is gone from the first read it is given — and
        // what is left is the pool itself, the PRIMARY replica of its own Region.
        let remaining = replicas(&router, &unwatched_pool).await;
        assert_eq!(
            remaining,
            vec![expected_entry(
                &unwatched_arn,
                PRIMARY_REGION,
                REPLICA_STATUS_ACTIVE,
                REPLICA_ROLE_PRIMARY,
            )],
            "case {case:?}: the deleted replica in {} must be gone from the first read after \
             the span, leaving the pool's own Region, got {remaining:?}",
            row.unwatched_region
        );
    }
}
