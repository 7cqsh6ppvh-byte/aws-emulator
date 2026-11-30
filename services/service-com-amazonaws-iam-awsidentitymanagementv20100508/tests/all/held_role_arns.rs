// SPDX-License-Identifier: CC0-1.0

//! Which role ARNs this account's IAM REPORTS holding — the reading another service asks
//! before it stores a document naming a role as a principal.
//!
//! The rule under test: a role exists under an ARN when IAM reports a role under it, and IAM
//! reports a role from either of the two records its role report resolves — the account's own
//! record, and the record the owning service keeps provisioned under a name AWS publishes for
//! a service-linked role. The ARN is compared IN FULL, so the same name under another path, in
//! another account, or under no record at all names no role; and a role the account has given
//! up stops being reported the instant `GetRole` stops reporting it.
//!
//! That reading is
//! `ComAmazonawsIamAwsidentitymanagementv20100508State::holds_role_arn`, which this crate
//! publishes for the services that resolve a caller-supplied principal (Amazon S3's
//! `PutBucketPolicy` is the first of them). It is asserted here, in the crate that owns the
//! records, as a table beside `GetRole`'s own answer: every row drives IAM's own operations
//! over the awsQuery wire — the harness `tests/all/user_lifecycle.rs` owns — and then asks the
//! store, so the two readings are shown to agree about one record rather than about two
//! spellings.
//!
//! The rows differ along what the rule generalises over: which record reports the role (the
//! account's own, at IAM's default path and under a path of its own; the one the owning
//! service keeps provisioned, for three different service principals), and which way an ARN
//! names no role (an unheld name, a published service-linked role name at the account root,
//! that name under another service's path, another account's copy of it, a user ARN rather
//! than a role's, and a value that is no ARN at all).

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{account_id, call, element, router_with_engine};

/// The service principals whose service-linked roles this suite names, with the role name AWS
/// publishes for each.
///
/// SOURCE: this crate's own published catalog
/// (`state::published_service_linked_role_name`, asserted per row below), which is where the
/// name AWS publishes for a service principal is recorded.
const PUBLISHED: [(&str, &str); 3] = [
    (
        "reports.backup.amazonaws.com",
        "AWSServiceRoleForBackupReports",
    ),
    ("ecs.amazonaws.com", "AWSServiceRoleForECS"),
    ("autoscaling.amazonaws.com", "AWSServiceRoleForAutoScaling"),
];

