// SPDX-License-Identifier: CC0-1.0

//! mgn remote source actions, end to end over HTTP: `CreateRemoteSourceAction`,
//! `ListRemoteSourceActions`, `UpdateRemoteSourceAction`,
//! `DeleteRemoteSourceAction`.
//!
//! The rules under test:
//!
//! * A create mints a `remoteSourceActionID` in the modelled shape and the action's ARN,
//!   stores every member the request supplied, and answers the stored record — which
//!   `ListRemoteSourceActions` reports unchanged afterwards, filtered by the request's
//!   `filters` and cut into `maxResults`-sized pages a `nextToken` resumes.
//! * `operatingSystem` is reported as the narrower `OperatingSystemString` the output
//!   member targets (`^(linux|windows)$`), so an action that runs on BOTH operating
//!   systems reports the member as absent.
//! * Within one account a source action's name identifies the action, so a create under
//!   a taken name, and a rename onto one, are the modelled `ConflictException`.
//! * An update replaces the members the request names and preserves the ones it omits.
//! * A delete removes the action and answers 204 with no body; the same id again is the
//!   modelled `ResourceNotFoundException`.
//! * Until `InitializeService` has run for the account, every one of them is the
//!   modelled `UninitializedAccountException` and stores nothing.
//!
//! The harness (`Mgn`, `error_code`, the region and account constants) is the one
//! `application_lifecycle.rs` defines.

use serde_json::{json, Value};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, REGION};

/// `^rsa-[0-9a-zA-Z]{17}$` — the model's `RemoteSourceActionID` pattern (length 21..21).
fn is_remote_source_action_id(value: &str) -> bool {
    value.len() == 21
        && value.starts_with("rsa-")
        && value[4..].chars().all(|c| c.is_ascii_alphanumeric())
}

fn action_id(action: &Value) -> String {
    action["remoteSourceActionID"]
        .as_str()
        .unwrap_or_else(|| panic!("no remoteSourceActionID in {action:?}"))
        .to_string()
}

/// The `operatingSystem` the record must report for a create or update `request`: the
/// value it named, except that the value running the script on BOTH operating systems is
/// reported as the absence the output member's narrower type gives it.
///
/// Source: `smithy_query(query="shape",shape="RemoteSourceActionOperatingSystem")` →
/// pattern `^(linux|windows|all)$`, against
/// `…shape="OperatingSystemString"` → `^(linux|windows)$`.
fn reported_operating_system(request: &Value) -> Option<Value> {
    match request["operatingSystem"].as_str() {
        None | Some("all") => None,
        Some(named) => Some(json!(named)),
    }
}

/// The class a `CreateRemoteSourceAction` request spans: the name's length and shape, the
/// description (absent, empty, long), both published ends of the `timeoutSeconds` range
/// (60..5400) and a value between them, every `RemoteSourceActionOperatingSystem` value
/// including the one the output cannot spell, the `ssmParameterName` at both modelled
/// lengths, the tag count (none, one, several), and a request naming the caller's own
/// account explicitly.
///
/// The value lists and bounds are the model's
/// (`smithy_query(query="operation",operation="CreateRemoteSourceAction")`:
/// `RemoteSourceActionName` len 1..256, `RemoteSourceActionDescription` len 0..600,
/// `SsmParameterStoreParameterName` len 1..1011, `RemoteSourceActionTimeoutSeconds` range
/// 60..5400, `RemoteSourceActionOperatingSystem` pattern `^(linux|windows|all)$`,
/// `TagsMap` len 0..50).
fn creation_cases() -> Vec<(&'static str, Value)> {
    vec![
        (
            "only the required members",
            json!({"name": "collect-inventory", "ssmParameterName": "mgn-inventory"}),
        ),
        (
            "linux, the lower end of the timeout range, one tag, empty description",
            json!({
                "name": "a",
                "description": "",
                "ssmParameterName": "a",
                "timeoutSeconds": 60,
                "operatingSystem": "linux",
                "tags": {"env": "dev"},
            }),
        ),
        (
            "windows, the upper end of the timeout range, the modelled maximum lengths, \
             several tags",
            json!({
                "name": "n".repeat(256),
                "description": "d".repeat(600),
                "ssmParameterName": "p".repeat(1011),
                "timeoutSeconds": 5400,
                "operatingSystem": "windows",
                "tags": {"env": "prod", "team": "migration", "cost-center": "4711"},
            }),
        ),
        (
            "both operating systems — the value the reported member cannot spell",
            json!({
                "name": "patch level  check (all)",
                "description": "runs on linux and windows",
                "ssmParameterName": "mgn.patch-level_check",
                "timeoutSeconds": 900,
                "operatingSystem": "all",
            }),
        ),
        (
            "explicit accountID — the caller's own account",
            json!({
                "name": "explicit-account-action",
                "ssmParameterName": "mgn-explicit",
                "accountID": EMULATOR_ACCOUNT,
            }),
        ),
    ]
}

