// SPDX-License-Identifier: CC0-1.0

//! How Directory Service Data WORDS the three refusals a group-membership call can be
//! answered with, end to end over HTTP.
//!
//! Every case goes through the router: `POST <route>?DirectoryId=<id>` with a JSON body, the
//! same path a client takes (the harness is the validation suite's, reached as
//! `crate::validation_envelope::<item>`).
//!
//! The rules under test, each asserted over the set it generalises across rather than over
//! one recorded call:
//!
//! * a member a group ALREADY holds is refused with the modelled `ConflictException`
//!   (HTTP 409) stating that the membership already exists in the directory the request
//!   named — over every spelling of the stored name the case-insensitive lookup folds
//!   together, over a user member and a group member, and in two directories;
//! * a member, a group or a membership the directory does NOT hold is refused with the
//!   modelled `ResourceNotFoundException` (HTTP 404) stating the subject the request asked
//!   about — the one sentence that names all three for the two operations whose subject is a
//!   membership, and the class of the ONE object a member or group listing asks about — over
//!   all four group-membership operations and over each of the three subjects that can be
//!   missing;
//! * a `ClientToken` already spent on a DIFFERENT call is refused with `ConflictException`
//!   stating that the token was used before — over every operation of this API that takes
//!   one.
//!
//! No sentence quotes an object name: the `DirectoryId` the request carried is the only
//! variable part of any of them.

use serde_json::{json, Value};

use crate::validation_envelope::{call, emulator, Answer, DIRECTORY, OTHER_DIRECTORY};

/// The routes of the four operations whose subject is a MEMBERSHIP.
const ADD_GROUP_MEMBER: &str = "/GroupMemberships/AddGroupMember";
const REMOVE_GROUP_MEMBER: &str = "/GroupMemberships/RemoveGroupMember";
const LIST_GROUP_MEMBERS: &str = "/GroupMemberships/ListGroupMembers";
const LIST_GROUPS_FOR_MEMBER: &str = "/GroupMemberships/ListGroupsForMember";

/// The routes of the object operations the token cases also drive.
const CREATE_USER: &str = "/Users/CreateUser";
const UPDATE_USER: &str = "/Users/UpdateUser";
const DELETE_USER: &str = "/Users/DeleteUser";
const CREATE_GROUP: &str = "/Groups/CreateGroup";

/// The modelled error codes these cases expect
/// (`smithy_query(query="operation",operation="AddGroupMember")` — `ConflictException`
/// @httpError 409, `ResourceNotFoundException` @httpError 404).
const CONFLICT: &str = "ConflictException";
const NOT_FOUND: &str = "ResourceNotFoundException";

/// A name no case here creates, so the directory holds no object of it.
const ABSENT: &str = "never.created";

/// The sentence a duplicate membership is refused in: fixed text around the `DirectoryId`
/// the request named, which is its only variable part.
fn duplicate_membership(directory: &str) -> String {
    format!("Member already exists in directory {directory} group.")
}

/// The sentence an operation whose subject is a MEMBERSHIP states for a subject the
/// directory does not hold: a membership is a member AND a group, so the request names three
/// things that can be missing and the refusal names all three rather than saying which.
fn membership_absent(directory: &str) -> String {
    format!("Member, group, or membership does not exist in directory {directory}.")
}

/// The sentence a listing that asks about ONE object states instead: the class of that
/// object, and the directory it was asked about in.
fn object_absent(object_class: &str, directory: &str) -> String {
    format!("{object_class} not found in directory {directory}.")
}

/// The sentence a spent `ClientToken` is refused in, which quotes nothing of the request:
/// what the caller has to change is the token it sent.
const TOKEN_REUSED: &str = "Client token was used in a previous request to this API with \
                            different request data. Please use a different client token \
                            value.";

/// Assert a refusal's status, error code and whole `Message`.
fn refused_with(answer: &Answer, status: u16, code: &str, message: &str, case: &str) {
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

/// Assert a call was served.
fn served(answer: &Answer, case: &str) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the call to be served, got {} with {:?}",
        answer.status, answer.body
    );
}