/// A trust policy a created role carries: any document the create accepts will do, since what
/// is under test is whether the role is REPORTED, not who may assume it.
fn trust_policy() -> String {
    serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{}:root", account_id())},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// The ARN of a role of this account at `path` (`/` for IAM's default path) under `role_name`.
fn role_arn(path: &str, role_name: &str) -> String {
    format!("arn:aws:iam::{}:role{path}{role_name}", account_id())
}

#[tokio::test]
async fn a_role_arn_either_record_reports_is_held_and_nothing_else_is() {
    let (router, engine) = router_with_engine();

    // The account's OWN records: one at IAM's default path, one under a path of its own.
    // (case, role name, the path the create asks for)
    let created: [(&str, &str, Option<&str>); 2] = [
        ("a role at IAM's default path", "held-default", None),
        (
            "a role under a path of the account's own",
            "held-pathed",
            Some("/delivery/reports/"),
        ),
    ];
    let mut held: Vec<(String, String)> = Vec::new();
    for (case, role_name, path) in created {
        let document = trust_policy();
        let mut params = vec![
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", document.as_str()),
        ];
        if let Some(path) = path {
            params.push(("Path", path));
        }
        let (status, body) = call(&router, "CreateRole", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: creating {role_name:?} must succeed, got {status}: {body}"
        );
        let arn = element(&body, "Arn");
        assert_eq!(
            arn,
            role_arn(path.unwrap_or("/"), role_name),
            "case {case:?}: the create must report the role's own ARN, got {arn:?}"
        );
        held.push((case.to_string(), arn));
    }

    // The records the OWNING SERVICE keeps provisioned: no caller created them, and the role
    // report resolves them, so they are held too. Each row's ARN is read out of `GetRole`.
    for (service_principal, published_name) in PUBLISHED {
        let catalogued = state::published_service_linked_role_name(service_principal);
        assert_eq!(
            catalogued,
            Some(published_name),
            "case {service_principal:?}: the catalog must publish {published_name:?}, got \
             {catalogued:?}"
        );
        let (status, body) = call(&router, "GetRole", &[("RoleName", published_name)]).await;
        assert_eq!(
            status, 200,
            "case {service_principal:?}: the role report must resolve {published_name:?}, got \
             {status}: {body}"
        );
        let arn = element(&body, "Arn");
        assert_eq!(
            arn,
            role_arn(
                &format!("/aws-service-role/{service_principal}/"),
                published_name
            ),
            "case {service_principal:?}: the report must name it under the service's own path, \
             got {arn:?}"
        );
        held.push((format!("the provisioned role of {service_principal}"), arn));
    }

    let (first_principal, first_published) = PUBLISHED[0];
    // (case, an ARN IAM reports no role under)
    let unheld: [(&str, String); 7] = [
        (
            "a role name the account holds nothing under",
            role_arn("/", "nobody-at-all"),
        ),
        (
            "a published service-linked role name at the account root",
            role_arn("/", first_published),
        ),
        (
            "a published name under another service's path",
            role_arn("/aws-service-role/ecs.amazonaws.com/", first_published),
        ),
        (
            "the account's own role name under a path it is not held under",
            role_arn("/elsewhere/", "held-default"),
        ),
        (
            "the same provisioned role in another account",
            format!(
                "arn:aws:iam::111122223333:role/aws-service-role/{first_principal}/\
                 {first_published}"
            ),
        ),
        (
            "a user ARN rather than a role's",
            format!("arn:aws:iam::{}:user/held-default", account_id()),
        ),
        ("a value that is no ARN at all", "held-default".to_string()),
    ];

    let store = state::service_state(&*engine).expect("the IAM store");
    let store = store.lock();
    for (case, arn) in &held {
        assert!(
            store.holds_role_arn(arn),
            "case {case:?}: IAM reports a role under {arn:?}, so it must be held"
        );
    }
    for (case, arn) in &unheld {
        assert!(
            !store.holds_role_arn(arn),
            "case {case:?}: IAM reports no role under {arn:?}, so it must not be held"
        );
    }
}

#[tokio::test]
async fn a_role_the_account_has_given_up_is_held_no_longer() {
    let (router, engine) = router_with_engine();
    let (service_principal, published_name) = PUBLISHED[0];

    // The role the owning service keeps provisioned is reported, so it is held.
    let (status, body) = call(&router, "GetRole", &[("RoleName", published_name)]).await;
    assert_eq!(
        status, 200,
        "the role report must resolve {published_name:?} first, got {status}: {body}"
    );
    let arn = element(&body, "Arn");
    {
        let store = state::service_state(&*engine).expect("the IAM store");
        let store = store.lock();
        assert!(
            store.holds_role_arn(&arn),
            "case {:?}: the provisioned role {arn:?} must be held while it is reported",
            "before the account gives it up"
        );
    }

    // The account asks for that service-linked role to be gone. It holds no record of its own
    // under the name, so the submit itself reports no such entity — and the record the owning
    // service kept provisioned stops resolving, which is what the role report then says.
    let (status, body) = call(
        &router,
        "DeleteServiceLinkedRole",
        &[("RoleName", published_name)],
    )
    .await;
    assert_eq!(
        status, 404,
        "case {:?}: the account holds no service-linked role of its own under \
         {published_name:?}, so the submit must report none, got {status}: {body}",
        "the account gives up a role only the service keeps"
    );
    let (status, body) = call(&router, "GetRole", &[("RoleName", published_name)]).await;
    assert_eq!(
        status, 404,
        "case {service_principal:?}: the role report must report none once the account has \
         given the role up, got {status}: {body}"
    );

    let store = state::service_state(&*engine).expect("the IAM store");
    let store = store.lock();
    assert!(
        !store.holds_role_arn(&arn),
        "case {:?}: a role the report no longer reports must not be held, {arn:?}",
        "after the account gives it up"
    );
}
