// SPDX-License-Identifier: CC0-1.0

//! How the `NEW_PASSWORD_REQUIRED` challenge answer words its alias collision.
//!
//! RULE: completing that challenge writes the account through the directory that
//! holds a pool's users and enforces the uniqueness of the names they answer to,
//! so a value the response submits for an alias attribute that the pool already
//! resolves to another account is refused `AliasExistsException` (HTTP 400) whose
//! message RELAYS that directory's conflict — the directory's exception class,
//! the system attribute the write collided on and the AWS service-error clause,
//! with a request id minted per refusal — rather than the one short sentence the
//! attribute-update operations word their own collision with.
//!
//! The rows differ along HOW the pool already resolves the claimed handle (as
//! another account's own `preferred_username` alias, or as another account's
//! username) and along the SHAPE of the handle, and every row is answered on
//! both challenge-response operations, since the directory the write goes
//! through is the same whichever surface carried the answer. One further row
//! takes a handle nobody holds, which the same write stores.
//!
//! Every pool, app client, user, password and session below is real: they come
//! from `CreateUserPool`, `CreateUserPoolClient`, `AdminCreateUser`,
//! `InitiateAuth`, `AdminInitiateAuth`, `AdminGetUser`,
//! `AdminUpdateUserAttributes` and the two challenge-response operations.

use serde_json::{json, Map, Value};

use super::software_token_setup::{
    app_client, dispatch, emulator, error_code, error_message, ok, pool, Emulator,
};

/// The status the refusal carries: `AliasExistsException` is annotated
/// `@httpError` 400 in this service's model.
const REFUSED: u16 = 400;

/// The challenge an administratively created user owes.
const NEW_PASSWORD_REQUIRED: &str = "NEW_PASSWORD_REQUIRED";

/// The temporary password such a user is created with, which is what leaves its
/// first sign-in with that challenge.
const TEMPORARY_PASSWORD: &str = "Temp0rary!2024";

/// The password the challenge answer chooses, satisfying a default pool's
/// policy.
const CHOSEN_PASSWORD: &str = "Ch0sen!Passw0rd";

/// The `ChallengeResponses` key the answer submits a `preferred_username` under:
/// `"userAttributes.[attribute_name]"` (`ChallengeResponses` in this service's
/// model).
const PREFERRED_USERNAME_RESPONSE: &str = "userAttributes.preferred_username";

/// The fixed text of the relayed refusal up to the directory request id: Amazon
/// Cognito's own "User account already exists", then the directory's
/// `ConflictException` class, the unique system attribute a second claimant of a
/// name collides on, and the `Service`/`Status Code`/`Error Code` clause of the
/// relayed AWS service error.
const RELAYED_PREFIX: &str = "User account already exists: \
     com.amazonaws.services.identitystoreservice.model.ConflictException: Duplicate unique \
     attribute value for aws:cognito:system.userAlias (Service: AWSIdentityStoreService; \
     Status Code: 400; Error Code: ConflictException; Request ID: ";

/// The fixed text the relayed refusal closes with, after that request id.
const RELAYED_SUFFIX: &str = "; Proxy: null)";

/// The one short sentence the attribute-update operations word their own alias
/// collision with, which this path does NOT answer.
const SHORT_SENTENCE: &str = "User account already exists for the alias.";

/// Which of the two challenge-response operations a row answers on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    /// `AdminRespondToAuthChallenge`, reached with IAM credentials.
    Administrative,
    /// `RespondToAuthChallenge`, which names the app client alone.
    SelfService,
}

impl Surface {
    /// The sign-in operation that starts the challenge on this surface.
    fn sign_in(self) -> &'static str {
        match self {
            Self::Administrative => "AdminInitiateAuth",
            Self::SelfService => "InitiateAuth",
        }
    }

    /// The response operation that answers it on this surface.
    fn respond(self) -> &'static str {
        match self {
            Self::Administrative => "AdminRespondToAuthChallenge",
            Self::SelfService => "RespondToAuthChallenge",
        }
    }

    /// The sign-in flow this surface's password sign-in runs.
    fn flow(self) -> &'static str {
        match self {
            Self::Administrative => "ADMIN_USER_PASSWORD_AUTH",
            Self::SelfService => "USER_PASSWORD_AUTH",
        }
    }
}

/// How the pool already resolves the handle a row claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeldAs {
    /// Another account holds it as its own `preferred_username` alias.
    Alias,
    /// Another account answers to it because it IS that account's username.
    Username,
}

