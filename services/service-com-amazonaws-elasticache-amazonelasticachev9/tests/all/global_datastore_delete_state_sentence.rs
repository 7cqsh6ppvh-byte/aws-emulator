// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCE `DeleteGlobalReplicationGroup` states when
//! the Global datastore's status cannot take the delete.
//!
//! The rule under test: the refusal a Global datastore's state gate answers on a
//! DELETE is worded for the action it refused — `Cannot delete a global
//! replication group in <status> state` — whose single variable part is the
//! status the datastore is in at that instant, with no identifier in it, no list
//! of the statuses the delete needs and no trailing stop. It is not the sentence
//! the other changes to a datastore share, because the statuses a client waits
//! out differ per operation and a client keying its retry on the transitional
//! status has to be able to tell a transitional refusal from a permanent one.
//!
//! The rows span the status the datastore is held in, whether the request asks
//! for the primary to be retained, and the id the datastore was minted under —
//! so a sentence that echoed the datastore or listed the statuses the delete
//! needs fails every row. The settled statuses are asserted too, both ways: a
//! datastore the gate admits is deleted rather than refused, so the sentence
//! reports a rule rather than a refusal this suite made unconditional.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts. A row that needs a non-terminal status HOLDS the record
//! there — the same store the handlers read — so what it asserts never depends
//! on how fast the host runs.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{
    assert_refusal, hold_pending_changes, params, poll_until, settle_pending_changes, Emulator,
    Reply, HELD_OUT_OF_REACH, REGION,
};

/// AWS's wire code for `InvalidGlobalReplicationGroupStateFault`
/// (`awsQueryError` code `InvalidGlobalReplicationGroupState`, HTTP 400), as the
/// model binds it.
const STATE_FAULT: &str = "InvalidGlobalReplicationGroupState";

/// AWS's sentence for a delete refused on the datastore's status, written out
/// here rather than read off the service, so a change to the wording this
/// service answers with fails these tests.
fn delete_state_sentence(status: &str) -> String {
    format!("Cannot delete a global replication group in {status} state")
}

/// Create one replication group in `region` and let the clock settle it at
/// `available`: the state a datastore's primary has to be in.
async fn settled_group(emulator: &Emulator, case: &str, region: &str, id: &str, extra: &[(&str, &str)]) {
    let mut pairs = params(&[
        ("ReplicationGroupId", id),
        ("ReplicationGroupDescription", "a global datastore member"),
        ("Engine", state::DEFAULT_ENGINE),
        ("CacheNodeType", "cache.m7g.large"),
    ]);
    pairs.extend(params(extra));
    let created = emulator
        .call_in(region, "CreateReplicationGroup", &pairs)
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the group a row needs must be creatable, got {} {}",
        created.status, created.body
    );
    poll_until(
        emulator,
        region,
        case,
        &format!("the replication group {id} settling at available"),
        "DescribeReplicationGroups",
        &params(&[("ReplicationGroupId", id)]),
        |reply| reply.text("Status") == Some(state::STATUS_AVAILABLE),
    )
    .await;
}

/// Mint one Global datastore around a settled primary of its own and answer the
/// id it is stored under, with the datastore settled at `primary-only`.
async fn settled_datastore(emulator: &Emulator, case: &str, suffix: &str, primary: &str) -> String {
    settled_group(emulator, case, REGION, primary, &[]).await;
    let created = emulator
        .call(
            "CreateGlobalReplicationGroup",
            &params(&[
                ("GlobalReplicationGroupIdSuffix", suffix),
                ("PrimaryReplicationGroupId", primary),
            ]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the datastore a row needs must be creatable, got {} {}",
        created.status, created.body
    );
    let id = created
        .text("GlobalReplicationGroupId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the stored id"))
        .to_string();
    poll_until(
        emulator,
        REGION,
        case,
        &format!("the Global datastore {id} settling at primary-only"),
        "DescribeGlobalReplicationGroups",
        &params(&[("GlobalReplicationGroupId", id.as_str())]),
        |reply| reply.text("Status") == Some(state::STATUS_PRIMARY_ONLY),
    )
    .await;
    id
}

