// SPDX-License-Identifier: CC0-1.0

//! `DisableUser`: deactivating a user object of a Managed Microsoft AD directory, end to end
//! over HTTP.
//!
//! Every case goes through the router — `POST <route>?DirectoryId=<id>` with a JSON body, the
//! path a client takes — reusing the validation suite's harness
//! (`crate::validation_envelope::<item>`), and reads the account back through
//! `DescribeUser`, `ListUsers` and `SearchUsers`. Nothing reaches into the object store, so a
//! deactivation that is not persisted cannot pass.
//!
//! The rules under test, each asserted over the set it generalises across rather than over
//! one recorded call:
//!
//! * a deactivation CHANGES the account it names and replaces nothing: the record keeps its
//!   `SID`, its `DistinguishedName`, its `UserPrincipalName` and every attribute it was
//!   created with, and only `Enabled` moves to false — on every projection that reports it,
//!   over a table of accounts differing in which members the create carried, in the spelling
//!   the deactivation names them in, and in whether the account had a password at all;
//! * a name the directory holds no USER object under is refused with the modelled
//!   `ResourceNotFoundException` (HTTP 404) stating the sentence this API states for a user
//!   it does not hold, and the refusal creates nothing — a following `DescribeUser` is
//!   refused identically and `ListUsers` reports no such account — over a name nothing ever
//!   created, a deleted account, a GROUP's name and a directory nothing was written to;
//! * `ClientToken` is this operation's `@idempotencyToken`: the same token with the same
//!   parameters answers as the call it repeats, and with different ones is a
//!   `ConflictException`.
//!
//! Whether an account is ACTIVE is the control plane's record (`ds:ResetUserPassword` sets
//! the password that makes it usable, and "Disabled users will become enabled and can be
//! authenticated following the API call"), so the password these cases give an account is
//! written where that plane writes it — the shared AD directory inventory — rather than
//! through a member of this API, which carries none.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::directory_authorization::emulator_over;
use crate::validation_envelope::{call, hold_directories, Answer, DIRECTORY, OTHER_DIRECTORY};

const CREATE_USER: &str = "/Users/CreateUser";
const DESCRIBE_USER: &str = "/Users/DescribeUser";
const DISABLE_USER: &str = "/Users/DisableUser";
const DELETE_USER: &str = "/Users/DeleteUser";
const LIST_USERS: &str = "/Users/ListUsers";
const SEARCH_USERS: &str = "/Users/SearchUsers";
const CREATE_GROUP: &str = "/Groups/CreateGroup";

/// The modelled error codes these cases expect
/// (`smithy_query(query="operation",operation="DisableUser")` — `ResourceNotFoundException`
/// @httpError 404, `ConflictException` @httpError 409).
const NOT_FOUND: &str = "ResourceNotFoundException";
const CONFLICT: &str = "ConflictException";

/// The sentence this API states for a user object the directory does not hold: fixed text
/// around the `DirectoryId` the request named, which is its only variable part.
fn user_absent(directory: &str) -> String {
    format!("User not found in directory {directory}.")
}

/// An emulator holding the two directories these cases address, over an engine the caller
/// keeps so it can write what the CONTROL plane writes.
fn emulator() -> (
    Arc<engine::InMemoryEngine>,
    smithy_server_runtime::MultiServiceRouter,
) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_over(&engine);
    hold_directories(&engine, &[DIRECTORY, OTHER_DIRECTORY]);
    (engine, router)
}

/// Give `account` a password in the shared AD directory inventory, exactly as the control
/// plane's `ResetUserPassword` records one — which is what makes a domain account active.
fn reset_password(engine: &engine::InMemoryEngine, directory: &str, account: &str) {
    let inventory = service_com_amazonaws_directoryservicedata_directoryservicedata::state::
        ad_directory_inventory(engine)
        .expect("the shared engine holds the AD directory inventory");
    assert!(
        inventory.lock().record_password_set(directory, account),
        "the inventory must hold the account {account:?} of {directory} the create recorded"
    );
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

/// The `Enabled` a projection reports for `name`, read through `DescribeUser`.
async fn enabled(
    router: &smithy_server_runtime::MultiServiceRouter,
    directory: &str,
    name: &str,
    case: &str,
) -> bool {
    let described = call(
        router,
        DESCRIBE_USER,
        directory,
        &json!({ "SAMAccountName": name }),
    )
    .await;
    served(case, &described);
    described.body["Enabled"]
        .as_bool()
        .unwrap_or_else(|| panic!("case {case:?}: expected a boolean Enabled, got {:?}", described.body))
}

/// The whole `DescribeUser` projection of `name`.
async fn described(
    router: &smithy_server_runtime::MultiServiceRouter,
    directory: &str,
    name: &str,
    case: &str,
) -> Value {
    let answer = call(
        router,
        DESCRIBE_USER,
        directory,
        &json!({ "SAMAccountName": name }),
    )
    .await;
    served(case, &answer);
    answer.body
}

/// One row of the deactivation table: an account, the create that makes it, whether the
/// control plane gives it a password, and the spelling the deactivation names it in.
struct Row {
    case: &'static str,
    name: &'static str,
    create: fn(&str) -> Value,
    with_password: bool,
    disable_as: fn(&str) -> String,
}

/// The table: the forms a created account takes, and the spellings a deactivation may name
/// it in — an AD account name is case insensitive, so each names the one account.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an account created with nothing but its name",
            name: "plain.user",
            create: |name| json!({ "SAMAccountName": name }),
            with_password: true,
            disable_as: str::to_string,
        },
        Row {
            case: "an account carrying every optional member",
            name: "full.user",
            create: |name| {
                json!({
                    "SAMAccountName": name,
                    "EmailAddress": "full.user@corp.example.com",
                    "GivenName": "Full",
                    "Surname": "User",
                    "OtherAttributes": { "Description": { "S": "the whole record" } },
                })
            },
            with_password: true,
            disable_as: str::to_string,
        },
        Row {
            case: "a deactivation naming the account in upper case",
            name: "upper.user",
            create: |name| json!({ "SAMAccountName": name }),
            with_password: true,
            disable_as: |name| name.to_uppercase(),
        },
        Row {
            case: "an account the control plane never gave a password",
            name: "no.password",
            create: |name| json!({ "SAMAccountName": name }),
            // An account with no credential is inactive already, and deactivating it is
            // still the call's own write rather than a refusal.
            with_password: false,
            disable_as: str::to_string,
        },
    ]
}