/// One row of the collision table.
#[derive(Clone, Copy, Debug)]
struct Row {
    /// What this row asserts.
    case: &'static str,
    /// The handle the challenge answer claims for `preferred_username`.
    handle: &'static str,
    /// How the pool already resolves it to another account.
    held_as: HeldAs,
}

/// The rows differ along how the pool already resolves the claimed handle and
/// along the handle's shape.
const COLLISION_ROWS: &[Row] = &[
    Row {
        case: "a preferred_username another account already answers to",
        handle: "already-taken",
        held_as: HeldAs::Alias,
    },
    Row {
        case: "a preferred_username alias of a different shape",
        handle: "Ada.Lovelace-1815",
        held_as: HeldAs::Alias,
    },
    Row {
        case: "another account's own username",
        handle: "holder-by-username",
        held_as: HeldAs::Username,
    },
    Row {
        case: "another account's username, of a different shape",
        handle: "Grace.Hopper_1906",
        held_as: HeldAs::Username,
    },
];

/// The handles nobody holds, which the same write stores: the refusal is about
/// the collision, not about answering the challenge with an alias at all.
const FREE_HANDLES: &[(&str, &str)] = &[
    ("a handle nobody holds", "free-name"),
    ("another free handle, of a different shape", "Alan.Turing-1912"),
];

/// A pool that aliases `preferred_username` and the one app client its sign-ins
/// run through.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Create a pool named `name` that ALIASES `preferred_username` — which is what
/// makes a value stored for it a name its holder answers to — and one app client
/// of it.
async fn alias_fixture(emulator: &Emulator, name: &str) -> Fixture {
    let user_pool_id = pool(
        emulator,
        name,
        json!({ "AliasAttributes": ["preferred_username"] }),
    )
    .await;
    let client_id = app_client(emulator, &user_pool_id, "answer-client", json!({})).await;
    Fixture {
        user_pool_id,
        client_id,
    }
}

/// Create `username` in `fixture`'s pool holding `attributes`, owing a change of
/// the temporary password it was created with.
async fn user_owing_a_password_change(
    emulator: &Emulator,
    fixture: &Fixture,
    username: &str,
    attributes: &[(&str, &str)],
) {
    ok(
        emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": username,
            "TemporaryPassword": TEMPORARY_PASSWORD,
            "MessageAction": "SUPPRESS",
            "UserAttributes": Value::Array(
                attributes
                    .iter()
                    .map(|(name, value)| json!({ "Name": name, "Value": value }))
                    .collect(),
            ),
        }),
    )
    .await;
}

/// The `Session` the `NEW_PASSWORD_REQUIRED` challenge of `username`'s sign-in is
/// outstanding on.
async fn challenge_session(
    emulator: &Emulator,
    surface: Surface,
    fixture: &Fixture,
    username: &str,
    case: &str,
) -> String {
    let mut body = Map::new();
    if surface == Surface::Administrative {
        body.insert("UserPoolId".to_string(), json!(fixture.user_pool_id));
    }
    body.insert("ClientId".to_string(), json!(fixture.client_id));
    body.insert("AuthFlow".to_string(), json!(surface.flow()));
    body.insert(
        "AuthParameters".to_string(),
        json!({ "USERNAME": username, "PASSWORD": TEMPORARY_PASSWORD }),
    );
    let (status, payload) = dispatch(
        emulator,
        surface.sign_in(),
        &Value::Object(body),
        surface == Surface::Administrative,
    )
    .await;
    assert_eq!(
        (status, payload["ChallengeName"].as_str()),
        (200, Some(NEW_PASSWORD_REQUIRED)),
        "case {case:?}: the sign-in must be challenged with {NEW_PASSWORD_REQUIRED}, got {status} \
         with {payload}"
    );
    payload["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a challenged sign-in carries a session: {payload}"))
        .to_string()
}

