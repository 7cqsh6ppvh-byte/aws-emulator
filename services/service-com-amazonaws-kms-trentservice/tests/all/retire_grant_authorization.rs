// SPDX-License-Identifier: CC0-1.0

//! WHO may retire a grant, over the awsJson1_1 wire.
//!
//! The rule under test: "permission to retire a grant is determined primarily by the
//! grant" (`smithy_query(query="doc",shape="RetireGrant")`) — the principal the grant
//! NOMINATES as its retiring principal may retire it with no policy of its own, and every
//! other caller needs `kms:RetireGrant` on the grant's key from the authorities in force:
//! the grant it holds as grantee (which permits the operation only when the grant lists
//! it), the key policy, or an identity-based policy. A caller holding none of them is
//! refused `AccessDeniedException` (HTTP 400) naming itself, `kms:RetireGrant` and the key
//! ARN, and the grant survives the refusal.
//!
//! The decision is the real one: the principals are made with IAM's and STS's own
//! operations over the same engine, through the harness
//! `tests/all/grant_authorization.rs` holds.
//!
//! The table differs along what the rule generalises over: which authority the caller has
//! (the grant's nomination, the grant it holds as grantee, an identity policy, the
//! account's own credential, none at all), whether the grant permits `RetireGrant` to its
//! grantee, whether it nominates a retiring principal at all, and how the request
//! identifies the grant (by `KeyId` and `GrantId`, or by `GrantToken`).

use serde_json::{json, Value};

use super::grant_authorization::{identity_allow, Emulator, ACCOUNT_KEY};
use super::harness::{error_code, error_message, text};

/// The operation under test.
const OPERATION: &str = "RetireGrant";

/// How the request names the grant it is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Identify {
    /// By the grant's key ARN and grant id.
    KeyAndGrantId,
    /// By the grant token `CreateGrant` handed back, which identifies the grant for this
    /// call.
    Token,
}

/// One row: a caller, the grant it asks to retire, and whether the authorities in force
/// let it.
struct Row {
    case: &'static str,
    /// The role the call is signed as, or `None` for the account's own published
    /// credential.
    role: Option<&'static str>,
    /// An inline identity policy for that role, when the row is about one.
    identity_policy: Option<&'static str>,
    /// Whether the grant nominates that role as its RETIRING principal.
    nominates_caller: bool,
    /// Whether the grant's grantee principal IS that role.
    grantee_is_caller: bool,
    /// Whether the grant permits the `RetireGrant` operation.
    permits_retire: bool,
    identify: Identify,
    allowed: bool,
}

/// The sentence AWS words this refusal with: the caller, the action and the key ARN, and
/// that no identity-based policy allows the action — the key's policy being the default
/// one, which delegates the decision to the account's own policies.
fn denial(principal: &str, key_arn: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: kms:RetireGrant on resource: \
         {key_arn} because no identity-based policy allows the kms:RetireGrant action"
    )
}