/// Hold the stored Global datastore `id` in `status`, with whatever the clock
/// owes it due far beyond any run of this suite.
fn hold_datastore_status(emulator: &Emulator, id: &str, status: &str) {
    emulator.with_state(|store| {
        let datastore = store
            .global_replication_groups
            .get_mut(&id.to_ascii_lowercase())
            .unwrap_or_else(|| panic!("the Global datastore {id} a row created must be stored"));
        datastore.status = status.to_string();
        datastore.pending_status = Some(state::PendingTransition {
            due: ::std::time::SystemTime::now() + HELD_OUT_OF_REACH,
            status: state::STATUS_AVAILABLE.to_string(),
        });
    });
}

/// `DeleteGlobalReplicationGroup` for one datastore, retaining its primary or
/// not as the row asks.
async fn delete_datastore(emulator: &Emulator, id: &str, retain_primary: bool) -> Reply {
    emulator
        .call(
            "DeleteGlobalReplicationGroup",
            &params(&[
                ("GlobalReplicationGroupId", id),
                (
                    "RetainPrimaryReplicationGroup",
                    if retain_primary { "true" } else { "false" },
                ),
            ]),
        )
        .await
}

/// `DescribeGlobalReplicationGroups` for one datastore, with its members.
async fn describe_datastore(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .call(
            "DescribeGlobalReplicationGroups",
            &params(&[
                ("GlobalReplicationGroupId", id),
                ("ShowMemberInfo", "true"),
            ]),
        )
        .await
}

#[tokio::test]
async fn a_delete_refused_on_the_datastores_status_states_the_deletes_own_sentence() {
    // The axis: the status the datastore is held in — each non-terminal one it
    // reports, `GlobalReplicationGroup$Status` being "creating | modifying |
    // available | primary-only | deleting"
    // (`smithy_query(query="doc",shape="GlobalReplicationGroup",member="Status")`)
    // — whether the request retains the primary, and the suffix the datastore
    // was minted under, so a sentence carrying the id differs per row.
    type Row = (&'static str, &'static str, &'static str, bool);
    let rows: &[Row] = &[
        (
            "still creating, retaining the primary",
            state::STATUS_CREATING,
            "deletegate",
            true,
        ),
        (
            "modifying while a change of its own is worked through",
            state::STATUS_MODIFYING,
            "secondarysettling",
            false,
        ),
        (
            "modifying, retaining the primary",
            state::STATUS_MODIFYING,
            "stillassociating",
            true,
        ),
        (
            "already on its way out",
            state::STATUS_DELETING,
            "goingaway",
            false,
        ),
    ];

    for (index, (case, status, suffix, retain_primary)) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let primary = format!("delete-gate-primary-{index}");
        let datastore = settled_datastore(&emulator, case, suffix, &primary).await;
        hold_datastore_status(&emulator, &datastore, status);

        let refused = delete_datastore(&emulator, &datastore, *retain_primary).await;
        // THE RULE: the delete's own sentence, with the status the datastore is
        // in as its one variable part.
        assert_refusal(case, &refused, 400, STATE_FAULT, &delete_state_sentence(status));
        let message = refused.error_message();
        assert!(
            !message.contains(datastore.as_str()),
            "case {case:?}: the sentence names no identifier, got {message:?}"
        );
        assert!(
            !message.ends_with('.'),
            "case {case:?}: the sentence carries no trailing stop, got {message:?}"
        );
        assert!(
            !message.contains(state::STATUS_PRIMARY_ONLY),
            "case {case:?}: the sentence states no list of the statuses the delete needs, got \
             {message:?}"
        );

        // The datastore is left where it was: a refused delete removes nothing.
        let described = describe_datastore(&emulator, &datastore).await;
        assert_eq!(
            (described.status, described.text("GlobalReplicationGroup/Status")),
            (200, Some(*status)),
            "case {case:?}: the refused delete must leave the datastore as it was, got {} {}",
            described.status,
            described.body
        );
        assert_eq!(
            described.all("Members/GlobalReplicationGroupMember/ReplicationGroupId"),
            vec![primary.as_str()],
            "case {case:?}: the refused delete must leave the members as they were, got {}",
            described.body
        );
    }
}

