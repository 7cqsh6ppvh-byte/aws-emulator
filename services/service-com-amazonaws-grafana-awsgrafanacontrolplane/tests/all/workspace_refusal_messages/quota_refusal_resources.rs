// SPDX-License-Identifier: CC0-1.0

//! WHICH RESOURCE a quota refusal of this service names, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: `ServiceQuotaExceededException$resourceId` is "The ID of the
//! resource that is associated with the error" and `$resourceType` "The type of the
//! resource that is associated with the error"
//! (`smithy_query(query="shape",shape="ServiceQuotaExceededException")`), so the two
//! members describe ONE resource: whichever quota a request would exceed, the refusal
//! reports the id of the resource that HOLDS that quota together with the type naming that
//! resource's own kind — an account id under the account type, a workspace id under the
//! workspace type, a service-account id under the service-account type — never an id of
//! one kind under the type of another.
//!
//! The table spans what the rule generalises over: the quota (every bound this service
//! refuses a create at), and with it the KIND of resource that holds it (the account, a
//! workspace, a service account) and the form that kind's ids take.
//!
//! It is a CHILD module of `workspace_refusal_messages` rather than a suite of its own
//! because this crate still declares each suite by hand in `tests/all.rs`, which a fix may
//! not edit; a module declared from a declared suite needs no entry there, and keeps the
//! same place once the crate adopts the `automod` layout. It shares that suite's
//! `emulator`, `call` and `Answer`, so a refusal is read the same way here as there.

use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    API_KEY_QUOTA, SERVICE_ACCOUNT_QUOTA, SERVICE_ACCOUNT_TOKEN_QUOTA, WORKSPACE_QUOTA,
};
use smithy_server_runtime::MultiServiceRouter;

use super::{active_workspace, call, create, emulator, service_managed_create, Answer};

/// The modelled error a request past a quota draws, and the status its `@httpError`
/// publishes: `ServiceQuotaExceededException`, HTTP 402.
const QUOTA_EXCEEDED: &str = "ServiceQuotaExceededException";
const QUOTA_EXCEEDED_STATUS: u16 = 402;

/// The `serviceCode` every refusal of this service carries: its `sigv4Name` /
/// `arnNamespace` (`smithy_query(query="service_info")`), the code this service's quotas
/// are published under.
const SERVICE_CODE: &str = "grafana";

/// The kinds of resource a refusal of this service names in `resourceType`.
///
/// Each kind's ids have their own form, which is what tells an id of one kind from an id of
/// another:
///
/// * a workspace id satisfies `WorkspaceDescription$id`'s `@pattern("^g-[0-9a-f]{10}$")`
///   (`smithy_query(query="shape",shape="WorkspaceDescription")`);
/// * a service-account id is a positive integer rendered as a string — Grafana identifies a
///   service account by one, and `ServiceAccountSummary$id` is a plain `String`
///   (`smithy_query(query="shape",shape="ServiceAccountSummary")`);
/// * an AWS account id is twelve decimal digits.
const WORKSPACE_KIND: &str = "Workspace";
const SERVICE_ACCOUNT_KIND: &str = "ServiceAccount";
const ACCOUNT_KIND: &str = "Account";
const KINDS: [&str; 3] = [WORKSPACE_KIND, SERVICE_ACCOUNT_KIND, ACCOUNT_KIND];

/// True when `value` is formed as an id of `kind`, by that kind's own form above.
fn names_a(kind: &str, value: &str) -> bool {
    match kind {
        WORKSPACE_KIND => {
            value.len() == "g-0123456789".len()
                && value.starts_with("g-")
                && value[2..]
                    .chars()
                    .all(|digit| digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase())
        }
        SERVICE_ACCOUNT_KIND => value
            .parse::<u64>()
            .is_ok_and(|number| number > 0 && number.to_string() == value),
        ACCOUNT_KIND => value.len() == 12 && value.chars().all(|digit| digit.is_ascii_digit()),
        other => panic!("{other:?} is not a resource kind this service names"),
    }
}

