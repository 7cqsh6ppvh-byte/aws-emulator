// SPDX-License-Identifier: CC0-1.0

//! Removing a subnet group: what a delete takes OUT of the store, and what it leaves
//! behind.
//!
//! The rule every suite below drives is the one a delete follows on this service: it
//! removes exactly the ONE group the name it carries resolves to — lower-cased, because
//! `CreateSubnetGroup$SubnetGroupName` documents that the name "is stored as a lowercase
//! string" — leaves every other stored group exactly as it was, answers a
//! `DeletionMessage` naming the group that went, records the removal as an event of that
//! group, and frees the name so a later create may take it again. Every request addressed
//! to the group afterwards resolves to nothing, so it is answered
//! `SubnetGroupNotFoundFault` — the delete itself included, which is therefore not
//! idempotent.
//!
//! The in-use refusal ("You cannot delete a subnet group if it is associated with any DAX
//! clusters") has its own case beside the cluster surface it depends on, in
//! `dax_cluster_tags_and_nodes`.
//!
//! Subnets are not DAX's resource, so these suites run through the shared harness in
//! `dax_account_network`, which mounts DAX beside Amazon EC2 over one engine and asks the
//! owner of subnets which subnets the account has; every assertion is read back out of
//! the store through a describe rather than from the answering call alone.

use serde_json::{json, Value};
use service_com_amazonaws_dax_amazondaxv3::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::dax_account_network::{
    account_subnet_ids, call, emulator, error_code, error_message, REGION,
};

/// The status this service's `awsJson1_1` wire puts on every modelled client fault.
const CLIENT_FAULT_STATUS: u16 = 400;

