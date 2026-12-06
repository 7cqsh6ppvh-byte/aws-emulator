// SPDX-License-Identifier: CC0-1.0

//! The VENDOR every action and every condition key of an IAM policy document is prefaced by
//! — end to end over the awsQuery wire.
//!
//! The rule under test: **every operation that stores an IAM policy document requires each
//! action its statements name, and each condition key those statements hold a grant under,
//! to be prefaced by the service vendor whose action or key it is** (`scheduler:ListSchedules`,
//! `aws:SourceIp`), with the wildcard `*` admitted where an action is named. A document
//! naming a bare operation name describes the action of no service at all, so it is refused
//! with the modelled `MalformedPolicyDocumentException` (awsQuery code
//! `MalformedPolicyDocument`, HTTP 400) and AWS's fixed sentence for the clause, and NOTHING
//! is stored: the entity's policy listing does not name it and the read of it is not found.
//!
//! SOURCE for the published form: the "IAM JSON policy elements: Action" reference — "the
//! `Action` element describes the specific action or actions that will be allowed or denied
//! … you specify a value using a service namespace as an action prefix (`iam`, `ec2`, `sqs`,
//! `sns`, `s3`, etc.) followed by the name of the action", and a condition key is named the
//! same way (`aws:CurrentTime`, `s3:prefix`). The rows below are written against that
//! reference rather than against any one request: they differ along which element carries
//! the offending value (either action spelling, or a condition key), the form that element
//! takes (a string or a list), which position in that list or in a two-statement document
//! the value sits at, and which vendor spelling prefaces an accepted value.
//!
//! Every call goes over the wire IAM speaks, through the `MultiServiceRouter` harness
//! `tests/all/user_lifecycle.rs` owns, so what is asserted is the HTTP behaviour of a
//! PERSISTED (or refused) write rather than a handler called directly.

use smithy_server_runtime::MultiServiceRouter;

use crate::user_lifecycle::{account_id, call, document_element, element, elements, error_code, router};

/// The awsQuery error code the model fixes for `MalformedPolicyDocumentException`
/// (`awsQueryError` on the error shape), which is what a client branches on.
const MALFORMED: &str = "MalformedPolicyDocument";

/// The awsQuery error code a read of an entity that does not exist answers with — what a
/// refused write must leave behind.
const NO_SUCH_ENTITY: &str = "NoSuchEntity";

/// The sentence AWS words this clause with: entirely fixed text, naming nothing of the
/// submitted document.
const UNPREFACED: &str = "Actions/Conditions must be prefaced by a vendor, e.g., iam, sdb, ec2, etc.";

/// A trust policy every statement of which the language defines: each role here needs one,
/// and it is only the TARGET of the identity writes below.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"scheduler.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The role, user and group the identity policies below are written on.
const ROLE_NAME: &str = "vendor-prefix-role";
const USER_NAME: &str = "vendor-prefix-user";
const GROUP_NAME: &str = "vendor-prefix-group";

/// Documents naming an action, or holding a condition under a key, that is prefaced by no
/// vendor: `(the case, the document)`.
const UNPREFACED_DOCUMENTS: &[(&str, &str)] = &[
    (
        "a bare operation name",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"ListSchedules","Resource":"arn:aws:scheduler:*:*:schedule/*/*"}]}"#,
    ),
    (
        "the second value of an action list",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["scheduler:ListSchedules","GetSchedule"],"Resource":"*"}]}"#,
    ),
    (
        "a bare name in the complement spelling",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Deny","NotAction":"ListSchedules","Resource":"*"}]}"#,
    ),
    (
        "the second statement's action",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"scheduler:ListSchedules","Resource":"*"},{"Effect":"Allow","Action":"GetSchedule","Resource":"*"}]}"#,
    ),
    (
        "a single statement object naming a bare action",
        r#"{"Version":"2012-10-17","Statement":{"Effect":"Allow","Action":"ListSchedules","Resource":"*"}}"#,
    ),
    (
        "an action prefaced by nothing at all",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":":ListSchedules","Resource":"*"}]}"#,
    ),
    (
        "a condition key naming no vendor",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"scheduler:ListSchedules","Resource":"*","Condition":{"StringEquals":{"PrincipalTag/team":"ops"}}}]}"#,
    ),
    (
        "the second key of a condition operator",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"scheduler:ListSchedules","Resource":"*","Condition":{"StringEquals":{"aws:PrincipalTag/team":"ops","PrincipalTag/squad":"blue"}}}]}"#,
    ),
];

