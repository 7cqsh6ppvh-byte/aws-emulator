// SPDX-License-Identifier: CC0-1.0

//! A group's membership is a SET, and every membership answer is read off the set as it
//! stands AT THE CALL — end to end over HTTP.
//!
//! The rules under test, each asserted over the inputs they generalise across rather than
//! over one recorded call:
//!
//! * RULE 1 — an add is refused with the modelled `ConflictException` exactly WHILE the group
//!   holds the member it names (in any spelling of that member's stored name), and the very
//!   same add is served again once the member has left: the refusal is a reading of the
//!   current set, never a latch on the pair that was once refused. A membership names an
//!   OBJECT, so however the add spelled the member's case-insensitive name, the group lists
//!   it under the name that object is stored with.
//! * RULE 2 — a removal is refused with the modelled `ResourceNotFoundException` exactly
//!   WHILE the group does not hold the member it names, whatever else that group holds, and
//!   the refusal takes nothing out of the set.
//! * RULE 3 — a `ClientToken` names the CALL it first served, not the effect that call had:
//!   a replay carrying the same request data answers as that call did and re-runs nothing,
//!   even when the set it wrote has since been changed back by another call, so a late replay
//!   neither re-adds nor re-removes.
//!
//! Neighbours, so no rule is pinned twice: `membership_refusal_wording` owns the WORDING of
//! the three refusals and the conflict a token spent on a different call answers with,
//! `membership_removal` owns which names a single removal resolves, and `group_lifecycle`
//! owns what a group reports about itself. What is this suite's own is that the conflict and
//! the not-found refusal are functions of the set at the instant of the call, and that an
//! idempotency replay stays an answer rather than becoming a second effect.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::validation_envelope::{call, emulator, Answer, DIRECTORY};

/// The routes this suite drives.
const CREATE_USER: &str = "/Users/CreateUser";
const CREATE_GROUP: &str = "/Groups/CreateGroup";
const ADD_GROUP_MEMBER: &str = "/GroupMemberships/AddGroupMember";
const REMOVE_GROUP_MEMBER: &str = "/GroupMemberships/RemoveGroupMember";
const LIST_GROUP_MEMBERS: &str = "/GroupMemberships/ListGroupMembers";
const LIST_GROUPS_FOR_MEMBER: &str = "/GroupMemberships/ListGroupsForMember";

/// The group Active Directory creates with a domain and makes every user account's primary
/// group, so a user object is reported in it besides the groups it was added to (a group
/// object is not).
const PRIMARY_USER_GROUP: &str = "Domain Users";

/// The modelled error codes these cases expect
/// (`smithy_query(query="operation",operation="AddGroupMember")` — `ConflictException`
/// @httpError 409, `ResourceNotFoundException` @httpError 404).
const CONFLICT: &str = "ConflictException";
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence a duplicate membership is refused in: fixed text around the `DirectoryId`
/// the request named, which is its only variable part.
fn duplicate_membership(directory: &str) -> String {
    format!("Member already exists in directory {directory} group.")
}

/// The sentence an operation whose subject is a membership states for a subject the directory
/// does not hold: the member, the group and the membership are the three things that can be
/// missing, and the refusal names all three rather than saying which.
fn membership_absent(directory: &str) -> String {
    format!("Member, group, or membership does not exist in directory {directory}.")
}

/// The sentence a `ClientToken` already spent on a DIFFERENT call is refused in, which quotes
/// nothing of the request: what the caller has to change is the token it sent.
const TOKEN_REUSED: &str = "Client token was used in a previous request to this API with \
                            different request data. Please use a different client token \
                            value.";

/// Assert a call was served.
fn served(answer: &Answer, case: &str) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the call to be served, got {} with {:?}",
        answer.status, answer.body
    );
}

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

/// Create the user object `name` holds.
async fn create_user(router: &MultiServiceRouter, name: &str, case: &str) {
    served(
        &call(
            router,
            CREATE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": name }),
        )
        .await,
        &format!("{case}: CreateUser({name:?})"),
    );
}

/// Create the group object `name` holds.
async fn create_group(router: &MultiServiceRouter, name: &str, case: &str) {
    served(
        &call(
            router,
            CREATE_GROUP,
            DIRECTORY,
            &json!({ "SAMAccountName": name }),
        )
        .await,
        &format!("{case}: CreateGroup({name:?})"),
    );
}