/// RULE: a deactivation changes the account's `Enabled` and nothing else about it — the SID
/// the create minted, the names derived from the directory's domain and every attribute
/// stored stay exactly as they were, on every projection that reports the account.
#[tokio::test]
async fn a_deactivation_moves_enabled_and_keeps_the_account_it_names() {
    let (engine, router) = emulator();

    for row in rows() {
        let case = row.case;
        served(
            case,
            &call(&router, CREATE_USER, DIRECTORY, &(row.create)(row.name)).await,
        );
        if row.with_password {
            reset_password(&engine, DIRECTORY, row.name);
        }

        let before = described(&router, DIRECTORY, row.name, case).await;
        assert_eq!(
            before["Enabled"],
            json!(row.with_password),
            "case {case:?}: an account is active exactly while it has a password, got {before}"
        );

        let disabled = call(
            &router,
            DISABLE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": (row.disable_as)(row.name) }),
        )
        .await;
        served(case, &disabled);
        assert_eq!(
            disabled.body,
            json!({}),
            "case {case:?}: DisableUser models an empty output, got {:?}",
            disabled.body
        );

        let after = described(&router, DIRECTORY, row.name, case).await;
        assert_eq!(
            after["Enabled"],
            json!(false),
            "case {case:?}: the deactivated account must report Enabled false, got {after}"
        );
        for member in [
            "DirectoryId",
            "Realm",
            "SID",
            "SAMAccountName",
            "DistinguishedName",
            "UserPrincipalName",
            "EmailAddress",
            "GivenName",
            "Surname",
            "OtherAttributes",
        ] {
            assert_eq!(
                after[member], before[member],
                "case {case:?}: {member} must be what it was before the deactivation, \
                 got {after}"
            );
        }

        // Every projection of the account reports the same activity, because they all read
        // the one record.
        let listed = call(&router, LIST_USERS, DIRECTORY, &json!({})).await;
        served(case, &listed);
        let listed_entry = listed.body["Users"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Users list, got {:?}", listed.body))
            .iter()
            .find(|user| user["SAMAccountName"] == json!(row.name))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the deactivated account must still be listed, got {:?}", listed.body)
            });
        assert_eq!(
            listed_entry["Enabled"],
            json!(false),
            "case {case:?}: ListUsers must report the account inactive, got {listed_entry}"
        );
        assert_eq!(
            listed_entry["SID"], before["SID"],
            "case {case:?}: ListUsers must report the SID the create minted, got {listed_entry}"
        );

        let searched = call(
            &router,
            SEARCH_USERS,
            DIRECTORY,
            &json!({ "SearchString": row.name, "SearchAttributes": ["SAMAccountName"] }),
        )
        .await;
        served(case, &searched);
        let found = searched.body["Users"]
            .as_array()
            .and_then(|users| users.first())
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the account must still be searchable, got {:?}", searched.body)
            });
        assert_eq!(
            found["Enabled"],
            json!(false),
            "case {case:?}: SearchUsers must report the account inactive, got {found}"
        );

        // Deactivating an account that is already deactivated is the same write again, and
        // the record is still the same record.
        served(
            case,
            &call(
                &router,
                DISABLE_USER,
                DIRECTORY,
                &json!({ "SAMAccountName": row.name }),
            )
            .await,
        );
        let again = described(&router, DIRECTORY, row.name, case).await;
        assert_eq!(
            again, after,
            "case {case:?}: a repeated deactivation must change nothing, got {again}"
        );

        // And the control plane's password reset makes it usable again — "Disabled users
        // will become enabled and can be authenticated following the API call" — with the
        // SID it has always had.
        reset_password(&engine, DIRECTORY, row.name);
        let reactivated = described(&router, DIRECTORY, row.name, case).await;
        assert_eq!(
            reactivated["Enabled"],
            json!(true),
            "case {case:?}: a password reset must reactivate the account, got {reactivated}"
        );
        assert_eq!(
            reactivated["SID"], before["SID"],
            "case {case:?}: reactivation must keep the SID, got {reactivated}"
        );
    }
}