/// The rows: every authority a `RetireGrant` can draw on, and the callers that hold none.
const ROWS: &[Row] = &[
    Row {
        case: "the principal the grant nominates to retire it",
        role: Some("RetireNominated"),
        identity_policy: None,
        nominates_caller: true,
        grantee_is_caller: false,
        permits_retire: false,
        identify: Identify::KeyAndGrantId,
        allowed: true,
    },
    Row {
        case: "the nominated principal, identifying the grant by its token",
        role: Some("RetireNominatedByToken"),
        identity_policy: None,
        nominates_caller: true,
        grantee_is_caller: false,
        permits_retire: false,
        identify: Identify::Token,
        allowed: true,
    },
    Row {
        case: "the grantee of a grant that permits RetireGrant",
        role: Some("RetireGrantee"),
        identity_policy: None,
        nominates_caller: false,
        grantee_is_caller: true,
        permits_retire: true,
        identify: Identify::KeyAndGrantId,
        allowed: true,
    },
    Row {
        case: "the grantee of a grant that does not permit RetireGrant",
        role: Some("RetireUnpermittedGrantee"),
        identity_policy: None,
        nominates_caller: false,
        grantee_is_caller: true,
        permits_retire: false,
        identify: Identify::KeyAndGrantId,
        allowed: false,
    },
    Row {
        case: "a bystander of the account the grant is in",
        role: Some("RetireBystander"),
        identity_policy: None,
        nominates_caller: false,
        grantee_is_caller: false,
        permits_retire: true,
        identify: Identify::KeyAndGrantId,
        allowed: false,
    },
    Row {
        case: "a bystander identifying the grant by its token",
        role: Some("RetireBystanderByToken"),
        identity_policy: None,
        nominates_caller: false,
        grantee_is_caller: false,
        permits_retire: true,
        identify: Identify::Token,
        allowed: false,
    },
    Row {
        case: "a principal whose identity policy allows kms:RetireGrant",
        role: Some("RetireDelegate"),
        identity_policy: Some("kms:RetireGrant"),
        nominates_caller: false,
        grantee_is_caller: false,
        permits_retire: false,
        identify: Identify::KeyAndGrantId,
        allowed: true,
    },
    Row {
        case: "a principal whose identity policy allows another kms action",
        role: Some("RetireMisdelegate"),
        identity_policy: Some("kms:RevokeGrant"),
        nominates_caller: false,
        grantee_is_caller: false,
        permits_retire: false,
        identify: Identify::KeyAndGrantId,
        allowed: false,
    },
    Row {
        case: "the account's own published credential",
        role: None,
        identity_policy: None,
        nominates_caller: false,
        grantee_is_caller: false,
        permits_retire: false,
        identify: Identify::KeyAndGrantId,
        allowed: true,
    },
];

/// A `RetireGrant` is served exactly when the grant's own nomination or one of the
/// authorities in force on its key allows the caller, and refused with AWS's denial
/// sentence otherwise — for every row of the table, with the grant left in place by every
/// refusal.
#[tokio::test]
async fn only_a_caller_the_grant_or_a_policy_reaches_may_retire_it() {
    let emulator = Emulator::new();
    let account = engine::emulator_account_id();
    // A grantee that is nobody in particular, for the rows that are not about the grantee.
    let other_grantee = format!("arn:aws:iam::{account}:role/RetireOtherGrantee");

    for row in ROWS {
        // Each row gets its own key, so the grant it retires is the only one in play and a
        // row that succeeds cannot serve the next one.
        let (key_id, key_arn) = emulator.key(None).await;

        // The caller: an assumed-role session with the row's identity policy, or the
        // account's own credential, which no identity policy governs.
        let (signing_key, caller_arn, role_arn) = match row.role {
            Some(role) => {
                let policy = row
                    .identity_policy
                    .map(|action| identity_allow(json!(action), "*"));
                let (key, session_arn) = emulator.assumed_role(role, policy.as_deref()).await;
                (
                    key,
                    session_arn,
                    format!("arn:aws:iam::{account}:role/{role}"),
                )
            }
            None => (
                ACCOUNT_KEY.to_string(),
                format!("arn:aws:iam::{account}:user/emulator"),
                other_grantee.clone(),
            ),
        };

        // The grant: whom it is for, whom it nominates to retire it, and what it permits.
        let grantee = if row.grantee_is_caller {
            role_arn.clone()
        } else {
            other_grantee.clone()
        };
        let mut operations = vec!["Encrypt"];
        if row.permits_retire {
            operations.push("RetireGrant");
        }
        let mut request = json!({
            "KeyId": key_id,
            "GranteePrincipal": grantee,
            "Operations": operations,
        });
        if row.nominates_caller {
            request["RetiringPrincipal"] = json!(role_arn);
        }
        let created = emulator.ok(ACCOUNT_KEY, "CreateGrant", &request).await;
        let grant_id = text(row.case, &created, "GrantId");
        let grant_token = text(row.case, &created, "GrantToken");

        let retire = match row.identify {
            Identify::KeyAndGrantId => json!({"KeyId": key_arn, "GrantId": grant_id}),
            Identify::Token => json!({"GrantToken": grant_token}),
        };
        let (status, payload) = emulator.call(&signing_key, OPERATION, &retire).await;

        if row.allowed {
            assert_eq!(
                status, 200,
                "case {:?}: expected the retire to be served, got {status} with {payload}",
                row.case
            );
        } else {
            assert_eq!(
                (status, error_code(&payload).as_str()),
                (400, "AccessDeniedException"),
                "case {:?}: expected HTTP 400 AccessDeniedException, got {status} with \
                 {payload}",
                row.case
            );
            let expected = denial(&caller_arn, &key_arn);
            assert_eq!(
                error_message(&payload),
                expected,
                "case {:?}: expected {expected:?}, got {payload}",
                row.case
            );
        }

        // What the key holds afterwards: nothing for a served retire, and the grant
        // untouched for a refused one.
        let listed = emulator
            .ok(ACCOUNT_KEY, "ListGrants", &json!({"KeyId": key_id}))
            .await;
        let held: Vec<String> = listed["Grants"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|grant| text(row.case, grant, "GrantId"))
            .collect();
        let expected: Vec<String> = if row.allowed {
            Vec::new()
        } else {
            vec![grant_id.clone()]
        };
        assert_eq!(
            held, expected, "case {:?}: expected the key to hold {expected:?} after the \
             call, got {listed}",
            row.case
        );
    }
}

