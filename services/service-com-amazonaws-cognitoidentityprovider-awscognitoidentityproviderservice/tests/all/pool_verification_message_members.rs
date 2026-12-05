// SPDX-License-Identifier: CC0-1.0

//! A user pool's verification message templates, over the wire, driven through the router
//! exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **the three pool members that carried the verification templates
//! before `VerificationMessageTemplate` did — `SmsVerificationMessage`,
//! `EmailVerificationMessage` and `EmailVerificationSubject`, each "no longer used"
//! (`smithy_query(query="doc",shape="UserPoolType",member="EmailVerificationMessage")`) —
//! address the SAME stored setting as that template's `SmsMessage`, `EmailMessage` and
//! `EmailSubject`, so a write stores one setting whichever position it submits it at and
//! every read of the pool reports BOTH positions with it.** A position the pool holds
//! nothing for is absent from the read rather than invented.
//!
//! The rows span what the rule generalises over: which position a value is submitted at
//! (the template, the legacy member, both, neither), which of the three templates it is,
//! and how many of them one write carries.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// An `EmailMessage` inside `EmailVerificationMessageType`'s `@length` 6..20000 and its
/// pattern, which requires the `{####}` code placeholder
/// (`smithy_query(query="shape",shape="EmailVerificationMessageType")`).
const EMAIL_MESSAGE: &str = "Your code is {####}";

/// A second one, so a case can submit a different value at each position.
const OTHER_EMAIL_MESSAGE: &str = "Please confirm with {####}";

/// An `EmailSubject` inside `EmailVerificationSubjectType`'s `@length` 1..140 and pattern.
const EMAIL_SUBJECT: &str = "Verify your account";

/// A second one.
const OTHER_EMAIL_SUBJECT: &str = "Confirm your email";

/// An `SmsMessage` inside `SmsVerificationMessageType`'s `@length` 6..140 and its `\{####\}`
/// pattern.
const SMS_MESSAGE: &str = "Your code: {####}";

/// One row: the members a create submits, and the value each of the three settings is held
/// with afterwards.
struct Row {
    case: &'static str,
    /// The members the `CreateUserPool` request carries beside its `PoolName`.
    submitted: Value,
    /// The held `SmsMessage`, `EmailMessage` and `EmailSubject`, `None` for a setting the
    /// pool holds nothing for.
    sms_message: Option<&'static str>,
    email_message: Option<&'static str>,
    email_subject: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the templates submitted at the template member",
            submitted: json!({
                "VerificationMessageTemplate": {
                    "EmailMessage": EMAIL_MESSAGE,
                    "EmailSubject": EMAIL_SUBJECT,
                    "SmsMessage": SMS_MESSAGE,
                },
            }),
            sms_message: Some(SMS_MESSAGE),
            email_message: Some(EMAIL_MESSAGE),
            email_subject: Some(EMAIL_SUBJECT),
        },
        Row {
            case: "the same templates submitted at the three legacy members",
            submitted: json!({
                "EmailVerificationMessage": EMAIL_MESSAGE,
                "EmailVerificationSubject": EMAIL_SUBJECT,
                "SmsVerificationMessage": SMS_MESSAGE,
            }),
            sms_message: Some(SMS_MESSAGE),
            email_message: Some(EMAIL_MESSAGE),
            email_subject: Some(EMAIL_SUBJECT),
        },
        Row {
            case: "one legacy member alone",
            submitted: json!({ "EmailVerificationSubject": EMAIL_SUBJECT }),
            sms_message: None,
            email_message: None,
            email_subject: Some(EMAIL_SUBJECT),
        },
        Row {
            case: "one template member alone",
            submitted: json!({
                "VerificationMessageTemplate": { "EmailMessage": EMAIL_MESSAGE },
            }),
            sms_message: None,
            email_message: Some(EMAIL_MESSAGE),
            email_subject: None,
        },
        Row {
            case: "both positions, differing: the template member is the one in use",
            submitted: json!({
                "VerificationMessageTemplate": {
                    "EmailMessage": EMAIL_MESSAGE,
                    "EmailSubject": EMAIL_SUBJECT,
                },
                "EmailVerificationMessage": OTHER_EMAIL_MESSAGE,
                "EmailVerificationSubject": OTHER_EMAIL_SUBJECT,
            }),
            sms_message: None,
            email_message: Some(EMAIL_MESSAGE),
            email_subject: Some(EMAIL_SUBJECT),
        },
        Row {
            case: "a mix of the two positions over different settings",
            submitted: json!({
                "VerificationMessageTemplate": { "EmailSubject": EMAIL_SUBJECT },
                "EmailVerificationMessage": EMAIL_MESSAGE,
                "SmsVerificationMessage": SMS_MESSAGE,
            }),
            sms_message: Some(SMS_MESSAGE),
            email_message: Some(EMAIL_MESSAGE),
            email_subject: Some(EMAIL_SUBJECT),
        },
        Row {
            case: "neither position: the pool holds no template at all",
            submitted: json!({}),
            sms_message: None,
            email_message: None,
            email_subject: None,
        },
    ]
}