/// Create one subnet group over `subnet_ids`, asserting the create was accepted.
async fn create_group(router: &MultiServiceRouter, name: &str, subnet_ids: &[String]) {
    let (status, body) = call(
        router,
        "CreateSubnetGroup",
        json!({ "SubnetGroupName": name, "SubnetIds": subnet_ids }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateSubnetGroup {name:?}: got {status} {body:?}"
    );
}

/// The names of every subnet group the store holds, sorted: a `DescribeSubnetGroups`
/// naming no group reports them all, so this is the store's own answer about what is left
/// rather than a value written out here.
async fn stored_group_names(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = call(router, "DescribeSubnetGroups", json!({})).await;
    assert_eq!(status, 200, "DescribeSubnetGroups: got {status} {body:?}");
    let mut names: Vec<String> = body["SubnetGroups"]
        .as_array()
        .expect("SubnetGroups is a list")
        .iter()
        .map(|group| {
            group["SubnetGroupName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// The `Message`s `DescribeEvents` reports for the subnet group `name`, in order.
async fn subnet_group_events(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "DescribeEvents",
        json!({ "SourceName": name, "SourceType": state::SOURCE_TYPE_SUBNET_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeEvents for {name:?}: got {status} {body:?}"
    );
    body["Events"]
        .as_array()
        .expect("Events is a list")
        .iter()
        .map(|event| event["Message"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Call `operation` addressed to the subnet group `asked`, expecting the refusal an
/// addressed request resolving to nothing is answered with.
async fn refused_as_absent(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
    identity: &str,
) {
    let (status, body) = call(router, operation, request).await;
    assert_eq!(
        status, CLIENT_FAULT_STATUS,
        "case {case:?}: {operation} on a removed group must be refused, got {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "SubnetGroupNotFoundFault",
        "case {case:?}: {operation} expected SubnetGroupNotFoundFault, got {body:?}"
    );
    assert_eq!(
        error_message(&body),
        format!("Subnet Group {identity} does not exist."),
        "case {case:?}: {operation} must word the failure for the group it addressed, \
         got {body:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule: a delete removes exactly the ONE stored subnet group its `SubnetGroupName`
// resolves to — the name lower-cased, whatever form the request wrote it in — leaves every
// other stored group untouched, and answers a `DeletionMessage` naming the group that
// went; afterwards nothing resolves that name, so a read of it, a modification of it and a
// second delete of it are each refused with `SubnetGroupNotFoundFault`.
// Source: `DeleteSubnetGroup` ("Deletes a subnet group"), `DeleteSubnetGroupOutput$Deletion\
// Message` ("A user-specified message for this action") and
// `CreateSubnetGroup$SubnetGroupName` ("This value is stored as a lowercase string").
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_delete_removes_only_the_group_its_name_resolves_to() {
    let router = emulator();
    let subnets = account_subnet_ids(&router, REGION).await;
    assert!(
        subnets.len() >= 2,
        "the account's default VPC must hold subnets to group, got {subnets:?}"
    );

    // A name as long as a subnet group name gets: the store holds the identity whole, so a
    // long name is removed by the same rule a short one is.
    let long_name = "g".repeat(40) + "-group";

    // Rows differ along what the rule generalises over: the FORM of the name (one
    // character, digits and hyphens, mixed case, long), the casing the DELETE writes it in
    // against the casing the CREATE did, and whether another stored group's name starts
    // with this one's — the group removed is the one the whole name resolves to, never a
    // prefix match.
    let rows: [(&str, &str, &str, &str); 6] = [
        ("one character", "a", "a", "a"),
        ("digits and hyphens", "sg-2026-01", "sg-2026-01", "sg-2026-01"),
        (
            "created mixed, deleted in another casing",
            "MixedCase",
            "mIXEDcASE",
            "mixedcase",
        ),
        ("a name another group's name extends", "group", "GROUP", "group"),
        (
            "the longer name that starts with it",
            "group-two",
            "group-two",
            "group-two",
        ),
        ("a long name", &long_name, &long_name, &long_name),
    ];

    // A group no case below deletes: whatever a delete removes, this one survives all of
    // them.
    create_group(&router, "keep-me", &subnets[..1]).await;
    for (_, created_as, _, _) in rows {
        create_group(&router, created_as, &subnets[..2]).await;
    }

    let mut remaining: Vec<String> = stored_group_names(&router).await;
    let mut expected: Vec<String> = rows
        .iter()
        .map(|(_, _, _, stored)| (*stored).to_string())
        .chain(["keep-me".to_string()])
        .collect();
    expected.sort();
    assert_eq!(
        remaining, expected,
        "every created group must be stored before the first delete, got {remaining:?}"
    );

    for (case, _, deleted_as, stored) in rows {
        let (status, deleted) = call(
            &router,
            "DeleteSubnetGroup",
            json!({ "SubnetGroupName": deleted_as }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteSubnetGroup {deleted_as:?} got {status} {deleted:?}"
        );
        let message = deleted["DeletionMessage"].as_str().unwrap_or_default();
        assert!(
            message.contains(stored),
            "case {case:?}: the deletion message must name the group that was removed \
             ({stored:?}), got {message:?}"
        );

        // Only that group went: what the store reports is the set it held, less this one.
        remaining.retain(|name| name != stored);
        let left = stored_group_names(&router).await;
        assert_eq!(
            left, remaining,
            "case {case:?}: a delete must remove only {stored:?}, got {left:?}"
        );

        // Nothing resolves the name any more, on every path addressed to the one group.
        refused_as_absent(
            &router,
            case,
            "DeleteSubnetGroup",
            json!({ "SubnetGroupName": deleted_as }),
            stored,
        )
        .await;
        refused_as_absent(
            &router,
            case,
            "UpdateSubnetGroup",
            json!({ "SubnetGroupName": stored, "Description": "never applied" }),
            stored,
        )
        .await;
        let (status, read) = call(
            &router,
            "DescribeSubnetGroups",
            json!({ "SubnetGroupNames": [deleted_as] }),
        )
        .await;
        assert_eq!(
            status, CLIENT_FAULT_STATUS,
            "case {case:?}: a removed group is gone, got {status} {read:?}"
        );
        assert_eq!(
            error_code(&read),
            "SubnetGroupNotFoundFault",
            "case {case:?}: expected SubnetGroupNotFoundFault, got {read:?}"
        );
        assert_eq!(
            error_message(&read),
            format!("Subnet group {stored} not found."),
            "case {case:?}: a name asked for as one element of a LIST is worded for that \
             path, got {read:?}"
        );
    }

    // A name no create ever took is the same refusal as a name a delete freed.
    refused_as_absent(
        &router,
        "never created",
        "DeleteSubnetGroup",
        json!({ "SubnetGroupName": "never-created" }),
        "never-created",
    )
    .await;
    assert_eq!(
        stored_group_names(&router).await,
        vec!["keep-me".to_string()],
        "the group no case deleted must still be stored"
    );
}

// ---------------------------------------------------------------------------
// Rule: a delete frees the name, so a later create may take it again and the group stored
// under it afterwards is the NEW one — its description and its membership are what that
// create carried, never what the removed group held.
// Source: `DeleteSubnetGroup` ("Deletes a subnet group") against
// `CreateSubnetGroup`'s `SubnetGroupAlreadyExistsFault` ("The specified subnet group
// already exists"), which a freed name can no longer raise.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_deleted_groups_name_is_free_for_a_later_create() {
    let router = emulator();
    let subnets = account_subnet_ids(&router, REGION).await;
    assert!(
        subnets.len() >= 2,
        "the account's default VPC must hold subnets to group, got {subnets:?}"
    );

    // Rows: the name is taken again after each delete, with a DIFFERENT description and a
    // different membership every time, so what reads back can only be the latest create.
    let rounds: [(&str, &str, usize); 3] = [
        ("first", "the original group", 1),
        ("second", "taken again after a delete", 2),
        ("third", "taken a third time", 1),
    ];
    for (round, description, subnet_count) in rounds {
        let members = &subnets[..subnet_count];
        let (status, created) = call(
            &router,
            "CreateSubnetGroup",
            json!({
                "SubnetGroupName": "recycled",
                "Description": description,
                "SubnetIds": members,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {round:?}: a freed name must be creatable, got {status} {created:?}"
        );

        // A second create of the name that IS taken is refused, which is what makes the
        // freeing above a real change of state rather than a create that always succeeds.
        let (status, again) = call(
            &router,
            "CreateSubnetGroup",
            json!({ "SubnetGroupName": "recycled", "SubnetIds": members }),
        )
        .await;
        assert_eq!(
            status, CLIENT_FAULT_STATUS,
            "case {round:?}: a name in use must be refused, got {status} {again:?}"
        );
        assert_eq!(
            error_code(&again),
            "SubnetGroupAlreadyExistsFault",
            "case {round:?}: expected SubnetGroupAlreadyExistsFault, got {again:?}"
        );

        // Round trip: the group stored under the name is the one this round created.
        let (status, read) = call(
            &router,
            "DescribeSubnetGroups",
            json!({ "SubnetGroupNames": ["recycled"] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {round:?}: DescribeSubnetGroups got {status} {read:?}"
        );
        let group = &read["SubnetGroups"][0];
        assert_eq!(
            group["Description"],
            json!(description),
            "case {round:?}: the stored group must be the one this round created, \
             got {group:?}"
        );
        assert_eq!(
            group["Subnets"].as_array().map(Vec::len),
            Some(subnet_count),
            "case {round:?}: the stored membership must be the one this round created, \
             got {group:?}"
        );

        let (status, deleted) = call(
            &router,
            "DeleteSubnetGroup",
            json!({ "SubnetGroupName": "recycled" }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {round:?}: DeleteSubnetGroup got {status} {deleted:?}"
        );
    }
    assert_eq!(
        stored_group_names(&router).await,
        Vec::<String>::new(),
        "every group created above was deleted again"
    );
}

// ---------------------------------------------------------------------------
// Rule: a removal is recorded as an event of the group it removed, so the event log a
// client reads carries it beside that group's create, in the order they happened, and no
// other group's log gains an entry.
// Source: `DescribeEvents` ("Returns events related to DAX clusters and parameter
// groups") and `Event$SourceType`'s `SUBNET_GROUP` source.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_removal_is_recorded_as_an_event_of_the_group_it_removed() {
    let router = emulator();
    let subnets = account_subnet_ids(&router, REGION).await;

    for group in ["removed", "untouched"] {
        create_group(&router, group, &subnets[..1]).await;
        assert_eq!(
            subnet_group_events(&router, group).await,
            vec![state::EVENT_SUBNET_GROUP_CREATED.to_string()],
            "case {group:?}: a create is recorded for the group it created"
        );
    }

    let (status, deleted) = call(
        &router,
        "DeleteSubnetGroup",
        json!({ "SubnetGroupName": "REMOVED" }),
    )
    .await;
    assert_eq!(status, 200, "DeleteSubnetGroup got {status} {deleted:?}");

    assert_eq!(
        subnet_group_events(&router, "removed").await,
        vec![
            state::EVENT_SUBNET_GROUP_CREATED.to_string(),
            state::EVENT_SUBNET_GROUP_DELETED.to_string(),
        ],
        "the removed group's log carries its create and its removal, in order"
    );
    assert_eq!(
        subnet_group_events(&router, "untouched").await,
        vec![state::EVENT_SUBNET_GROUP_CREATED.to_string()],
        "no other group's log gains an entry from a delete"
    );

    // A refused delete records nothing: there was no removal to record.
    let (status, answered) = call(
        &router,
        "DeleteSubnetGroup",
        json!({ "SubnetGroupName": "removed" }),
    )
    .await;
    assert_eq!(
        status, CLIENT_FAULT_STATUS,
        "a second delete must be refused, got {status} {answered:?}"
    );
    assert_eq!(
        subnet_group_events(&router, "removed").await,
        vec![
            state::EVENT_SUBNET_GROUP_CREATED.to_string(),
            state::EVENT_SUBNET_GROUP_DELETED.to_string(),
        ],
        "a refused delete records no event"
    );
}