/// The permission a grant carries to retire ITSELF is the grant's own: a caller that holds
/// another grant on the same key listing `RetireGrant` draws no permission over a grant
/// that does not list it — "by the grantee principal if the grant allows the RetireGrant
/// operation" (`smithy_query(query="doc",shape="RetireGrant")`) is about THAT grant.
///
/// The rows are the two grants the one caller is the grantee of, attempted while BOTH are
/// held: the one that withholds the operation and the one that lists it.
#[tokio::test]
async fn a_grantee_may_retire_only_the_grant_that_permits_it() {
    let emulator = Emulator::new();
    let account = engine::emulator_account_id();
    let role = "RetireOnlyItsOwnGrant";
    let role_arn = format!("arn:aws:iam::{account}:role/{role}");
    let (session, session_arn) = emulator.assumed_role(role, None).await;
    let (key_id, key_arn) = emulator.key(None).await;

    // The grant that permits this caller to retire it, and a second one on the same key
    // that does not.
    let permitting = emulator
        .ok(
            ACCOUNT_KEY,
            "CreateGrant",
            &json!({"KeyId": key_id, "GranteePrincipal": role_arn,
                    "Operations": ["Decrypt", "RetireGrant"]}),
        )
        .await;
    let permitted_id = text("setup", &permitting, "GrantId");
    let withheld = emulator
        .ok(
            ACCOUNT_KEY,
            "CreateGrant",
            &json!({"KeyId": key_id, "GranteePrincipal": role_arn,
                    "Operations": ["Decrypt"]}),
        )
        .await;
    let withheld_id = text("setup", &withheld, "GrantId");

    // (case, the grant id, whether the caller may retire it). The grant that withholds the
    // operation is attempted FIRST, while the permitting grant is still held, so the row
    // shows that the other grant's permission does not reach it.
    let rows: Vec<(&str, &str, bool)> = vec![
        ("the grant that does not list RetireGrant", withheld_id.as_str(), false),
        (
            "the grant that lists RetireGrant",
            permitted_id.as_str(),
            true,
        ),
    ];

    for (case, grant_id, allowed) in rows {
        let request = json!({"KeyId": key_arn, "GrantId": grant_id});
        let (status, payload) = emulator.call(&session, OPERATION, &request).await;
        if allowed {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the retire to be served, got {status} with {payload}"
            );
        } else {
            let expected = denial(&session_arn, &key_arn);
            assert_eq!(
                (status, error_code(&payload).as_str()),
                (400, "AccessDeniedException"),
                "case {case:?}: expected HTTP 400 AccessDeniedException, got {status} with \
                 {payload}"
            );
            assert_eq!(
                error_message(&payload),
                expected,
                "case {case:?}: expected {expected:?}, got {payload}"
            );
        }
    }

    // The withheld grant is still there, so its permissions were not withdrawn by the
    // refusal: the key owner can still read it.
    let listed = emulator
        .ok(ACCOUNT_KEY, "ListGrants", &json!({"KeyId": key_id}))
        .await;
    let held: Vec<String> = listed["Grants"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|grant: &Value| text("after the refusal", grant, "GrantId"))
        .collect();
    assert_eq!(
        held,
        vec![withheld_id],
        "expected only the grant that withheld RetireGrant to survive, got {listed}"
    );
}