/// Answer the challenge on `surface` with `handle` for `preferred_username`, and
/// return the status and the answer.
async fn answer_with_handle(
    emulator: &Emulator,
    surface: Surface,
    fixture: &Fixture,
    username: &str,
    session: &str,
    handle: &str,
) -> (u16, Value) {
    let mut body = Map::new();
    if surface == Surface::Administrative {
        body.insert("UserPoolId".to_string(), json!(fixture.user_pool_id));
    }
    body.insert("ClientId".to_string(), json!(fixture.client_id));
    body.insert("ChallengeName".to_string(), json!(NEW_PASSWORD_REQUIRED));
    body.insert("Session".to_string(), json!(session));
    body.insert(
        "ChallengeResponses".to_string(),
        json!({
            "USERNAME": username,
            "NEW_PASSWORD": CHOSEN_PASSWORD,
            PREFERRED_USERNAME_RESPONSE: handle,
        }),
    );
    dispatch(
        emulator,
        surface.respond(),
        &Value::Object(body),
        surface == Surface::Administrative,
    )
    .await
}

/// The directory request id out of a relayed refusal, requiring that every other
/// word of the message is the fixed text and that the id is a UUID.
pub fn relayed_request_id(message: &str, case: &str) -> String {
    let rest = message.strip_prefix(RELAYED_PREFIX).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the relayed conflict \
             {RELAYED_PREFIX}<request id>{RELAYED_SUFFIX}, got {message:?}"
        )
    });
    let request_id = rest.strip_suffix(RELAYED_SUFFIX).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the relayed conflict to close with {RELAYED_SUFFIX:?}, got \
             {message:?}"
        )
    });
    assert!(
        is_uuid(request_id),
        "case {case:?}: the relayed request id must be a UUID, got {request_id:?}"
    );
    request_id.to_string()
}