/// Documents whose every action and condition key IS prefaced by a vendor, in each form the
/// language admits — what keeps the refusals above from being a blanket refusal.
const PREFACED_DOCUMENTS: &[(&str, &str)] = &[
    (
        "the action of the service the grant is about",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"scheduler:ListSchedules","Resource":"arn:aws:scheduler:*:*:schedule/*/*"}]}"#,
    ),
    (
        "the same action name under another vendor",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"events:ListSchedules","Resource":"arn:aws:scheduler:*:*:schedule/*/*"}]}"#,
    ),
    (
        "the wildcard that names every action",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"}]}"#,
    ),
    (
        "a hyphenated vendor and an action wildcard",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3-object-lambda:Get*","Resource":"*"}]}"#,
    ),
    (
        "a vendor carrying a digit, in both action spellings",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Deny","NotAction":["s3:GetObject","ec2:DescribeInstances"],"Resource":"*"}]}"#,
    ),
    (
        "a vendor spelled in another case",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"KMS:Decrypt","Resource":"*"}]}"#,
    ),
    (
        "a vendor carrying the wildcard the language admits",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"ssm-*:Get*","Resource":"*"}]}"#,
    ),
    (
        "a condition key prefaced by a federated identity provider",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"scheduler:ListSchedules","Resource":"*","Condition":{"StringEquals":{"accounts.google.com:aud":"audience-0"}}}]}"#,
    ),
    (
        "a condition key prefaced by its vendor",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"scheduler:ListSchedules","Resource":"*","Condition":{"StringEquals":{"aws:PrincipalTag/team":"ops"},"IpAddress":{"aws:SourceIp":"10.0.0.0/8"}}}]}"#,
    ),
];

/// A managed policy ARN is `arn:aws:iam::<account>:policy<path><name>` — IAM is global, so
/// the region segment is EMPTY.
fn policy_arn(policy_name: &str) -> String {
    format!("arn:aws:iam::{}:policy/{policy_name}", account_id())
}

/// Create the role, user and group the inline writes below are addressed to.
async fn with_entities() -> MultiServiceRouter {
    let router = router();
    for (action, params) in [
        (
            "CreateRole",
            vec![
                ("RoleName", ROLE_NAME),
                ("AssumeRolePolicyDocument", TRUST_POLICY),
            ],
        ),
        ("CreateUser", vec![("UserName", USER_NAME)]),
        ("CreateGroup", vec![("GroupName", GROUP_NAME)]),
    ] {
        let (status, body) = call(&router, action, &params).await;
        assert_eq!(
            status, 200,
            "the fixture {action} must succeed, got {status}: {body}"
        );
    }
    router
}

/// The three inline-policy write paths, each with the read and the listing that report what
/// it embedded: `(the write, the read, the listing, the entity member, the entity's name)`.
const INLINE_PATHS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "PutRolePolicy",
        "GetRolePolicy",
        "ListRolePolicies",
        "RoleName",
        ROLE_NAME,
    ),
    (
        "PutUserPolicy",
        "GetUserPolicy",
        "ListUserPolicies",
        "UserName",
        USER_NAME,
    ),
    (
        "PutGroupPolicy",
        "GetGroupPolicy",
        "ListGroupPolicies",
        "GroupName",
        GROUP_NAME,
    ),
];