#[tokio::test]
async fn a_datastore_whose_secondary_is_still_associating_states_the_transitional_status() {
    // The instance the rule was read off: a secondary joins the datastore, so
    // the service is working that association through and the datastore reports
    // the transitional status — a delete asked for then is refused with THAT
    // status in the sentence, and the datastore keeps both members.
    let case = "a secondary still associating";
    let emulator = Emulator::new();
    let datastore = settled_datastore(&emulator, case, "associating", "assoc-primary").await;
    settled_group(
        &emulator,
        case,
        "us-west-2",
        "assoc-secondary",
        &[("GlobalReplicationGroupId", datastore.as_str())],
    )
    .await;
    // The association leaves the datastore `modifying` until the clock settles
    // it; holding what the clock owes out of reach is what keeps this row off
    // the host's speed.
    hold_pending_changes(&emulator);

    let refused = delete_datastore(&emulator, &datastore, true).await;
    assert_refusal(
        case,
        &refused,
        400,
        STATE_FAULT,
        &delete_state_sentence(state::STATUS_MODIFYING),
    );
    let described = describe_datastore(&emulator, &datastore).await;
    assert_eq!(
        described.all("Members/GlobalReplicationGroupMember/ReplicationGroupId"),
        vec!["assoc-primary", "assoc-secondary"],
        "case {case:?}: the refused delete must leave both members, got {}",
        described.body
    );

    // And the refusal really was transitional: once the association has settled
    // and the secondary has been taken out again, the same delete is served and
    // the datastore stops resolving — so the sentence above states a status a
    // client waits out rather than a permanent refusal.
    settle_pending_changes(&emulator);
    let disassociated = emulator
        .call(
            "DisassociateGlobalReplicationGroup",
            &params(&[
                ("GlobalReplicationGroupId", datastore.as_str()),
                ("ReplicationGroupId", "assoc-secondary"),
                ("ReplicationGroupRegion", "us-west-2"),
            ]),
        )
        .await;
    assert_eq!(
        disassociated.status, 200,
        "case {case:?}: the secondary must be removable, got {} {}",
        disassociated.status, disassociated.body
    );
    poll_until(
        &emulator,
        REGION,
        case,
        &format!("the Global datastore {datastore} settling at primary-only"),
        "DescribeGlobalReplicationGroups",
        &params(&[("GlobalReplicationGroupId", datastore.as_str())]),
        |reply| reply.text("Status") == Some(state::STATUS_PRIMARY_ONLY),
    )
    .await;

    let deleted = delete_datastore(&emulator, &datastore, true).await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: a settled datastore with only its primary must be deletable, got {} {}",
        deleted.status, deleted.body
    );
    let gone = describe_datastore(&emulator, &datastore).await;
    assert_eq!(
        (gone.status, gone.error_code()),
        (404, "GlobalReplicationGroupNotFoundFault"),
        "case {case:?}: a deleted datastore must stop resolving, got {} {}",
        gone.status,
        gone.body
    );
}

#[tokio::test]
async fn a_datastore_in_a_status_the_delete_admits_is_deleted_rather_than_refused() {
    // The other side of the gate: each status
    // `crate::state::GLOBAL_ACTIONABLE_STATUSES` admits is served, so the
    // sentence above reports the gate's rule rather than a refusal this suite
    // made unconditional. Each row holds the datastore in one of those two
    // statuses, so the delete meets the gate in a settled status whichever one
    // the datastore reached by itself.
    type Row = (&'static str, &'static str, &'static str);
    let rows: &[Row] = &[
        ("settled with only its primary", state::STATUS_PRIMARY_ONLY, "admitsprimary"),
        ("settled after a secondary has gone", state::STATUS_AVAILABLE, "admitsavailable"),
    ];

    for (index, (case, status, suffix)) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let primary = format!("admitted-primary-{index}");
        let datastore = settled_datastore(&emulator, case, suffix, &primary).await;
        hold_datastore_status(&emulator, &datastore, status);

        let deleted = delete_datastore(&emulator, &datastore, true).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: a datastore in {status} must be deletable, got {} {}",
            deleted.status, deleted.body
        );
        // The primary the request retained is still there, standing on its own.
        let described = emulator
            .call(
                "DescribeReplicationGroups",
                &params(&[("ReplicationGroupId", primary.as_str())]),
            )
            .await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: the retained primary must survive the delete, got {} {}",
            described.status, described.body
        );
    }
}
