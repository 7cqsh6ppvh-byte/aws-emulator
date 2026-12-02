// SPDX-License-Identifier: CC0-1.0

//! Which STS operations a TEMPORARY credential may call, and how each refusal is worded.
//!
//! Two rules, each asserted over a table that spans the class it generalises over rather
//! than one recorded request:
//!
//! * an STS operation that only REPORTS — the account an access key id belongs to, who the
//!   calling credential speaks for, the decision behind an encoded authorization message —
//!   vends no credential and so states no requirement on the credential class that asked:
//!   it is served to a long-term key and to every kind of session alike. Only the
//!   operations that VEND a credential are decided by the caller's class, and such a
//!   refusal names the operation: "Cannot call `<operation>` with session credentials";
//! * a federated-user session may not assume a role at all, and that refusal is about WHO
//!   the caller is — "Roles may not be assumed by federated users" — not about the
//!   credential being temporary, which an assumed-role session chaining into another role
//!   disproves.
//!
//! Every call goes over the awsQuery wire through the same `MultiServiceRouter` the
//! emulator serves with, signed (in the routing sense) with the credential under test.

use std::time::SystemTime;

use service_com_amazonaws_sts_awssecuritytokenservicev20110615 as sts;
use smithy_server_runtime::MultiServiceRouter;
use sts::state::{
    AuthorizationDecision, ComAmazonawsStsAwssecuritytokenservicev20110615State as StsState,
};

use super::sts_sessions::{
    call, element, emulator, emulator_account, member, seed_demo_role, LONG_TERM_KEY,
};