/// Every inline-policy write refuses a document whose action or condition key names no
/// vendor, words the refusal with the clause's fixed sentence, and embeds nothing a later
/// caller can read or list.
#[tokio::test]
async fn an_inline_policy_write_refuses_an_action_that_names_no_vendor() {
    let router = with_entities().await;
    for (write, read, listing, member, entity) in INLINE_PATHS {
        for (index, (case, document)) in UNPREFACED_DOCUMENTS.iter().enumerate() {
            let policy_name = format!("unprefaced-{index:02}");
            let (status, body) = call(
                &router,
                write,
                &[
                    (member, entity),
                    ("PolicyName", policy_name.as_str()),
                    ("PolicyDocument", document),
                ],
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?} on {write}: expected HTTP 400 for {document:?}, got {status}: {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, MALFORMED,
                "case {case:?} on {write}: expected the modelled awsQuery code {MALFORMED}, got {code:?}: {body}"
            );
            let message = element(&body, "Message");
            assert_eq!(
                message, UNPREFACED,
                "case {case:?} on {write}: expected the refusal worded {UNPREFACED:?}, got {message:?}"
            );
            // Nothing a later caller can read or list was embedded by the refused write.
            let (read_status, read_body) = call(
                &router,
                read,
                &[(member, entity), ("PolicyName", policy_name.as_str())],
            )
            .await;
            assert_eq!(
                read_status, 404,
                "case {case:?} on {write}: a refused write must embed nothing, got {read_status}: {read_body}"
            );
            let read_code = error_code(&read_body);
            assert_eq!(
                read_code, NO_SUCH_ENTITY,
                "case {case:?} on {write}: expected {NO_SUCH_ENTITY} from {read}, got {read_code:?}"
            );
            let (list_status, list_body) = call(&router, listing, &[(member, entity)]).await;
            assert_eq!(
                list_status, 200,
                "case {case:?} on {write}: {listing} must succeed, got {list_status}: {list_body}"
            );
            let names = elements(&list_body, "member");
            assert!(
                !names.contains(&policy_name),
                "case {case:?} on {write}: {listing} must not name the refused {policy_name:?}, got {names:?}"
            );
        }
    }
}

/// A document whose every action and condition key names its vendor is embedded by each
/// inline write and is then reported by the read and by the listing of that entity's
/// policies.
#[tokio::test]
async fn an_inline_policy_write_stores_an_action_prefaced_by_its_vendor() {
    let router = with_entities().await;
    for (write, read, listing, member, entity) in INLINE_PATHS {
        for (index, (case, document)) in PREFACED_DOCUMENTS.iter().enumerate() {
            let policy_name = format!("prefaced-{index:02}");
            let (status, body) = call(
                &router,
                write,
                &[
                    (member, entity),
                    ("PolicyName", policy_name.as_str()),
                    ("PolicyDocument", document),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?} on {write}: expected HTTP 200 for {document:?}, got {status}: {body}"
            );
            let (read_status, read_body) = call(
                &router,
                read,
                &[(member, entity), ("PolicyName", policy_name.as_str())],
            )
            .await;
            assert_eq!(
                read_status, 200,
                "case {case:?} on {write}: the embedded policy must be readable, got {read_status}: {read_body}"
            );
            let (list_status, list_body) = call(&router, listing, &[(member, entity)]).await;
            assert_eq!(
                list_status, 200,
                "case {case:?} on {write}: {listing} must succeed, got {list_status}: {list_body}"
            );
            let names = elements(&list_body, "member");
            assert!(
                names.contains(&policy_name),
                "case {case:?} on {write}: {listing} must name {policy_name:?}, got {names:?}"
            );
        }
    }
}