/// `AddGroupMember(group, member)`, with whatever the row's body carries.
async fn add_member(router: &MultiServiceRouter, group: &str, member: &str) -> Answer {
    call(
        router,
        ADD_GROUP_MEMBER,
        DIRECTORY,
        &json!({ "GroupName": group, "MemberName": member }),
    )
    .await
}

/// `RemoveGroupMember(group, member)`.
async fn remove_member(router: &MultiServiceRouter, group: &str, member: &str) -> Answer {
    call(
        router,
        REMOVE_GROUP_MEMBER,
        DIRECTORY,
        &json!({ "GroupName": group, "MemberName": member }),
    )
    .await
}

/// The `SAMAccountName`s `ListGroupMembers` reports for `group`, sorted, so a case states the
/// SET the group holds rather than the order one page happened to report it in.
async fn members_of(router: &MultiServiceRouter, group: &str, case: &str) -> Vec<String> {
    let answer = call(
        router,
        LIST_GROUP_MEMBERS,
        DIRECTORY,
        &json!({ "SAMAccountName": group }),
    )
    .await;
    served(&answer, &format!("{case}: ListGroupMembers({group:?})"));
    let mut names: Vec<String> = answer.body["Members"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a Members list, got {:?}",
                answer.body
            )
        })
        .iter()
        .map(|member| {
            member["SAMAccountName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// The group names `ListGroupsForMember` reports for `member`, sorted — the other side of the
/// same relation, so a case can assert both sides agree.
async fn groups_of(router: &MultiServiceRouter, member: &str, case: &str) -> Vec<String> {
    let answer = call(
        router,
        LIST_GROUPS_FOR_MEMBER,
        DIRECTORY,
        &json!({ "SAMAccountName": member }),
    )
    .await;
    served(&answer, &format!("{case}: ListGroupsForMember({member:?})"));
    let mut names: Vec<String> = answer.body["Groups"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a Groups list, got {:?}",
                answer.body
            )
        })
        .iter()
        .map(|group| {
            group["SAMAccountName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// What a member of a group IS: an account object or another group object. A membership can
/// name either, so every case of RULE 1 is driven for both.
#[derive(Clone, Copy, Debug)]
enum MemberKind {
    /// A user object, created with `CreateUser`.
    User,
    /// A group object, created with `CreateGroup` and then nested in another group.
    Group,
}

/// One RULE 1 row: the group under test, the member the add names, what that member is, the
/// spellings of its stored name a repeat may be written in, and the other members the group
/// holds while the row runs.
struct DuplicateRow {
    case: &'static str,
    group: &'static str,
    member: &'static str,
    kind: MemberKind,
    /// Spellings of `member` that name the same object: an Active Directory account name is
    /// matched case insensitively, so each is the same membership as the stored one.
    spellings: &'static [&'static str],
    /// Members the group holds besides `member`, so the row spans a set of more than one.
    others: &'static [&'static str],
}

/// RULE 1: an add is refused with `ConflictException` while the group holds the member, in
/// every spelling of that member's name — and the SAME add is served once the member has
/// left, because the refusal reads the set as it stands and keeps no record of the pair it
/// refused.
#[tokio::test]
async fn a_duplicate_add_is_refused_while_the_member_is_held_and_served_once_it_is_not() {
    let router = emulator();

    let rows: [DuplicateRow; 4] = [
        DuplicateRow {
            case: "a user member of a group holding only it",
            group: "orchard.alpha",
            member: "alder",
            kind: MemberKind::User,
            spellings: &["alder", "ALDER", "AlDeR"],
            others: &[],
        },
        DuplicateRow {
            case: "a user member of a group holding two more",
            group: "orchard.beta",
            member: "birch",
            kind: MemberKind::User,
            spellings: &["birch", "BIRCH"],
            others: &["cedar", "damson"],
        },
        DuplicateRow {
            case: "a nested group member",
            group: "orchard.gamma",
            member: "orchard.saplings",
            kind: MemberKind::Group,
            spellings: &["orchard.saplings", "ORCHARD.SAPLINGS"],
            others: &[],
        },
        DuplicateRow {
            case: "a member whose name is one character long",
            group: "orchard.delta",
            member: "e",
            kind: MemberKind::User,
            spellings: &["e", "E"],
            others: &["fig"],
        },
    ];

    for row in rows {
        let case = row.case;
        create_group(&router, row.group, case).await;
        match row.kind {
            MemberKind::User => create_user(&router, row.member, case).await,
            MemberKind::Group => create_group(&router, row.member, case).await,
        }
        for other in row.others {
            create_user(&router, other, case).await;
            served(
                &add_member(&router, row.group, other).await,
                &format!("{case}: seeding {other:?}"),
            );
        }

        // The membership the row is about, and the set it leaves.
        served(
            &add_member(&router, row.group, row.member).await,
            &format!("{case}: the first add"),
        );
        let mut held: Vec<String> = row
            .others
            .iter()
            .map(|name| (*name).to_string())
            .chain([row.member.to_string()])
            .collect();
        held.sort();
        assert_eq!(
            members_of(&router, row.group, case).await,
            held,
            "case {case:?}: the first add must leave exactly the members the group was given"
        );

        // WHILE it is held, every spelling of it is the conflict — and none of them changes
        // the set.
        for spelling in row.spellings {
            let repeat = add_member(&router, row.group, spelling).await;
            refused_with(
                &repeat,
                409,
                CONFLICT,
                &duplicate_membership(DIRECTORY),
                &format!("{case}: added again as {spelling:?}"),
            );
            assert_eq!(
                members_of(&router, row.group, case).await,
                held,
                "case {case:?}: the add refused as {spelling:?} must have changed nothing"
            );
        }

        // Once it is NOT held, the add that was refused is served: the conflict was a reading
        // of the set, not a latch on the pair.
        let farewell = row.spellings.last().copied().unwrap_or(row.member);
        served(
            &remove_member(&router, row.group, farewell).await,
            &format!("{case}: the removal, named as {farewell:?}"),
        );
        let mut without: Vec<String> = row.others.iter().map(|name| (*name).to_string()).collect();
        without.sort();
        assert_eq!(
            members_of(&router, row.group, case).await,
            without,
            "case {case:?}: the removal must leave only the other members"
        );
        for spelling in row.spellings {
            served(
                &add_member(&router, row.group, spelling).await,
                &format!("{case}: re-added as {spelling:?} after leaving"),
            );
            assert_eq!(
                members_of(&router, row.group, case).await,
                held,
                "case {case:?}: the re-add as {spelling:?} must restore exactly one membership, \
                 listed under the name the member object is stored with"
            );
            // Held again, so the next spelling starts from the same state the row began in.
            served(
                &remove_member(&router, row.group, spelling).await,
                &format!("{case}: removed again after the re-add as {spelling:?}"),
            );
        }
    }
}

/// One RULE 2 row: the group a removal names, the member it names, and what the group holds
/// while it is named.
struct AbsentRow {
    case: &'static str,
    group: &'static str,
    /// A name the group does not hold: an object of the directory that is in no group of this
    /// suite, or a name the directory holds no object of at all.
    member: &'static str,
    others: &'static [&'static str],
}

/// RULE 2: a removal is refused with `ResourceNotFoundException` while the group does not hold
/// the member it names — whatever else that group holds — and takes nothing out of the set.
#[tokio::test]
async fn removing_a_member_the_group_does_not_hold_is_refused_and_removes_nothing() {
    let router = emulator();

    // The objects the rows below name: the ones a group holds, and one the directory holds
    // that no group of this suite does.
    for name in ["hazel", "ilex", "juniper", "outsider"] {
        create_user(&router, name, "the objects the rows name").await;
    }

    let rows: [AbsentRow; 4] = [
        AbsentRow {
            case: "an empty group",
            group: "grove.empty",
            member: "outsider",
            others: &[],
        },
        AbsentRow {
            case: "a group holding one other member",
            group: "grove.one",
            member: "outsider",
            others: &["hazel"],
        },
        AbsentRow {
            case: "a group holding two other members",
            group: "grove.two",
            member: "outsider",
            others: &["ilex", "juniper"],
        },
        AbsentRow {
            case: "a name the directory holds no object of",
            group: "grove.three",
            member: "never.created",
            others: &["hazel"],
        },
    ];

    for row in rows {
        let case = row.case;
        create_group(&router, row.group, case).await;
        for other in row.others {
            served(
                &add_member(&router, row.group, other).await,
                &format!("{case}: seeding {other:?}"),
            );
        }
        let mut held: Vec<String> = row.others.iter().map(|name| (*name).to_string()).collect();
        held.sort();

        let refusal = remove_member(&router, row.group, row.member).await;
        refused_with(
            &refusal,
            404,
            NOT_FOUND,
            &membership_absent(DIRECTORY),
            &format!("{case}: removing {:?}", row.member),
        );
        assert_eq!(
            members_of(&router, row.group, case).await,
            held,
            "case {case:?}: the refused removal must have taken nothing out of the group"
        );
    }

    // The member the refusals named joined no group through them — it is in nothing but the
    // primary group every account is in — and the groups that refused them still answer for
    // the members they do hold.
    assert_eq!(
        groups_of(&router, "outsider", "the refused removals").await,
        vec![PRIMARY_USER_GROUP.to_string()],
        "expected the member the removals named to be in no group but the primary one"
    );
    assert_eq!(
        groups_of(&router, "hazel", "the refused removals").await,
        vec![
            PRIMARY_USER_GROUP.to_string(),
            "grove.one".to_string(),
            "grove.three".to_string()
        ],
        "expected a member the refusals left alone to still report both its groups"
    );
}

/// One RULE 3 row: a membership call carrying a `ClientToken`, the call that CHANGES ITS
/// EFFECT BACK, and the set the late replay must leave.
struct ReplayRow {
    case: &'static str,
    /// The route the token is spent on.
    route: &'static str,
    /// The request data the token is spent with, and replayed with.
    body: fn(&str) -> Value,
    /// The set the group holds right after the token's own call.
    after_first: &'static [&'static str],
    /// The set the group holds after the undo, which the LATE replay must not change.
    after_undo: &'static [&'static str],
    /// The same route with a DIFFERENT `MemberName`, which the spent token must not serve.
    different: fn(&str) -> Value,
}

