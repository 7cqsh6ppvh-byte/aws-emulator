// SPDX-License-Identifier: CC0-1.0

//! `DeleteGroup`: removing a group object of a Managed Microsoft AD directory, end to end
//! over HTTP.
//!
//! Every case goes through the router — `POST <route>?DirectoryId=<id>` with a JSON body —
//! reusing the validation suite's harness (`crate::validation_envelope::<item>`), and reads
//! the directory back through `DescribeGroup`, `ListGroups`, `ListGroupMembers` and
//! `ListGroupsForMember`. Nothing reaches into the object store.
//!
//! The rules under test, each asserted over the set it generalises across:
//!
//! * a delete takes the group AND every membership that group was part of: the group is gone
//!   from `DescribeGroup` and `ListGroups`, no member of it still reports it among its
//!   groups, and a group that held it as a member no longer lists it — over a table of
//!   groups differing in how many members they hold (none, one, several), in whether a group
//!   object is one of those members, and in the spelling the delete names them in;
//! * what a delete leaves ALONE: every other group, every member object (a membership is not
//!   its member) and the memberships of the groups it did not name;
//! * a name the directory holds no group under is refused with the modelled
//!   `ResourceNotFoundException` (HTTP 404) stating the sentence this API states for a group
//!   it does not hold, and creates nothing — over a name nothing created, a USER's name, a
//!   group deleted twice and a directory nothing was written to;
//! * `ClientToken` is this operation's `@idempotencyToken`: the same token with the same
//!   parameters answers as the call it repeats rather than as the 404 a second delete would
//!   be, and with different ones is a `ConflictException`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::validation_envelope::{call, emulator, Answer, DIRECTORY, OTHER_DIRECTORY};

const CREATE_USER: &str = "/Users/CreateUser";
const CREATE_GROUP: &str = "/Groups/CreateGroup";
const DESCRIBE_GROUP: &str = "/Groups/DescribeGroup";
const DELETE_GROUP: &str = "/Groups/DeleteGroup";
const LIST_GROUPS: &str = "/Groups/ListGroups";
const ADD_GROUP_MEMBER: &str = "/GroupMemberships/AddGroupMember";
const LIST_GROUP_MEMBERS: &str = "/GroupMemberships/ListGroupMembers";
const LIST_GROUPS_FOR_MEMBER: &str = "/GroupMemberships/ListGroupsForMember";

/// The modelled error codes these cases expect
/// (`smithy_query(query="operation",operation="DeleteGroup")` — `ResourceNotFoundException`
/// @httpError 404, `ConflictException` @httpError 409).
const NOT_FOUND: &str = "ResourceNotFoundException";
const CONFLICT: &str = "ConflictException";

/// The group Active Directory creates with a domain and makes every user account's primary
/// group, which is therefore a group every created user is reported in.
const PRIMARY_USER_GROUP: &str = "Domain Users";

/// The sentence this API states for a group object the directory does not hold: fixed text
/// around the `DirectoryId` the request named, which is its only variable part.
fn group_absent(directory: &str) -> String {
    format!("Group not found in directory {directory}.")
}

/// Assert a call was served.
fn served(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the call to be served, got {} with {:?}",
        answer.status, answer.body
    );
}

/// Assert a refusal's status, error code and whole `Message`.
fn refused_with(case: &str, answer: &Answer, status: u16, code: &str, message: &str) {
    assert_eq!(
        answer.status, status,
        "case {case:?}: expected HTTP {status}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        code,
        "case {case:?}: expected {code}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.message(),
        Some(message),
        "case {case:?}: expected the sentence {message:?}, got {:?}",
        answer.body
    );
}