/// RULE: a name the directory holds no user object under is refused with the modelled
/// `ResourceNotFoundException`, and the refusal creates nothing — the name is still a name
/// the directory holds no object under afterwards.
#[tokio::test]
async fn a_name_the_directory_holds_no_user_under_is_refused_and_creates_nothing() {
    let (_engine, router) = emulator();

    // The objects the rows below are about: a user that is deleted again, and a GROUP whose
    // name is therefore a name of the directory that is not a user.
    served(
        "the deleted account",
        &call(
            &router,
            CREATE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": "gone.user" }),
        )
        .await,
    );
    served(
        "the deleted account",
        &call(
            &router,
            DELETE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": "gone.user" }),
        )
        .await,
    );
    served(
        "the group",
        &call(
            &router,
            CREATE_GROUP,
            DIRECTORY,
            &json!({ "SAMAccountName": "engineers" }),
        )
        .await,
    );

    // (what makes the row different, the directory it is addressed to, the name it names)
    let rows: [(&str, &str, &str); 4] = [
        (
            "a name nothing ever created",
            DIRECTORY,
            "never.created",
        ),
        ("an account that was deleted", DIRECTORY, "gone.user"),
        // A group of that name is not a user object, and `DisableUser`'s subject is a user.
        ("a name only a group answers to", DIRECTORY, "engineers"),
        (
            "a directory nothing has ever written to",
            OTHER_DIRECTORY,
            "never.created",
        ),
    ];

    for (case, directory, name) in rows {
        let refused = call(
            &router,
            DISABLE_USER,
            directory,
            &json!({ "SAMAccountName": name }),
        )
        .await;
        refused_with(case, &refused, 404, NOT_FOUND, &user_absent(directory));
        assert!(
            !refused
                .message()
                .unwrap_or_default()
                .contains(name),
            "case {case:?}: the name the request sent is the caller's own and must not be \
             quoted, got {:?}",
            refused.body
        );

        // The refusal created nothing: the following read is refused in the same words.
        let described = call(
            &router,
            DESCRIBE_USER,
            directory,
            &json!({ "SAMAccountName": name }),
        )
        .await;
        refused_with(case, &described, 404, NOT_FOUND, &user_absent(directory));

        let listed = call(&router, LIST_USERS, directory, &json!({})).await;
        served(case, &listed);
        let names: Vec<String> = listed.body["Users"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|user| user["SAMAccountName"].as_str().unwrap_or_default().to_string())
            .collect();
        assert!(
            !names.iter().any(|listed| listed == name),
            "case {case:?}: a refused deactivation must create no account, got {names:?}"
        );
    }

    // The group the third row named is untouched: a refusal that had written would have
    // turned it into something else.
    served(
        "the group after the refusals",
        &call(
            &router,
            "/Groups/DescribeGroup",
            DIRECTORY,
            &json!({ "SAMAccountName": "engineers" }),
        )
        .await,
    );
}

/// RULE: `ClientToken` makes a repeat of the SAME deactivation answer as the call it
/// repeats, and a DIFFERENT call under the same token a `ConflictException`.
#[tokio::test]
async fn a_client_token_makes_a_repeat_answer_as_the_call_it_repeats() {
    let (engine, router) = emulator();
    for name in ["token.one", "token.two"] {
        served(
            name,
            &call(
                &router,
                CREATE_USER,
                DIRECTORY,
                &json!({ "SAMAccountName": name }),
            )
            .await,
        );
        reset_password(&engine, DIRECTORY, name);
    }

    let token = "disable-user-token";
    served(
        "the first deactivation",
        &call(
            &router,
            DISABLE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": "token.one", "ClientToken": token }),
        )
        .await,
    );
    served(
        "the same deactivation replayed",
        &call(
            &router,
            DISABLE_USER,
            DIRECTORY,
            &json!({ "SAMAccountName": "token.one", "ClientToken": token }),
        )
        .await,
    );

    let conflicted = call(
        &router,
        DISABLE_USER,
        DIRECTORY,
        &json!({ "SAMAccountName": "token.two", "ClientToken": token }),
    )
    .await;
    assert_eq!(
        conflicted.status, 409,
        "a spent token on a different account must be refused, got {} with {:?}",
        conflicted.status, conflicted.body
    );
    assert_eq!(
        conflicted.error_code(),
        CONFLICT,
        "expected {CONFLICT}, got {:?}",
        conflicted.body
    );
    // The refused call did not happen: the second account is still active.
    assert!(
        enabled(&router, DIRECTORY, "token.two", "the account the conflict named").await,
        "a deactivation refused under a spent token must not deactivate the account"
    );
}