/// The group the replay rows are about, and the two accounts they move in and out of it.
const REPLAY_GROUP: &str = "thicket";
const REPLAY_MEMBER: &str = "maple";
const REPLAY_OTHER: &str = "nutmeg";

/// RULE 3: a `ClientToken` names the call it first served, so a replay carrying the same
/// request data answers as that call did and re-runs nothing — including a replay issued after
/// the set that call wrote has been changed back, which neither re-adds nor re-removes. The
/// same token with DIFFERENT request data stays the conflict, and that refusal changes nothing
/// either.
#[tokio::test]
async fn a_replayed_client_token_answers_without_re_running_its_effect() {
    let router = emulator();

    let rows: [ReplayRow; 2] = [
        ReplayRow {
            case: "an add replayed after its member left again",
            route: ADD_GROUP_MEMBER,
            body: |token| {
                json!({
                    "GroupName": REPLAY_GROUP,
                    "MemberName": REPLAY_MEMBER,
                    "ClientToken": token,
                })
            },
            after_first: &[REPLAY_MEMBER],
            after_undo: &[],
            different: |token| {
                json!({
                    "GroupName": REPLAY_GROUP,
                    "MemberName": REPLAY_OTHER,
                    "ClientToken": token,
                })
            },
        },
        ReplayRow {
            case: "a removal replayed after its member joined again",
            route: REMOVE_GROUP_MEMBER,
            body: |token| {
                json!({
                    "GroupName": REPLAY_GROUP,
                    "MemberName": REPLAY_MEMBER,
                    "ClientToken": token,
                })
            },
            after_first: &[],
            after_undo: &[REPLAY_MEMBER],
            different: |token| {
                json!({
                    "GroupName": REPLAY_GROUP,
                    "MemberName": REPLAY_OTHER,
                    "ClientToken": token,
                })
            },
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        // A group and the two accounts of this row's own, so one row's ledger entry and one
        // row's set cannot decide another's.
        let group = format!("{REPLAY_GROUP}.{index}");
        let member = format!("{REPLAY_MEMBER}.{index}");
        let other = format!("{REPLAY_OTHER}.{index}");
        create_group(&router, &group, case).await;
        create_user(&router, &member, case).await;
        create_user(&router, &other, case).await;
        // `MemberName` is this row's own account; the row's bodies are written against the
        // shared names, so they are retargeted onto them here.
        let rewrite = |body: Value| -> Value {
            let mut body = body;
            body["GroupName"] = Value::String(group.clone());
            if body["MemberName"] == Value::String(REPLAY_MEMBER.to_string()) {
                body["MemberName"] = Value::String(member.clone());
            } else {
                body["MemberName"] = Value::String(other.clone());
            }
            body
        };
        // A removal row needs the membership its token takes out; an add row starts from the
        // empty group. Neither row's group ever holds `other`, so the DIFFERENT-data call the
        // spent token is refused for is one the ledger has to answer before the membership is
        // even looked up.
        if row.route == REMOVE_GROUP_MEMBER {
            served(
                &add_member(&router, &group, &member).await,
                &format!("{case}: the membership the row starts from"),
            );
        }

        let token = format!("token-for-row-{index}");
        let expected_first = expected_set(row.after_first, &member, &other);
        let expected_undone = expected_set(row.after_undo, &member, &other);

        // The call the token is spent on, and the set it leaves.
        let first = call(&router, row.route, DIRECTORY, &rewrite((row.body)(&token))).await;
        served(&first, &format!("{case}: the call the token is spent on"));
        assert_eq!(
            members_of(&router, &group, case).await,
            expected_first,
            "case {case:?}: the call the token was spent on must leave the set it writes"
        );

        // Replayed at once with the same request data: the same answer, and the effect is not
        // run twice — the add is not the duplicate conflict, the removal is not the not-found.
        let immediate = call(&router, row.route, DIRECTORY, &rewrite((row.body)(&token))).await;
        served(&immediate, &format!("{case}: replayed at once"));
        assert_eq!(
            immediate.body, first.body,
            "case {case:?}: the replay must answer the body the first call answered"
        );
        assert_eq!(
            members_of(&router, &group, case).await,
            expected_first,
            "case {case:?}: the immediate replay must not change the set"
        );

        // The effect is changed BACK by a call of its own, carrying no token.
        let undo = if row.route == ADD_GROUP_MEMBER {
            remove_member(&router, &group, &member).await
        } else {
            add_member(&router, &group, &member).await
        };
        served(&undo, &format!("{case}: the undo"));
        assert_eq!(
            members_of(&router, &group, case).await,
            expected_undone,
            "case {case:?}: the undo must leave the set it writes"
        );

        // The LATE replay: still the answer the first call gave, and still not a second
        // effect, so it neither re-adds nor re-removes what the undo settled.
        let late = call(&router, row.route, DIRECTORY, &rewrite((row.body)(&token))).await;
        served(&late, &format!("{case}: replayed after the undo"));
        assert_eq!(
            late.body, first.body,
            "case {case:?}: the late replay must answer the body the first call answered"
        );
        assert_eq!(
            members_of(&router, &group, case).await,
            expected_undone,
            "case {case:?}: the late replay must not re-run the effect the undo reversed"
        );

        // The same token with DIFFERENT request data is the conflict, and changes nothing.
        let changed = call(
            &router,
            row.route,
            DIRECTORY,
            &rewrite((row.different)(&token)),
        )
        .await;
        refused_with(
            &changed,
            409,
            CONFLICT,
            TOKEN_REUSED,
            &format!("{case}: the spent token with different request data"),
        );
        assert_eq!(
            members_of(&router, &group, case).await,
            expected_undone,
            "case {case:?}: the refused reuse must change nothing"
        );
    }
}

/// The set a row expects, with the row's own account names substituted for the shared ones and
/// sorted the way [`members_of`] reports.
fn expected_set(names: &[&str], member: &str, other: &str) -> Vec<String> {
    let mut expected: Vec<String> = names
        .iter()
        .map(|name| {
            if *name == REPLAY_MEMBER {
                member.to_string()
            } else {
                other.to_string()
            }
        })
        .collect();
    expected.sort();
    expected
}