/// The `SAMAccountName`s one list member of an answer reports.
fn names(answer: &Answer, member: &str, case: &str) -> Vec<String> {
    answer.body[member]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} list, got {:?}", answer.body))
        .iter()
        .map(|entry| {
            entry["SAMAccountName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The groups the directory holds, by name.
async fn group_names(router: &MultiServiceRouter, directory: &str, case: &str) -> Vec<String> {
    let listed = call(router, LIST_GROUPS, directory, &json!({"MaxResults": 250})).await;
    served(case, &listed);
    names(&listed, "Groups", case)
}

/// The members of `group`, by name.
async fn members_of(
    router: &MultiServiceRouter,
    directory: &str,
    group: &str,
    case: &str,
) -> Vec<String> {
    let listed = call(
        router,
        LIST_GROUP_MEMBERS,
        directory,
        &json!({ "SAMAccountName": group, "MaxResults": 250 }),
    )
    .await;
    served(case, &listed);
    names(&listed, "Members", case)
}

/// The groups `member` is in, by name.
async fn groups_of(
    router: &MultiServiceRouter,
    directory: &str,
    member: &str,
    case: &str,
) -> Vec<String> {
    let listed = call(
        router,
        LIST_GROUPS_FOR_MEMBER,
        directory,
        &json!({ "SAMAccountName": member, "MaxResults": 250 }),
    )
    .await;
    served(case, &listed);
    names(&listed, "Groups", case)
}

/// One row of the delete table: the group it deletes, the members that group holds, whether
/// another group holds IT as a member, and the spelling the delete names it in.
struct Row {
    case: &'static str,
    group: &'static str,
    members: &'static [&'static str],
    held_by: Option<&'static str>,
    delete_as: fn(&str) -> String,
}

/// The table: how many memberships a delete has to take with the group, and from which side.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a group holding no member",
            group: "empty.crew",
            members: &[],
            held_by: None,
            delete_as: str::to_string,
        },
        Row {
            case: "a group holding one member",
            group: "one.crew",
            members: &["alder"],
            held_by: None,
            delete_as: str::to_string,
        },
        Row {
            case: "a group holding several members",
            group: "many.crew",
            members: &["birch", "cedar", "dogwood"],
            held_by: None,
            delete_as: str::to_string,
        },
        Row {
            case: "a group that is itself a member of another group",
            group: "nested.crew",
            members: &["elm"],
            held_by: Some("holder.crew"),
            delete_as: str::to_string,
        },
        Row {
            case: "a delete naming the group in upper case",
            group: "upper.crew",
            members: &["fir"],
            held_by: None,
            delete_as: |group| group.to_uppercase(),
        },
    ]
}

/// RULE: a delete takes the group and every membership it was part of, and leaves every
/// other object and membership of the directory exactly as it stands.
#[tokio::test]
async fn a_delete_takes_the_group_and_every_membership_it_was_part_of() {
    let router = emulator();

    for row in rows() {
        let case = row.case;
        served(
            case,
            &call(
                &router,
                CREATE_GROUP,
                DIRECTORY,
                &json!({ "SAMAccountName": row.group }),
            )
            .await,
        );
        for member in row.members {
            served(
                case,
                &call(
                    &router,
                    CREATE_USER,
                    DIRECTORY,
                    &json!({ "SAMAccountName": member }),
                )
                .await,
            );
            served(
                case,
                &call(
                    &router,
                    ADD_GROUP_MEMBER,
                    DIRECTORY,
                    &json!({ "GroupName": row.group, "MemberName": member }),
                )
                .await,
            );
        }
        if let Some(holder) = row.held_by {
            served(
                case,
                &call(
                    &router,
                    CREATE_GROUP,
                    DIRECTORY,
                    &json!({ "SAMAccountName": holder }),
                )
                .await,
            );
            served(
                case,
                &call(
                    &router,
                    ADD_GROUP_MEMBER,
                    DIRECTORY,
                    &json!({ "GroupName": holder, "MemberName": row.group }),
                )
                .await,
            );
        }

        // What the directory holds before the delete, so what the delete changed is what the
        // comparison below shows.
        let before = group_names(&router, DIRECTORY, case).await;
        assert!(
            before.iter().any(|held| held == row.group),
            "case {case:?}: the created group must be listed before the delete, got {before:?}"
        );

        served(
            case,
            &call(
                &router,
                DELETE_GROUP,
                DIRECTORY,
                &json!({ "SAMAccountName": (row.delete_as)(row.group) }),
            )
            .await,
        );

        // The group itself is gone from both the read and the listing.
        let described = call(
            &router,
            DESCRIBE_GROUP,
            DIRECTORY,
            &json!({ "SAMAccountName": row.group }),
        )
        .await;
        refused_with(case, &described, 404, NOT_FOUND, &group_absent(DIRECTORY));
        let after = group_names(&router, DIRECTORY, case).await;
        assert!(
            !after.iter().any(|held| held == row.group),
            "case {case:?}: the deleted group must not be listed, got {after:?}"
        );
        let expected_after: Vec<String> = before
            .iter()
            .filter(|held| held.as_str() != row.group)
            .cloned()
            .collect();
        assert_eq!(
            after, expected_after,
            "case {case:?}: a delete must take only the group it named, got {after:?}"
        );

        // Every member it held is still an object of the directory, and no longer reports
        // the group among its own — while the group the create put it in is untouched.
        for member in row.members {
            let groups = groups_of(&router, DIRECTORY, member, case).await;
            assert!(
                !groups.iter().any(|held| held == row.group),
                "case {case:?}: {member:?} must not report the deleted group, got {groups:?}"
            );
            assert!(
                groups.iter().any(|held| held == PRIMARY_USER_GROUP),
                "case {case:?}: {member:?} must keep the memberships the delete did not \
                 touch, got {groups:?}"
            );
        }

        // And a group that held it as a member no longer lists it.
        if let Some(holder) = row.held_by {
            let members = members_of(&router, DIRECTORY, holder, case).await;
            assert!(
                members.is_empty(),
                "case {case:?}: the holding group must lose the deleted group, got {members:?}"
            );
        }

        // Reading the deleted group's members is the same refusal the describe is.
        let listed = call(
            &router,
            LIST_GROUP_MEMBERS,
            DIRECTORY,
            &json!({ "SAMAccountName": row.group }),
        )
        .await;
        refused_with(case, &listed, 404, NOT_FOUND, &group_absent(DIRECTORY));
    }
}