/// Every created source action is minted, stored and reported from state: the record a
/// create answers is the record `ListRemoteSourceActions` reports, filters select it by
/// id, and a repeat under the same name conflicts rather than minting a second one.
#[tokio::test]
async fn a_remote_source_action_is_created_and_listed_through_state() {
    for (case, request) in creation_cases() {
        let mgn = Mgn::new();
        mgn.initialize().await;

        let (status, created) = mgn.call("CreateRemoteSourceAction", &request).await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRemoteSourceAction expected 201, got {status} with {created:?}"
        );

        let id = action_id(&created);
        assert!(
            is_remote_source_action_id(&id),
            "case {case:?}: remoteSourceActionID must match ^rsa-[0-9a-zA-Z]{{17}}$, got {id:?}"
        );
        assert_eq!(
            created["arn"].as_str(),
            Some(
                format!("arn:aws:mgn:{REGION}:{EMULATOR_ACCOUNT}:remote-source-action/{id}")
                    .as_str()
            ),
            "case {case:?}: arn must name this region, the emulator account and the minted id, \
             got {:?}",
            created["arn"]
        );
        for echoed in ["name", "description", "ssmParameterName", "timeoutSeconds", "tags"] {
            assert_eq!(
                created.get(echoed).cloned(),
                request.get(echoed).cloned(),
                "case {case:?}: {echoed} must be the stored value, got {:?}",
                created[echoed]
            );
        }
        assert_eq!(
            created.get("operatingSystem").cloned(),
            reported_operating_system(&request),
            "case {case:?}: operatingSystem must be reported in the output member's narrower \
             type, got {:?}",
            created["operatingSystem"]
        );

        // The listing reports exactly the created record.
        let (status, listed) = mgn.call("ListRemoteSourceActions", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListRemoteSourceActions expected 200, got {status} with {listed:?}"
        );
        assert_eq!(
            listed["items"].as_array().map(Vec::as_slice),
            Some([created.clone()].as_slice()),
            "case {case:?}: the listing must report the created action unchanged, got {listed:?}"
        );

        // A filter on the minted id selects it; one on another id selects nothing.
        let (_, selected) = mgn
            .call(
                "ListRemoteSourceActions",
                &json!({"filters": {"remoteSourceActionIDs": [id]}}),
            )
            .await;
        assert_eq!(
            selected["items"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: the remoteSourceActionIDs filter must select the created action, got \
             {selected:?}"
        );
        let (_, other) = mgn
            .call(
                "ListRemoteSourceActions",
                &json!({"filters": {"remoteSourceActionIDs": ["rsa-zzzzzzzzzzzzzzzzz"]}}),
            )
            .await;
        assert_eq!(
            other["items"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: a filter naming another action must select none, got {other:?}"
        );

        // The same name again conflicts with the action that holds it, and stores nothing.
        let (status, conflict) = mgn.call("CreateRemoteSourceAction", &request).await;
        assert_eq!(
            (status, error_code(&conflict)),
            (409, "ConflictException"),
            "case {case:?}: a second action under the same name must be 409 ConflictException, \
             got {status} with {conflict:?}"
        );
        assert_eq!(
            conflict["resourceId"].as_str(),
            Some(id.as_str()),
            "case {case:?}: the conflict names the action holding the name, got {conflict:?}"
        );
        let (_, after_conflict) = mgn.call("ListRemoteSourceActions", &json!({})).await;
        assert_eq!(
            after_conflict["items"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: a refused create must store nothing, got {after_conflict:?}"
        );
    }
}

/// The class an `UpdateRemoteSourceAction` request spans: each member on its own and all
/// of them together, including the operating system that the reported member cannot
/// spell. Every member the request omits must stay as the create stored it.
fn update_cases() -> Vec<(&'static str, Value)> {
    vec![
        ("the name alone", json!({"name": "renamed-action"})),
        ("the description alone", json!({"description": "edited"})),
        (
            "the parameter name alone",
            json!({"ssmParameterName": "mgn-second-script"}),
        ),
        (
            "the timeout alone, at the lower end of the range",
            json!({"timeoutSeconds": 60}),
        ),
        (
            "the operating system alone, narrowed to windows",
            json!({"operatingSystem": "windows"}),
        ),
        (
            "the operating system alone, widened to both",
            json!({"operatingSystem": "all"}),
        ),
        (
            "every updatable member at once",
            json!({
                "name": "fully-updated",
                "description": "d".repeat(600),
                "ssmParameterName": "mgn.third_script-4",
                "timeoutSeconds": 5400,
                "operatingSystem": "linux",
            }),
        ),
        ("no member at all — the empty update", json!({})),
    ]
}

/// An update replaces the members the request names and preserves the ones it omits, and
/// what it leaves is what a later listing reports.
#[tokio::test]
async fn an_update_replaces_named_members_and_preserves_the_rest() {
    let created_request = json!({
        "name": "collect-inventory",
        "description": "the original description",
        "ssmParameterName": "mgn-inventory",
        "timeoutSeconds": 900,
        "operatingSystem": "linux",
        "tags": {"env": "prod"},
    });

    for (case, edit) in update_cases() {
        let mgn = Mgn::new();
        mgn.initialize().await;
        let (_, created) = mgn
            .call("CreateRemoteSourceAction", &created_request)
            .await;
        let id = action_id(&created);

        let mut request = edit.clone();
        request["remoteSourceActionID"] = json!(id);
        let (status, updated) = mgn.call("UpdateRemoteSourceAction", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateRemoteSourceAction expected 200, got {status} with {updated:?}"
        );

        // Identity and the members only a write of its own can change are untouched.
        assert_eq!(
            (updated["remoteSourceActionID"].clone(), updated["arn"].clone()),
            (created["remoteSourceActionID"].clone(), created["arn"].clone()),
            "case {case:?}: an update keeps the action's id and ARN, got {updated:?}"
        );
        assert_eq!(
            updated["tags"], created["tags"],
            "case {case:?}: tags are the tag API's container, not an update member, got {:?}",
            updated["tags"]
        );

        // Every member the edit named carries the edited value; every other one carries
        // what the create stored.
        for member in ["name", "description", "ssmParameterName", "timeoutSeconds"] {
            let expected = edit
                .get(member)
                .cloned()
                .or_else(|| created.get(member).cloned());
            assert_eq!(
                updated.get(member).cloned(),
                expected,
                "case {case:?}: {member} must be the edited value where named and the stored one \
                 otherwise, got {:?}",
                updated[member]
            );
        }
        let expected_os = match edit["operatingSystem"].as_str() {
            Some(_) => reported_operating_system(&edit),
            None => created.get("operatingSystem").cloned(),
        };
        assert_eq!(
            updated.get("operatingSystem").cloned(),
            expected_os,
            "case {case:?}: operatingSystem must follow the edit and stay in the output member's \
             narrower type, got {:?}",
            updated["operatingSystem"]
        );

        // What the update left is what the listing reports.
        let (_, listed) = mgn.call("ListRemoteSourceActions", &json!({})).await;
        assert_eq!(
            listed["items"].as_array().map(Vec::as_slice),
            Some([updated.clone()].as_slice()),
            "case {case:?}: the listing must report what the update left, got {listed:?}"
        );
    }
}

/// A rename onto a name another source action of the account holds conflicts with that
/// action, and renaming an action onto its own name is no conflict.
#[tokio::test]
async fn a_rename_onto_a_taken_name_conflicts() {
    let mgn = Mgn::new();
    mgn.initialize().await;

    let (_, first) = mgn
        .call(
            "CreateRemoteSourceAction",
            &json!({"name": "first-action", "ssmParameterName": "first"}),
        )
        .await;
    let (_, second) = mgn
        .call(
            "CreateRemoteSourceAction",
            &json!({"name": "second-action", "ssmParameterName": "second"}),
        )
        .await;
    let (first_id, second_id) = (action_id(&first), action_id(&second));

    let (status, refusal) = mgn
        .call(
            "UpdateRemoteSourceAction",
            &json!({"remoteSourceActionID": second_id, "name": "first-action"}),
        )
        .await;
    assert_eq!(
        (status, error_code(&refusal)),
        (409, "ConflictException"),
        "a rename onto a taken name must be 409 ConflictException, got {status} with {refusal:?}"
    );
    assert_eq!(
        refusal["resourceId"].as_str(),
        Some(first_id.as_str()),
        "the conflict names the action holding the name, got {refusal:?}"
    );

    // The refused rename changed nothing.
    let (_, listed) = mgn.call("ListRemoteSourceActions", &json!({})).await;
    assert_eq!(
        listed["items"]
            .as_array()
            .map(|items| items.iter().map(|item| item["name"].clone()).collect::<Vec<_>>()),
        Some(vec![json!("first-action"), json!("second-action")]),
        "a refused rename must leave both names as they were, got {listed:?}"
    );

    // Renaming an action onto its OWN name is no conflict: nothing else holds it.
    let (status, same) = mgn
        .call(
            "UpdateRemoteSourceAction",
            &json!({"remoteSourceActionID": second_id, "name": "second-action"}),
        )
        .await;
    assert_eq!(
        status, 200,
        "renaming an action onto its own name expected 200, got {status} with {same:?}"
    );
}

/// `ListRemoteSourceActions` reports the account's actions in creation order and pages
/// them: a `maxResults` page carries a `nextToken` only while actions remain, and
/// following the tokens reports every action exactly once.
#[tokio::test]
async fn the_listing_pages_in_creation_order() {
    let mgn = Mgn::new();
    mgn.initialize().await;

    let mut created = Vec::new();
    for index in 0..5 {
        let (status, action) = mgn
            .call(
                "CreateRemoteSourceAction",
                &json!({
                    "name": format!("action-{index}"),
                    "ssmParameterName": format!("script-{index}"),
                }),
            )
            .await;
        assert_eq!(
            status, 201,
            "CreateRemoteSourceAction {index} expected 201, got {status} with {action:?}"
        );
        created.push(action_id(&action));
    }

    for page_size in [1usize, 2, 5, 1000] {
        let mut seen = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = json!({"maxResults": page_size});
            if let Some(token) = token.as_deref() {
                request["nextToken"] = json!(token);
            }
            let (status, page) = mgn.call("ListRemoteSourceActions", &request).await;
            assert_eq!(
                status, 200,
                "page size {page_size}: expected 200, got {status} with {page:?}"
            );
            let items = page["items"].as_array().cloned().unwrap_or_default();
            assert!(
                items.len() <= page_size,
                "page size {page_size}: a page carries at most that many actions, got {}",
                items.len()
            );
            seen.extend(items.iter().map(action_id));
            token = page["nextToken"].as_str().map(ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, created,
            "page size {page_size}: following the tokens must report every action once, in \
             creation order, got {seen:?}"
        );
    }

    // A token this service never issued cannot be resumed.
    let (status, answer) = mgn
        .call("ListRemoteSourceActions", &json!({"nextToken": "not-a-token"}))
        .await;
    assert_eq!(
        (status, error_code(&answer)),
        (400, "ValidationException"),
        "an unissued nextToken must be refused, got {status} with {answer:?}"
    );
}

/// A delete removes the action and answers 204 with no body; the same id again, and an id
/// the account never held, are the modelled not-found, which names the kind and the id
/// the request asked for.
#[tokio::test]
async fn a_remote_source_action_is_deleted_from_state() {
    let mgn = Mgn::new();
    mgn.initialize().await;

    // Three actions, so the delete is seen to remove exactly the one it names.
    let mut ids = Vec::new();
    for index in 0..3 {
        let (_, action) = mgn
            .call(
                "CreateRemoteSourceAction",
                &json!({
                    "name": format!("action-{index}"),
                    "ssmParameterName": format!("script-{index}"),
                }),
            )
            .await;
        ids.push(action_id(&action));
    }

    for (removed, id) in ids.iter().enumerate() {
        let request = json!({"remoteSourceActionID": id});
        let (status, _, raw) = mgn
            .call_http_raw("POST", "/DeleteRemoteSourceAction", Some(&request))
            .await;
        assert_eq!(
            status, 204,
            "case {id:?}: DeleteRemoteSourceAction expected 204, got {status} with {:?}",
            String::from_utf8_lossy(&raw)
        );
        assert!(
            raw.is_empty(),
            "case {id:?}: a 204 carries no body, got {:?}",
            String::from_utf8_lossy(&raw)
        );

        let (_, listed) = mgn.call("ListRemoteSourceActions", &json!({})).await;
        assert_eq!(
            listed["items"].as_array().map(Vec::len),
            Some(ids.len() - removed - 1),
            "case {id:?}: the delete must remove exactly one action, got {listed:?}"
        );

        let (status, answer) = mgn.call("DeleteRemoteSourceAction", &request).await;
        assert_eq!(
            (status, error_code(&answer)),
            (404, "ResourceNotFoundException"),
            "case {id:?}: deleting it again must be 404 ResourceNotFoundException, got {status} \
             with {answer:?}"
        );
        assert_eq!(
            answer["message"].as_str(),
            Some(format!("RemoteSourceAction with Id: '{id}' was not found").as_str()),
            "case {id:?}: the refusal names the kind and the requested id, got {:?}",
            answer["message"]
        );
    }
}

/// An id the account holds no record of is the modelled not-found on every operation that
/// addresses one.
#[tokio::test]
async fn an_unknown_id_is_the_modelled_not_found() {
    let mgn = Mgn::new();
    mgn.initialize().await;

    // Ids differing in their body characters, inside the modelled
    // `^rsa-[0-9a-zA-Z]{17}$` (length 21..21).
    for id in [
        "rsa-00000000000000000",
        "rsa-zzzzzzzzzzzzzzzzz",
        "rsa-A1b2C3d4E5f6G7h8I",
    ] {
        for operation in ["UpdateRemoteSourceAction", "DeleteRemoteSourceAction"] {
            let (status, answer) = mgn
                .call(operation, &json!({"remoteSourceActionID": id}))
                .await;
            assert_eq!(
                (status, error_code(&answer)),
                (404, "ResourceNotFoundException"),
                "case {operation:?} on {id:?}: expected 404 ResourceNotFoundException, got \
                 {status} with {answer:?}"
            );
            assert_eq!(
                answer["resourceType"].as_str(),
                Some("RemoteSourceAction"),
                "case {operation:?} on {id:?}: the refusal names the kind, got {answer:?}"
            );
        }
    }
}

/// While the account a request acts on is not initialized, every source action operation
/// is the modelled `UninitializedAccountException` and stores nothing.
///
/// The account this emulator serves is initialized from the start, so its initialization is
/// withdrawn to reach that refusal.
#[tokio::test]
async fn an_uninitialized_account_is_refused() {
    let mgn = Mgn::new();
    mgn.withdraw_initialization();

    let rows: Vec<(&str, Value)> = vec![
        (
            "CreateRemoteSourceAction",
            json!({"name": "collect-inventory", "ssmParameterName": "mgn-inventory"}),
        ),
        (
            "UpdateRemoteSourceAction",
            json!({"remoteSourceActionID": "rsa-00000000000000000", "name": "edited"}),
        ),
        (
            "DeleteRemoteSourceAction",
            json!({"remoteSourceActionID": "rsa-00000000000000000"}),
        ),
        ("ListRemoteSourceActions", json!({})),
    ];
    for (operation, request) in rows {
        let (status, answer) = mgn.call(operation, &request).await;
        assert_eq!(
            (status, error_code(&answer)),
            (400, "UninitializedAccountException"),
            "case {operation:?}: expected 400 UninitializedAccountException, got {status} with \
             {answer:?}"
        );
    }

    // Nothing was stored, as the listing shows once the account is initialized.
    mgn.initialize().await;
    let (_, listed) = mgn.call("ListRemoteSourceActions", &json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(0),
        "a refused create must store nothing, got {listed:?}"
    );
}