/// The pool `user_pool_id` as `DescribeUserPool` reports it.
async fn described(router: &MultiServiceRouter, case: &str, user_pool_id: &str) -> Value {
    let payload = ok(
        router,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await;
    payload
        .get("UserPool")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read must carry a pool: {payload}"))
}

/// What `member` of `pool` is, as a JSON value a row's expectation compares against.
fn member(pool: &Value, path: &[&str]) -> Value {
    let mut at = pool.clone();
    for name in path {
        at = at.get(*name).cloned().unwrap_or(Value::Null);
    }
    at
}

/// Assert every one of the six positions of `pool` against `row`.
fn assert_positions(case: &str, where_read: &str, pool: &Value, row: &Row) {
    // (the legacy member, the template member it mirrors, the held value)
    let positions: [(&str, &str, Option<&str>); 3] = [
        (
            "SmsVerificationMessage",
            "SmsMessage",
            row.sms_message,
        ),
        (
            "EmailVerificationMessage",
            "EmailMessage",
            row.email_message,
        ),
        (
            "EmailVerificationSubject",
            "EmailSubject",
            row.email_subject,
        ),
    ];
    for (legacy, template, held) in positions {
        let expected = match held {
            Some(value) => json!(value),
            None => Value::Null,
        };
        assert_eq!(
            member(pool, &[legacy]),
            expected,
            "case {case:?}: {where_read} must report {legacy} as the held template, got {}",
            member(pool, &[legacy])
        );
        assert_eq!(
            member(pool, &["VerificationMessageTemplate", template]),
            expected,
            "case {case:?}: {where_read} must report VerificationMessageTemplate.{template} \
             as the held template, got {}",
            member(pool, &["VerificationMessageTemplate", template])
        );
    }
}

#[tokio::test]
async fn a_pool_reports_its_verification_templates_at_both_positions() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let mut request = json!({ "PoolName": "verification-template-pool" });
        if let (Some(target), Some(members)) =
            (request.as_object_mut(), row.submitted.as_object())
        {
            for (name, value) in members {
                target.insert(name.clone(), value.clone());
            }
        }
        let created = ok(&router, "CreateUserPool", &request).await["UserPool"].clone();
        let user_pool_id = created["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
            .to_string();

        assert_positions(case, "the create's response", &created, &row);
        let read = described(&router, case, &user_pool_id).await;
        assert_positions(case, "a later DescribeUserPool", &read, &row);
    }
}

#[tokio::test]
async fn an_update_replaces_the_one_setting_from_either_position() {
    let router = router();
    // A pool created with the templates at the template member, then updated through the
    // legacy members: the update replaces the one stored setting, which both positions of
    // every later read report.
    let case = "an update through the legacy members";
    let created = ok(
        &router,
        "CreateUserPool",
        &json!({
            "PoolName": "verification-template-update-pool",
            "VerificationMessageTemplate": {
                "EmailMessage": EMAIL_MESSAGE,
                "EmailSubject": EMAIL_SUBJECT,
            },
        }),
    )
    .await["UserPool"]
        .clone();
    let user_pool_id = created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
        .to_string();

    ok(
        &router,
        "UpdateUserPool",
        &json!({
            "UserPoolId": user_pool_id,
            "EmailVerificationMessage": OTHER_EMAIL_MESSAGE,
            "EmailVerificationSubject": OTHER_EMAIL_SUBJECT,
        }),
    )
    .await;
    let read = described(&router, case, &user_pool_id).await;
    assert_positions(
        case,
        "the read after the update",
        &read,
        &Row {
            case,
            submitted: Value::Null,
            sms_message: None,
            email_message: Some(OTHER_EMAIL_MESSAGE),
            email_subject: Some(OTHER_EMAIL_SUBJECT),
        },
    );
}