/// RULE: a name the directory holds no group under is refused with the modelled
/// `ResourceNotFoundException`, and the refusal changes nothing.
#[tokio::test]
async fn a_name_the_directory_holds_no_group_under_is_refused() {
    let router = emulator();

    served(
        "the user the rows name",
        &call(
            &router,
            CREATE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": "jdoe" }),
        )
        .await,
    );
    served(
        "the group that is deleted twice",
        &call(
            &router,
            CREATE_GROUP,
            DIRECTORY,
            &json!({ "SAMAccountName": "gone.crew" }),
        )
        .await,
    );
    served(
        "the group that is deleted twice",
        &call(
            &router,
            DELETE_GROUP,
            DIRECTORY,
            &json!({ "SAMAccountName": "gone.crew" }),
        )
        .await,
    );

    // (what makes the row different, the directory it is addressed to, the name it names)
    let rows: [(&str, &str, &str); 4] = [
        ("a name nothing ever created", DIRECTORY, "never.created"),
        ("a group already deleted", DIRECTORY, "gone.crew"),
        // A user of that name is not a group object, and `DeleteGroup`'s subject is a group.
        ("a name only a user answers to", DIRECTORY, "jdoe"),
        (
            "a directory nothing has ever written to",
            OTHER_DIRECTORY,
            "never.created",
        ),
    ];

    for (case, directory, name) in rows {
        let refused = call(
            &router,
            DELETE_GROUP,
            directory,
            &json!({ "SAMAccountName": name }),
        )
        .await;
        refused_with(case, &refused, 404, NOT_FOUND, &group_absent(directory));
        assert!(
            !refused.message().unwrap_or_default().contains(name),
            "case {case:?}: the name the request sent is the caller's own and must not be \
             quoted, got {:?}",
            refused.body
        );
    }

    // The refusals took nothing: the user is still there, in the group its create put it in,
    // and the directory's own groups are still listed.
    let groups = groups_of(&router, DIRECTORY, "jdoe", "the user after the refusals").await;
    assert!(
        groups.iter().any(|held| held == PRIMARY_USER_GROUP),
        "a refused delete must leave the user's memberships standing, got {groups:?}"
    );
    let held = group_names(&router, DIRECTORY, "the groups after the refusals").await;
    assert!(
        held.iter().any(|group| group == PRIMARY_USER_GROUP),
        "a refused delete must leave the directory's groups standing, got {held:?}"
    );
}

/// RULE: `ClientToken` makes a repeat of the SAME delete answer as the call it repeats —
/// which is what it answered, not the 404 a second delete would be — and a DIFFERENT delete
/// under the same token a `ConflictException`.
#[tokio::test]
async fn a_client_token_makes_a_repeated_delete_answer_as_the_call_it_repeats() {
    let router = emulator();
    for group in ["token.crew", "token.crew.two"] {
        served(
            group,
            &call(
                &router,
                CREATE_GROUP,
                DIRECTORY,
                &json!({ "SAMAccountName": group }),
            )
            .await,
        );
    }

    let token = "delete-group-token";
    let first = call(
        &router,
        DELETE_GROUP,
        DIRECTORY,
        &json!({ "SAMAccountName": "token.crew", "ClientToken": token }),
    )
    .await;
    served("the first delete", &first);
    let replayed = call(
        &router,
        DELETE_GROUP,
        DIRECTORY,
        &json!({ "SAMAccountName": "token.crew", "ClientToken": token }),
    )
    .await;
    served("the same delete replayed", &replayed);
    assert_eq!(
        replayed.body,
        json!({}),
        "a replay must answer as the call it repeats, got {:?}",
        replayed.body
    );

    let conflicted = call(
        &router,
        DELETE_GROUP,
        DIRECTORY,
        &json!({ "SAMAccountName": "token.crew.two", "ClientToken": token }),
    )
    .await;
    assert_eq!(
        conflicted.status, 409,
        "a spent token on a different group must be refused, got {} with {:?}",
        conflicted.status, conflicted.body
    );
    assert_eq!(
        conflicted.error_code(),
        CONFLICT,
        "expected {CONFLICT}, got {:?}",
        conflicted.body
    );
    // The refused delete did not happen: the second group is still there.
    let described: Value = call(
        &router,
        DESCRIBE_GROUP,
        DIRECTORY,
        &json!({ "SAMAccountName": "token.crew.two" }),
    )
    .await
    .body;
    assert_eq!(
        described["SAMAccountName"],
        json!("token.crew.two"),
        "a delete refused under a spent token must leave the group standing, got {described}"
    );
}