/// A managed policy's document is an IAM policy document too, so both operations that write
/// one hold it to the same clause: the create is refused and no policy exists, and a new
/// version is refused and the policy keeps the versions it had.
#[tokio::test]
async fn a_managed_policy_write_is_held_to_the_same_clause() {
    let router = router();
    let (status, body) = call(
        &router,
        "CreatePolicy",
        &[
            ("PolicyName", "vendor-prefix-managed"),
            ("PolicyDocument", PREFACED_DOCUMENTS[0].1),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture CreatePolicy must succeed, got {status}: {body}"
    );
    let arn = element(&body, "Arn");

    for (index, (case, document)) in UNPREFACED_DOCUMENTS.iter().enumerate() {
        let policy_name = format!("unprefaced-managed-{index:02}");
        let (status, body) = call(
            &router,
            "CreatePolicy",
            &[
                ("PolicyName", policy_name.as_str()),
                ("PolicyDocument", document),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?} on CreatePolicy: expected HTTP 400 for {document:?}, got {status}: {body}"
        );
        let message = element(&body, "Message");
        assert_eq!(
            message, UNPREFACED,
            "case {case:?} on CreatePolicy: expected the refusal worded {UNPREFACED:?}, got {message:?}"
        );
        let (get_status, got) = call(
            &router,
            "GetPolicy",
            &[("PolicyArn", policy_arn(&policy_name).as_str())],
        )
        .await;
        assert_eq!(
            get_status, 404,
            "case {case:?}: a refused create must persist nothing, got {get_status}: {got}"
        );

        let (version_status, version_body) = call(
            &router,
            "CreatePolicyVersion",
            &[("PolicyArn", arn.as_str()), ("PolicyDocument", document)],
        )
        .await;
        assert_eq!(
            version_status, 400,
            "case {case:?} on CreatePolicyVersion: expected HTTP 400, got {version_status}: {version_body}"
        );
        let version_message = element(&version_body, "Message");
        assert_eq!(
            version_message, UNPREFACED,
            "case {case:?} on CreatePolicyVersion: expected the refusal worded {UNPREFACED:?}, got {version_message:?}"
        );
        let (second_status, second_body) = call(
            &router,
            "GetPolicyVersion",
            &[("PolicyArn", arn.as_str()), ("VersionId", "v2")],
        )
        .await;
        assert_eq!(
            second_status, 404,
            "case {case:?}: a refused version must not be stored, got {second_status}: {second_body}"
        );
    }

    // The same policy takes a second version whose every action names its vendor, which is
    // what shows the refusals above are the clause and not the write.
    let (status, body) = call(
        &router,
        "CreatePolicyVersion",
        &[
            ("PolicyArn", arn.as_str()),
            ("PolicyDocument", PREFACED_DOCUMENTS[2].1),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "a document whose action names its vendor must be accepted as a new version, got {status}: {body}"
    );
}

/// A role's TRUST policy is an IAM policy document as well, so both operations that write
/// one are held to the clause: the create is refused and no role exists, and the update is
/// refused and the role keeps the document it held.
#[tokio::test]
async fn a_trust_policy_write_is_held_to_the_same_clause() {
    let router = router();
    // A trust document naming a bare action, in the two elements a trust statement names
    // actions and condition keys in.
    let refused_trust: &[(&str, &str)] = &[
        (
            "a bare action",
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"scheduler.amazonaws.com"},"Action":"AssumeRole"}]}"#,
        ),
        (
            "a condition key naming no vendor",
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"scheduler.amazonaws.com"},"Action":"sts:AssumeRole","Condition":{"StringEquals":{"SourceAccount":"000000000000"}}}]}"#,
        ),
    ];

    for (index, (case, document)) in refused_trust.iter().enumerate() {
        let role_name = format!("unprefaced-trust-{index:02}");
        let (status, body) = call(
            &router,
            "CreateRole",
            &[
                ("RoleName", role_name.as_str()),
                ("AssumeRolePolicyDocument", document),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?} on CreateRole: expected HTTP 400 for {document:?}, got {status}: {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, MALFORMED,
            "case {case:?} on CreateRole: expected {MALFORMED}, got {code:?}: {body}"
        );
        let message = element(&body, "Message");
        assert_eq!(
            message, UNPREFACED,
            "case {case:?} on CreateRole: expected the refusal worded {UNPREFACED:?}, got {message:?}"
        );
        let (get_status, got) = call(&router, "GetRole", &[("RoleName", role_name.as_str())]).await;
        assert_eq!(
            get_status, 404,
            "case {case:?}: a refused create must persist nothing, got {get_status}: {got}"
        );
    }

    // A role whose trust document the clause admits, and whose document survives every
    // refused replacement.
    let (status, body) = call(
        &router,
        "CreateRole",
        &[
            ("RoleName", "prefaced-trust"),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture CreateRole must succeed, got {status}: {body}"
    );
    let held = document_element(&body, "AssumeRolePolicyDocument");

    for (case, document) in refused_trust {
        let (status, body) = call(
            &router,
            "UpdateAssumeRolePolicy",
            &[
                ("RoleName", "prefaced-trust"),
                ("PolicyDocument", document),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?} on UpdateAssumeRolePolicy: expected HTTP 400, got {status}: {body}"
        );
        let message = element(&body, "Message");
        assert_eq!(
            message, UNPREFACED,
            "case {case:?} on UpdateAssumeRolePolicy: expected the refusal worded {UNPREFACED:?}, got {message:?}"
        );
        let (get_status, got) = call(&router, "GetRole", &[("RoleName", "prefaced-trust")]).await;
        assert_eq!(
            get_status, 200,
            "case {case:?}: GetRole must succeed, got {get_status}: {got}"
        );
        let after = document_element(&got, "AssumeRolePolicyDocument");
        assert_eq!(
            after, held,
            "case {case:?}: a refused update must leave the document the role held, got {after:?}"
        );
    }
}