/// Whether `value` is a canonically rendered UUID, which is what an AWS request
/// id in a relayed service error is.
fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8usize, 4, 4, 4, 12]
            .iter()
            .zip(groups)
            .all(|(length, group)| {
                group.len() == *length
                    && group
                        .chars()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
}

/// The stored user, read back the way an operator reads it.
async fn stored_user(emulator: &Emulator, fixture: &Fixture, username: &str) -> Value {
    ok(
        emulator,
        "AdminGetUser",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": username }),
    )
    .await
}

/// Whether the read-back user holds `value` for `preferred_username`.
fn holds_handle(stored: &Value, value: &str) -> bool {
    stored["UserAttributes"]
        .as_array()
        .is_some_and(|attributes| {
            attributes.iter().any(|attribute| {
                attribute["Name"] == json!("preferred_username") && attribute["Value"] == json!(value)
            })
        })
}

/// RULE: a `NEW_PASSWORD_REQUIRED` answer claiming an alias value the pool
/// already resolves to another account is refused `AliasExistsException` whose
/// message relays the directory's `ConflictException` for the unique user-alias
/// attribute, with a request id minted per refusal — on either
/// challenge-response operation, and whether the handle is held as that other
/// account's alias or as its username.
#[tokio::test]
async fn a_challenge_answer_relays_the_directory_conflict_for_a_held_handle() {
    for surface in [Surface::Administrative, Surface::SelfService] {
        let emulator = emulator();
        let fixture = alias_fixture(&emulator, "relayed-conflict-pool").await;
        // The accounts that already answer to each row's handle: one holding it
        // as its own alias, one whose USERNAME it is.
        for (index, row) in COLLISION_ROWS.iter().enumerate() {
            match row.held_as {
                HeldAs::Alias => {
                    user_owing_a_password_change(
                        &emulator,
                        &fixture,
                        &format!("holder-{index}"),
                        &[("preferred_username", row.handle)],
                    )
                    .await;
                }
                HeldAs::Username => {
                    user_owing_a_password_change(&emulator, &fixture, row.handle, &[]).await;
                }
            }
        }

        let mut request_ids = Vec::new();
        for (index, row) in COLLISION_ROWS.iter().enumerate() {
            let case = format!("{surface:?}: {}", row.case);
            let username = format!("claimant-{index}");
            user_owing_a_password_change(&emulator, &fixture, &username, &[]).await;
            let session = challenge_session(&emulator, surface, &fixture, &username, &case).await;
            let (status, payload) = answer_with_handle(
                &emulator,
                surface,
                &fixture,
                &username,
                &session,
                row.handle,
            )
            .await;
            assert_eq!(
                (status, error_code(&payload)),
                (REFUSED, "AliasExistsException"),
                "case {case:?}: expected the alias collision, got {status} with {payload}"
            );
            let message = error_message(&payload);
            assert_ne!(
                message, SHORT_SENTENCE,
                "case {case:?}: this path relays the directory conflict rather than the \
                 attribute-update sentence, got {message:?}"
            );
            request_ids.push(relayed_request_id(message, &case));

            // Nothing was written: the claimant still owes the password change
            // and holds no handle, and the other account keeps the one it has.
            let stored = stored_user(&emulator, &fixture, &username).await;
            assert_eq!(
                stored["UserStatus"].as_str(),
                Some("FORCE_CHANGE_PASSWORD"),
                "case {case:?}: a refused answer writes nothing, got {stored}"
            );
            assert!(
                !holds_handle(&stored, row.handle),
                "case {case:?}: the refused claimant must hold no handle, got {stored}"
            );
            if row.held_as == HeldAs::Alias {
                let holder = stored_user(&emulator, &fixture, &format!("holder-{index}")).await;
                assert!(
                    holds_handle(&holder, row.handle),
                    "case {case:?}: the holder keeps its handle, got {holder}"
                );
            }

            // The refusal spends nothing, so the SAME session answers again —
            // and the relayed id identifies that second write, not the first.
            let (again, payload) = answer_with_handle(
                &emulator,
                surface,
                &fixture,
                &username,
                &session,
                row.handle,
            )
            .await;
            assert_eq!(
                (again, error_code(&payload)),
                (REFUSED, "AliasExistsException"),
                "case {case:?}: the collision is reported again, got {again} with {payload}"
            );
            let repeated = relayed_request_id(error_message(&payload), &case);
            assert_ne!(
                request_ids[request_ids.len() - 1],
                repeated,
                "case {case:?}: the relayed request id is minted per refusal, got {repeated:?} \
                 twice"
            );
        }
        assert_eq!(
            request_ids.len(),
            COLLISION_ROWS.len(),
            "{surface:?}: every row must have been refused, got {request_ids:?}"
        );
    }
}

/// RULE (the other side of it): the same write STORES a handle the pool resolves
/// to nobody, so the challenge completes and the account answers to it
/// afterwards.
#[tokio::test]
async fn a_challenge_answer_stores_a_handle_nobody_holds() {
    for surface in [Surface::Administrative, Surface::SelfService] {
        let emulator = emulator();
        let fixture = alias_fixture(&emulator, "free-handle-pool").await;
        for (index, (what, handle)) in FREE_HANDLES.iter().enumerate() {
            let case = format!("{surface:?}: {what}");
            let username = format!("newcomer-{index}");
            user_owing_a_password_change(&emulator, &fixture, &username, &[]).await;
            let session = challenge_session(&emulator, surface, &fixture, &username, &case).await;
            let (status, payload) =
                answer_with_handle(&emulator, surface, &fixture, &username, &session, handle).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a free handle must be stored, got {status} with {payload}"
            );
            assert!(
                payload["AuthenticationResult"]["AccessToken"].is_string(),
                "case {case:?}: the answered challenge completes the sign-in, got {payload}"
            );
            let stored = stored_user(&emulator, &fixture, &username).await;
            assert!(
                holds_handle(&stored, handle),
                "case {case:?}: the account must hold the handle it took, got {stored}"
            );
            assert_eq!(
                stored["UserStatus"].as_str(),
                Some("CONFIRMED"),
                "case {case:?}: the answered challenge leaves no password change owed, got {stored}"
            );
        }
    }
}

/// RULE (its boundary): the attribute-update operations word their OWN alias
/// collision with the one short sentence, which is how a client tells the
/// relayed directory conflict of the challenge path from the plain
/// attribute-update conflict.
#[tokio::test]
async fn an_attribute_update_keeps_the_short_alias_sentence() {
    let emulator = emulator();
    let fixture = alias_fixture(&emulator, "update-path-pool").await;
    let case = "AdminUpdateUserAttributes claiming a held preferred_username";
    user_owing_a_password_change(
        &emulator,
        &fixture,
        "update-holder",
        &[("preferred_username", "held-by-update-holder")],
    )
    .await;
    user_owing_a_password_change(&emulator, &fixture, "update-claimant", &[]).await;
    let (status, payload) = dispatch(
        &emulator,
        "AdminUpdateUserAttributes",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": "update-claimant",
            "UserAttributes": [
                { "Name": "preferred_username", "Value": "held-by-update-holder" },
            ],
        }),
        true,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSED, "AliasExistsException", SHORT_SENTENCE),
        "case {case:?}: the attribute-update path keeps its own sentence, got {status} with \
         {payload}"
    );
}