/// THE RULE, asserted on one refusal: the 402 reports the holder of the exhausted quota —
/// its id under its own kind — and no id of one kind under the type of another.
fn assert_names_the_holder(case: &str, answer: &Answer, holder_id: &str, kind: &str) {
    assert_eq!(
        answer.status, QUOTA_EXCEEDED_STATUS,
        "case {case:?}: expected HTTP {QUOTA_EXCEEDED_STATUS}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        QUOTA_EXCEEDED,
        "case {case:?}: expected {QUOTA_EXCEEDED}, got {:?}",
        answer.body
    );

    let reported_type = answer.body["resourceType"].as_str().unwrap_or_default();
    let reported_id = answer.body["resourceId"].as_str().unwrap_or_default();
    assert_eq!(
        reported_type, kind,
        "case {case:?}: the quota is held by a {kind}, so resourceType must name one, got \
         {reported_type:?}"
    );
    assert_eq!(
        reported_id, holder_id,
        "case {case:?}: resourceId must name the {kind} that reached the quota ({holder_id}), \
         got {reported_id:?}"
    );
    assert!(
        names_a(reported_type, reported_id),
        "case {case:?}: resourceId {reported_id:?} is not formed as an id of the \
         {reported_type:?} it is reported under"
    );
    for other in KINDS {
        assert!(
            other == reported_type || !names_a(other, reported_id),
            "case {case:?}: resourceId {reported_id:?} is formed as an id of {other:?}, not of \
             the {reported_type:?} it is reported under"
        );
    }

    assert_eq!(
        answer.body["serviceCode"].as_str().unwrap_or_default(),
        SERVICE_CODE,
        "case {case:?}: expected serviceCode {SERVICE_CODE:?}, got {:?}",
        answer.body
    );
    assert!(
        !answer.body["quotaCode"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "case {case:?}: the refusal must name the quota that was exceeded, got {:?}",
        answer.body
    );
}

/// The `quotaCode` a refusal carries.
fn quota_code(answer: &Answer) -> String {
    answer.body["quotaCode"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn create_key(router: &MultiServiceRouter, workspace_id: &str, name: &str) -> Answer {
    call(
        router,
        "POST",
        &format!("/workspaces/{workspace_id}/apikeys"),
        Some(json!({"keyName": name, "keyRole": "VIEWER", "secondsToLive": 3_600})),
    )
    .await
}

async fn create_service_account(
    router: &MultiServiceRouter,
    workspace_id: &str,
    name: &str,
) -> Answer {
    call(
        router,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts"),
        Some(json!({"name": name, "grafanaRole": "VIEWER"})),
    )
    .await
}

async fn create_token(
    router: &MultiServiceRouter,
    workspace_id: &str,
    account_id: &str,
    name: &str,
) -> Answer {
    call(
        router,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
        Some(json!({"name": name, "secondsToLive": 3_600})),
    )
    .await
}

/// The id a create answered, read off `pointer`.
fn id_at(answer: &Answer, pointer: &str) -> String {
    answer
        .body
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the fixture create must answer an id at {pointer}: {:?}", answer.body))
        .to_string()
}

/// THE RULE on the quota measured over the whole ACCOUNT: the account is what holds the
/// bound on workspaces, so the refusal reports the account's id under the account type —
/// not under the type of the workspace the request asked for, which no account id could be
/// an id of.
#[tokio::test]
async fn the_workspace_quota_refusal_names_the_account_that_holds_it() {
    let router = emulator();
    for index in 0..WORKSPACE_QUOTA {
        let accepted = create(&router, service_managed_create()).await;
        assert_eq!(
            accepted.status, 202,
            "create {index} of {WORKSPACE_QUOTA} is inside the quota and must be accepted, \
             got {} with {:?}",
            accepted.status, accepted.body
        );
    }

    let refused = create(&router, service_managed_create()).await;
    let account = ::engine::emulator_account_id().to_string();
    assert_names_the_holder(
        "workspaces of one account",
        &refused,
        &account,
        ACCOUNT_KIND,
    );
    assert!(
        refused.message().contains(&WORKSPACE_QUOTA.to_string()),
        "the refusal must state the bound that was reached, got {:?}",
        refused.message()
    );
}

/// Which bound a case drives to its limit — one row per quota this service refuses a
/// create at below the account-wide one, each held by a different KIND of resource.
#[derive(Clone, Copy, Debug)]
enum Bounded {
    /// The API keys of one workspace: the workspace holds the bound.
    ApiKeysOfOneWorkspace,
    /// The service accounts of one workspace: the workspace holds the bound.
    ServiceAccountsOfOneWorkspace,
    /// The tokens of one service account: the service account holds the bound.
    TokensOfOneServiceAccount,
}

/// THE RULE on every quota held by a resource INSIDE the account: each refusal reports the
/// resource that holds the exhausted quota under that resource's own kind, so a client
/// reading the pair is told the kind of the id it is given.
#[tokio::test]
async fn every_sub_resource_quota_refusal_names_the_resource_that_holds_it() {
    let mut codes: Vec<(String, String)> = Vec::new();

    for bounded in [
        Bounded::ApiKeysOfOneWorkspace,
        Bounded::ServiceAccountsOfOneWorkspace,
        Bounded::TokensOfOneServiceAccount,
    ] {
        let router = emulator();
        let workspace_id = active_workspace(&router, service_managed_create()).await;
        let case = format!("{bounded:?}");

        let (refused, holder, kind) = match bounded {
            Bounded::ApiKeysOfOneWorkspace => {
                for index in 0..API_KEY_QUOTA {
                    let accepted = create_key(&router, &workspace_id, &format!("key-{index}")).await;
                    assert_eq!(
                        accepted.status, 200,
                        "case {case:?}: create {index} of {API_KEY_QUOTA} must be accepted, got \
                         {} with {:?}",
                        accepted.status, accepted.body
                    );
                }
                let refused = create_key(&router, &workspace_id, "one-too-many").await;
                (refused, workspace_id.clone(), WORKSPACE_KIND)
            }
            Bounded::ServiceAccountsOfOneWorkspace => {
                for index in 0..SERVICE_ACCOUNT_QUOTA {
                    let accepted =
                        create_service_account(&router, &workspace_id, &format!("sa-{index}")).await;
                    assert_eq!(
                        accepted.status, 200,
                        "case {case:?}: create {index} of {SERVICE_ACCOUNT_QUOTA} must be \
                         accepted, got {} with {:?}",
                        accepted.status, accepted.body
                    );
                }
                let refused = create_service_account(&router, &workspace_id, "one-too-many").await;
                (refused, workspace_id.clone(), WORKSPACE_KIND)
            }
            Bounded::TokensOfOneServiceAccount => {
                let created = create_service_account(&router, &workspace_id, "automation").await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: the service account this case needs must be created, got {} \
                     with {:?}",
                    created.status, created.body
                );
                let account_id = id_at(&created, "/id");
                for index in 0..SERVICE_ACCOUNT_TOKEN_QUOTA {
                    let accepted =
                        create_token(&router, &workspace_id, &account_id, &format!("t-{index}"))
                            .await;
                    assert_eq!(
                        accepted.status, 200,
                        "case {case:?}: create {index} of {SERVICE_ACCOUNT_TOKEN_QUOTA} must be \
                         accepted, got {} with {:?}",
                        accepted.status, accepted.body
                    );
                }
                let refused =
                    create_token(&router, &workspace_id, &account_id, "one-too-many").await;
                (refused, account_id, SERVICE_ACCOUNT_KIND)
            }
        };

        assert_names_the_holder(&case, &refused, &holder, kind);
        codes.push((case, quota_code(&refused)));
    }

    // A quota code names the quota it bounds, so two different quotas cannot answer with
    // the same one.
    for (case, code) in &codes {
        assert_eq!(
            codes
                .iter()
                .filter(|(_, other)| other == code)
                .count(),
            1,
            "case {case:?}: {code:?} is reported for more than one quota, got {codes:?}"
        );
    }
}