/// The `SAMAccountName`s `ListGroupMembers` reports for `group`, in the order it reported
/// them.
async fn members_of(
    router: &smithy_server_runtime::MultiServiceRouter,
    directory: &str,
    group: &str,
    case: &str,
) -> Vec<String> {
    let answer = call(
        router,
        LIST_GROUP_MEMBERS,
        directory,
        &json!({ "SAMAccountName": group }),
    )
    .await;
    served(&answer, case);
    answer.body["Members"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Members list, got {:?}", answer.body))
        .iter()
        .map(|member| {
            member["SAMAccountName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The spellings of one stored name that all name the same object: an AD account name is
/// case insensitive, so each is the same member as the stored one.
fn spellings(stored: &str) -> Vec<String> {
    vec![
        stored.to_string(),
        stored.to_uppercase(),
        stored.to_lowercase(),
        stored
            .char_indices()
            .map(|(index, character)| {
                if index % 2 == 0 {
                    character.to_ascii_uppercase()
                } else {
                    character.to_ascii_lowercase()
                }
            })
            .collect(),
    ]
}

/// RULE: a member a group already holds cannot be added to it again — the add is refused
/// with the modelled `ConflictException`, stating that the membership already exists in the
/// directory the request named, and the group is left holding exactly the one membership it
/// already had.
#[tokio::test]
async fn a_duplicate_membership_is_refused_as_a_conflict_in_the_directory_it_names() {
    let router = emulator();

    // (what makes the row different, the group the member is added to, the member, the
    // route that creates that member) — a user member and a group member, so the refusal
    // follows the membership rather than what the member IS.
    let rows: [(&str, &str, &str, &str); 2] = [
        ("a user member", "crew.users", "alder", CREATE_USER),
        ("a group member", "crew.groups", "birch.group", CREATE_GROUP),
    ];

    for directory in [DIRECTORY, OTHER_DIRECTORY] {
        for (kind, group, member, member_route) in rows {
            let case = format!("{kind} in {directory}");
            served(
                &call(
                    &router,
                    CREATE_GROUP,
                    directory,
                    &json!({ "SAMAccountName": group }),
                )
                .await,
                &case,
            );
            served(
                &call(
                    &router,
                    member_route,
                    directory,
                    &json!({ "SAMAccountName": member }),
                )
                .await,
                &case,
            );
            served(
                &call(
                    &router,
                    ADD_GROUP_MEMBER,
                    directory,
                    &json!({ "GroupName": group, "MemberName": member }),
                )
                .await,
                &case,
            );

            // Every spelling of the member, and of the GROUP, is the same membership.
            for member_spelling in spellings(member) {
                for group_spelling in spellings(group) {
                    let case =
                        format!("{kind} in {directory} again as {member_spelling:?} of \
                                 {group_spelling:?}");
                    let again = call(
                        &router,
                        ADD_GROUP_MEMBER,
                        directory,
                        &json!({
                            "GroupName": &group_spelling,
                            "MemberName": &member_spelling,
                        }),
                    )
                    .await;
                    refused_with(
                        &again,
                        409,
                        CONFLICT,
                        &duplicate_membership(directory),
                        &case,
                    );
                    // The names the request sent are the caller's own: neither is disclosed.
                    let message = again.message().unwrap_or_default().to_string();
                    for named in [&member_spelling, &group_spelling] {
                        assert!(
                            !message.contains(named.as_str()),
                            "case {case:?}: expected no object name in the sentence, got \
                             {message:?}"
                        );
                    }
                    // A refusal that wrote would leave the member in twice.
                    assert_eq!(
                        members_of(&router, directory, group, &case).await,
                        vec![member.to_string()],
                        "case {case:?}: expected the group to hold the one membership it \
                         already had"
                    );
                }
            }
        }
    }
}

/// One not-found row: the operation a request naming a missing subject goes to, the body it
/// carries, and the sentence that operation states for it.
struct AbsentRow {
    case: &'static str,
    route: &'static str,
    body: fn() -> Value,
    expected: fn(&str) -> String,
}

/// RULE: every group-membership operation answers a subject the directory does not hold —
/// the member, the group, or the membership between a member and a group it DOES hold —
/// with the modelled `ResourceNotFoundException`, naming the subject the request asked
/// about (all three for the two operations whose subject is a membership, the one object's
/// class for a listing that asks about one), the directory the request was addressed to and
/// no object name.
#[tokio::test]
async fn an_absent_membership_subject_is_refused_in_one_sentence_for_all_three() {
    let router = emulator();

    // A group and a user that DO exist, so the membership rows below are about a membership
    // the group does not hold rather than about an object the directory does not hold.
    let group = "orchardcrew";
    let member = "cedar";
    for (route, name) in [(CREATE_GROUP, group), (CREATE_USER, member)] {
        served(
            &call(&router, route, DIRECTORY, &json!({ "SAMAccountName": name })).await,
            "the objects the membership rows are about",
        );
    }

    let rows: [AbsentRow; 7] = [
        AbsentRow {
            case: "an add whose member the directory holds no object for",
            route: ADD_GROUP_MEMBER,
            body: || json!({ "GroupName": "orchardcrew", "MemberName": ABSENT }),
            expected: membership_absent,
        },
        AbsentRow {
            case: "an add whose group the directory holds none of",
            route: ADD_GROUP_MEMBER,
            body: || json!({ "GroupName": ABSENT, "MemberName": "cedar" }),
            expected: membership_absent,
        },
        AbsentRow {
            case: "a removal whose member the directory holds no object for",
            route: REMOVE_GROUP_MEMBER,
            body: || json!({ "GroupName": "orchardcrew", "MemberName": ABSENT }),
            expected: membership_absent,
        },
        AbsentRow {
            case: "a removal whose group the directory holds none of",
            route: REMOVE_GROUP_MEMBER,
            body: || json!({ "GroupName": ABSENT, "MemberName": "cedar" }),
            expected: membership_absent,
        },
        AbsentRow {
            // Both objects exist: what is missing is the MEMBERSHIP between them.
            case: "a removal of a membership the group does not hold",
            route: REMOVE_GROUP_MEMBER,
            body: || json!({ "GroupName": "orchardcrew", "MemberName": "cedar" }),
            expected: membership_absent,
        },
        AbsentRow {
            // A member listing asks about ONE object, the group whose members it lists.
            case: "a member listing of a group the directory holds none of",
            route: LIST_GROUP_MEMBERS,
            body: || json!({ "SAMAccountName": ABSENT }),
            expected: |directory| object_absent("Group", directory),
        },
        AbsentRow {
            // And a group listing asks about ONE object too, the member whose groups it
            // lists.
            case: "a group listing for a member the directory holds no object for",
            route: LIST_GROUPS_FOR_MEMBER,
            body: || json!({ "SAMAccountName": ABSENT }),
            expected: |directory| object_absent("Member object", directory),
        },
    ];

    for row in rows {
        let refused = call(&router, row.route, DIRECTORY, &(row.body)()).await;
        refused_with(
            &refused,
            404,
            NOT_FOUND,
            &(row.expected)(DIRECTORY),
            row.case,
        );
        let message = refused.message().unwrap_or_default().to_string();
        for named in [ABSENT, group, member] {
            assert!(
                !message.contains(named),
                "case {:?}: expected no object name in the sentence, got {message:?}",
                row.case
            );
        }
    }

    // The same sentence names whichever directory the request was addressed to.
    let elsewhere = call(
        &router,
        ADD_GROUP_MEMBER,
        OTHER_DIRECTORY,
        &json!({ "GroupName": group, "MemberName": member }),
    )
    .await;
    refused_with(
        &elsewhere,
        404,
        NOT_FOUND,
        &membership_absent(OTHER_DIRECTORY),
        "the same membership in the other directory",
    );
}

/// One token row: an operation that takes a `ClientToken`, the first call it serves under
/// that token, and the DIFFERENT call that replays it.
struct TokenRow {
    case: &'static str,
    route: &'static str,
    first: fn(&str) -> Value,
    different: fn(&str) -> Value,
}

/// RULE: a `ClientToken` this API already served a call under answers a request that carries
/// DIFFERENT input with the modelled `ConflictException`, in the one sentence this API states
/// for a reused token — for every operation that takes one.
#[tokio::test]
async fn a_client_token_spent_on_a_different_call_is_refused_in_one_sentence() {
    let router = emulator();

    // The objects the update, the delete and the membership rows spend their tokens on.
    for name in ["alder", "birch", "cedar", "dogwood"] {
        served(
            &call(
                &router,
                CREATE_USER,
                DIRECTORY,
                &json!({ "SAMAccountName": name }),
            )
            .await,
            "the objects the token rows are about",
        );
    }
    for group in ["tokencrew", "tokencrew.two"] {
        served(
            &call(
                &router,
                CREATE_GROUP,
                DIRECTORY,
                &json!({ "SAMAccountName": group }),
            )
            .await,
            "the groups the token rows are about",
        );
    }
    for member in ["cedar", "dogwood"] {
        served(
            &call(
                &router,
                ADD_GROUP_MEMBER,
                DIRECTORY,
                &json!({ "GroupName": "tokencrew.two", "MemberName": member }),
            )
            .await,
            "the memberships the removal row is about",
        );
    }

    let rows: [TokenRow; 6] = [
        TokenRow {
            case: "CreateUser",
            route: CREATE_USER,
            first: |token| json!({ "SAMAccountName": "token.user", "ClientToken": token }),
            different: |token| {
                json!({ "SAMAccountName": "token.user.other", "ClientToken": token })
            },
        },
        TokenRow {
            case: "CreateGroup",
            route: CREATE_GROUP,
            first: |token| json!({ "SAMAccountName": "token.group", "ClientToken": token }),
            different: |token| {
                json!({ "SAMAccountName": "token.group.other", "ClientToken": token })
            },
        },
        TokenRow {
            case: "UpdateUser",
            route: UPDATE_USER,
            first: |token| {
                json!({ "SAMAccountName": "alder", "GivenName": "A", "ClientToken": token })
            },
            different: |token| {
                json!({ "SAMAccountName": "alder", "GivenName": "B", "ClientToken": token })
            },
        },
        TokenRow {
            case: "DeleteUser",
            route: DELETE_USER,
            first: |token| json!({ "SAMAccountName": "alder", "ClientToken": token }),
            different: |token| json!({ "SAMAccountName": "birch", "ClientToken": token }),
        },
        TokenRow {
            case: "AddGroupMember",
            route: ADD_GROUP_MEMBER,
            first: |token| {
                json!({
                    "GroupName": "tokencrew",
                    "MemberName": "cedar",
                    "ClientToken": token,
                })
            },
            different: |token| {
                json!({
                    "GroupName": "tokencrew",
                    "MemberName": "dogwood",
                    "ClientToken": token,
                })
            },
        },
        TokenRow {
            case: "RemoveGroupMember",
            route: REMOVE_GROUP_MEMBER,
            first: |token| {
                json!({
                    "GroupName": "tokencrew.two",
                    "MemberName": "cedar",
                    "ClientToken": token,
                })
            },
            different: |token| {
                json!({
                    "GroupName": "tokencrew.two",
                    "MemberName": "dogwood",
                    "ClientToken": token,
                })
            },
        },
    ];

    for row in rows {
        // A token of this row's own, so one row's ledger entry cannot decide another's.
        let token = format!("token-for-{}", row.case);
        served(
            &call(&router, row.route, DIRECTORY, &(row.first)(&token)).await,
            row.case,
        );

        // The SAME token with different input is the conflict; the replay of the SAME input
        // is not, so the row proves the ledger tells them apart.
        let replayed = call(&router, row.route, DIRECTORY, &(row.first)(&token)).await;
        served(&replayed, &format!("{} replayed verbatim", row.case));

        let changed = call(&router, row.route, DIRECTORY, &(row.different)(&token)).await;
        refused_with(
            &changed,
            409,
            CONFLICT,
            TOKEN_REUSED,
            &format!("{} under a spent token", row.case),
        );
    }

    // The call the spent token refused did not happen: the membership it named is not there.
    assert_eq!(
        members_of(&router, DIRECTORY, "tokencrew", "the refused add").await,
        vec!["cedar".to_string()],
        "expected the add refused under a spent token to have stored nothing"
    );
    // The removal its token was first spent on DID take `cedar` out; the refused one named
    // `dogwood`, which is therefore still a member.
    assert_eq!(
        members_of(&router, DIRECTORY, "tokencrew.two", "the refused removal").await,
        vec!["dogwood".to_string()],
        "expected the removal refused under a spent token to have removed nothing"
    );
}