/// One request's awsQuery parameters: the member names and the values they carry.
type Params = Vec<(&'static str, String)>;

/// The three classes of temporary credential this service vends, each minted the way a
/// client mints it: the case, and the access key id of the session.
async fn sessions(router: &MultiServiceRouter, role_arn: &str) -> Vec<(&'static str, String)> {
    let mints: [(&'static str, &'static str, Params); 3] = [
        (
            "an assumed-role session",
            "AssumeRole",
            vec![
                ("RoleArn", role_arn.to_string()),
                ("RoleSessionName", "class-probe".to_string()),
            ],
        ),
        ("a GetSessionToken session", "GetSessionToken", vec![]),
        (
            "a GetFederationToken session",
            "GetFederationToken",
            vec![("Name", "broker".to_string())],
        ),
    ];
    let mut minted = Vec::new();
    for (case, action, params) in mints {
        let (status, body) = call(router, LONG_TERM_KEY, action, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fixture {action} must succeed, got {status} {body}"
        );
        minted.push((case, member(case, &body, "AccessKeyId")));
    }
    minted
}

/// An encoded authorization message this account has issued, recorded the way a refused
/// request records the decision behind one, so `DecodeAuthorizationMessage` has something
/// to answer with.
fn issued_message(engine: &std::sync::Arc<engine::InMemoryEngine>) -> String {
    let decided = AuthorizationDecision {
        allowed: false,
        explicit_deny: false,
        principal_id: "AIDASEEDEDPROBE00001".to_string(),
        principal_arn: format!("arn:aws:iam::{}:user/emulator", emulator_account()),
        action: "RunInstances".to_string(),
        resource: "*".to_string(),
        ..AuthorizationDecision::default()
    };
    let state = engine.state::<StsState>();
    let mut state = state.lock();
    sts::state::encode_authorization_message(&mut state, SystemTime::now(), &decided)
}

/// A report is served whatever credential asked for it: every class — a long-term key and
/// each of the three kinds of session this service vends — gets the same 200.
///
/// The `GetAccessKeyInfo` rows differ along what the rule generalises over: the long-term
/// key the sessions were minted with, the caller's OWN session key, another session's key,
/// a long-term `AKIA…` id this account never issued and a temporary `ASIA…` one — and the
/// account reported is the one the key belongs to in every case. (Which account a minted
/// key resolves to is `sts_sessions`' rule; here it is the SERVING that is under test.)
#[tokio::test]
async fn an_sts_report_is_served_to_every_class_of_credential() {
    let (router, engine) = emulator();
    let (role_arn, _role_id) = seed_demo_role(&engine);
    let minted = sessions(&router, &role_arn).await;
    let message = issued_message(&engine);
    let account = emulator_account();

    // (case, the key id asked about) — every row names a value `is_access_key_id` admits,
    // so the answer is an account rather than a refusal.
    let asked_about: Vec<(String, String)> = {
        let mut rows = vec![
            ("the long-term key".to_string(), LONG_TERM_KEY.to_string()),
            // A long-term id of AWS's own shape this account never issued
            // (`GetAccessKeyInfo` documents the `AKIA` prefix).
            (
                "an AKIA… id this account never issued".to_string(),
                "AKIAIOSFODNN7EXAMPLE".to_string(),
            ),
            // The temporary prefix the same documentation names.
            (
                "an ASIA… id this account never issued".to_string(),
                "ASIAABCDEFGHIJKLMNOP".to_string(),
            ),
        ];
        for (case, key) in &minted {
            rows.push((format!("the key of {case}"), key.clone()));
        }
        rows
    };

    // Every class of credential: the long-term key, then each session.
    let mut callers = vec![("a long-term key".to_string(), LONG_TERM_KEY.to_string())];
    callers.extend(
        minted
            .iter()
            .map(|(case, key)| ((*case).to_string(), key.clone())),
    );

    for (caller, caller_key) in &callers {
        for (asked, key_id) in &asked_about {
            let case = format!("{caller} asking GetAccessKeyInfo about {asked}");
            let (status, body) = call(
                &router,
                caller_key,
                "GetAccessKeyInfo",
                &[("AccessKeyId", key_id.clone())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the report served, got {status} {body}"
            );
            assert_eq!(
                member(&case, &body, "Account"),
                account,
                "case {case:?}: expected the owning account, got {body}"
            );
        }

        // The other two reports: who the caller is, and the decision behind a message
        // this account issued.
        let case = format!("{caller} asking GetCallerIdentity");
        let (status, body) = call(&router, caller_key, "GetCallerIdentity", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the report served, got {status} {body}"
        );
        assert_eq!(
            member(&case, &body, "Account"),
            account,
            "case {case:?}: expected the caller's account, got {body}"
        );

        let case = format!("{caller} asking DecodeAuthorizationMessage");
        let (status, body) = call(
            &router,
            caller_key,
            "DecodeAuthorizationMessage",
            &[("EncodedMessage", message.clone())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the report served, got {status} {body}"
        );
        let decoded = member(&case, &body, "DecodedMessage");
        assert!(
            decoded.contains("RunInstances"),
            "case {case:?}: expected the recorded decision decoded, got {decoded}"
        );
    }
}

/// An operation that VENDS a credential is refused to a class its own documentation
/// withholds it from, with the sentence naming the operation; a long-term key gets every
/// one of them served.
///
/// The rows differ along the class of the caller and which vending operation it asks for.
#[tokio::test]
async fn a_vending_operation_a_class_may_not_call_is_refused_naming_the_operation() {
    let (router, engine) = emulator();
    let (role_arn, _role_id) = seed_demo_role(&engine);
    let minted = sessions(&router, &role_arn).await;
    let federation = vec![("Name", "broker".to_string())];

    // (case, the caller's key, the operation, its parameters, served)
    type Probe = (String, String, &'static str, Params, bool);
    let mut probes: Vec<Probe> = vec![
        (
            "a long-term key: GetSessionToken".to_string(),
            LONG_TERM_KEY.to_string(),
            "GetSessionToken",
            vec![],
            true,
        ),
        (
            "a long-term key: GetFederationToken".to_string(),
            LONG_TERM_KEY.to_string(),
            "GetFederationToken",
            federation.clone(),
            true,
        ),
    ];
    for (case, key) in &minted {
        // Both mints "must be called by using the long-term … credentials of an IAM user"
        // (`GetSessionToken` / `GetFederationToken`), so no session may call either.
        probes.push((
            format!("{case}: GetSessionToken"),
            key.clone(),
            "GetSessionToken",
            vec![],
            false,
        ));
        probes.push((
            format!("{case}: GetFederationToken"),
            key.clone(),
            "GetFederationToken",
            federation.clone(),
            false,
        ));
    }

    for (case, key, action, params, served) in probes {
        let (status, body) = call(&router, &key, action, &params).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the mint served, got {status} {body}"
            );
            continue;
        }
        assert_eq!(
            (status, element(&body, "Code").as_deref()),
            (403, Some("AccessDenied")),
            "case {case:?}: expected a 403 AccessDenied, got {status} {body}"
        );
        assert_eq!(
            member(&case, &body, "Message"),
            format!("Cannot call {action} with session credentials"),
            "case {case:?}: expected the operation named, got {body}"
        );
        assert!(
            element(&body, "AccessKeyId").is_none(),
            "case {case:?}: a refused mint must leave no credential, got {body}"
        );
    }
}

/// A federated-user session may not assume a role, and the refusal says so by naming the
/// caller: "Roles may not be assumed by federated users". Every other class is served the
/// assume, which is why the sentence is not the one about session credentials.
///
/// The rows differ along the class of the caller; the federated rows also differ in the
/// role the request names — one the account holds and one it does not — because the
/// refusal is decided by who the caller is, before any role is resolved.
#[tokio::test]
async fn a_federated_session_is_refused_an_assume_by_who_the_caller_is() {
    let (router, engine) = emulator();
    let (role_arn, _role_id) = seed_demo_role(&engine);
    let minted = sessions(&router, &role_arn).await;
    let absent_role = format!("arn:aws:iam::{}:role/held-by-nobody", emulator_account());

    // (case, the caller's key, the role the request names, the Message expected — `None`
    // for a row the assume is served to)
    let mut probes: Vec<(String, String, String, Option<&'static str>)> = vec![(
        "a long-term key".to_string(),
        LONG_TERM_KEY.to_string(),
        role_arn.clone(),
        None,
    )];
    for (case, key) in &minted {
        let federated = *case == "a GetFederationToken session";
        probes.push((
            (*case).to_string(),
            key.clone(),
            role_arn.clone(),
            federated.then_some("Roles may not be assumed by federated users"),
        ));
        if federated {
            probes.push((
                format!("{case}, naming a role the account does not hold"),
                key.clone(),
                absent_role.clone(),
                Some("Roles may not be assumed by federated users"),
            ));
        }
    }

    for (index, (case, key, role, refused_with)) in probes.into_iter().enumerate() {
        let params = vec![
            ("RoleArn", role),
            ("RoleSessionName", format!("assume-{index}")),
        ];
        let (status, body) = call(&router, &key, "AssumeRole", &params).await;
        let Some(expected) = refused_with else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the assume served, got {status} {body}"
            );
            continue;
        };
        assert_eq!(
            (status, element(&body, "Code").as_deref()),
            (403, Some("AccessDenied")),
            "case {case:?}: expected a 403 AccessDenied, got {status} {body}"
        );
        assert_eq!(
            member(&case, &body, "Message"),
            expected,
            "case {case:?}: expected the federated caller named, got {body}"
        );
        assert!(
            element(&body, "AccessKeyId").is_none(),
            "case {case:?}: a refused assume must leave no credential, got {body}"
        );
    }
}
