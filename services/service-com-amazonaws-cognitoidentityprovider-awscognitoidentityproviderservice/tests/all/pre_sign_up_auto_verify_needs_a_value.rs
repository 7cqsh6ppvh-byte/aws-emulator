// SPDX-License-Identifier: CC0-1.0

//! What a pre-sign-up reply that asks the pool to vouch for a value the registration does not
//! carry leaves the registering operation to answer.
//!
//! RULE: a verified flag records this service's confirmation of the value of its own
//! attribute, so a pre-sign-up function that asks for an attribute to be taken as verified
//! asks the pool to vouch for a value — and there is none to vouch for where the registration
//! stores none. The reply is what asked for the impossible, not the request: the registering
//! operation answers its modelled `InvalidLambdaResponseException` ("Amazon Cognito
//! encounters an invalid Lambda response", this service's model, HTTP 400), stating which
//! flag the reply set and that the registration carried no value for it, and stores no
//! account at all. What the reply asked for is about the REGISTRANT's own registration
//! (`SignUp.ValidationData`: a function "can automatically confirm and verify select users"),
//! so the administrative create drops it and is not refused by it; and a member that vouches
//! for no value — the confirmation bypass — is never about this question.
//!
//! The rows span what the rule generalises over: WHICH verifiable attribute the reply names
//! (`email` and `phone_number`, the two values of `VerifiedAttributeType`), whether the
//! registration submitted a value for it, both of them named at once with only one value
//! submitted (each way round, so the sentence names the attribute that has no value), the
//! bypass asked for alone, and the stage that drops what the reply asked for.
//! Each refused row also asserts the other half: the pool holds no account the refused
//! registration proposed.
//!
//! Every row runs a REAL `python3.12` deployment package through the trigger dispatch, over
//! the fixture the sibling suite `crate::pre_token_generation_overrides` owns, so the reply
//! each row is refused or served for is that function's own return value. Nothing here
//! asserts a value baked into the service: the pool id, the client id and the function ARN
//! all come back from the state the setup calls created.

use serde_json::{json, Value};

use crate::pre_token_generation_overrides::{
    cognito, ok, pool_with_client, router, running_function, GOOD_PASSWORD,
};

/// The modelled error a reply this service cannot act on is reported as.
const INVALID_LAMBDA_RESPONSE: &str = "InvalidLambdaResponseException";

/// A phone number in the E.164 form `phone_number` values take.
const PHONE_NUMBER: &str = "+12065550100";

/// The handler every row runs: it asks for the members the registration's own
/// `ValidationData` named, which is the one place a row states what the reply says.
const ASKING_HANDLER: &str = r#"
ASKABLE = ("autoConfirmUser", "autoVerifyEmail", "autoVerifyPhone")


def lambda_handler(event, context):
    asked = event["request"].get("validationData") or {}
    for member in ASKABLE:
        if asked.get(member) == "yes":
            event["response"][member] = True
    return event
"#;

/// The error code of a Cognito error body (`__type`), without its namespace, and its message.
fn refusal(body: &Value) -> (String, String) {
    (
        body.get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string(),
        body.get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// `ValidationData` as the wire carries it: one `AttributeType` per statement.
fn validation_data(asked: &[&str]) -> Value {
    Value::Array(
        asked
            .iter()
            .map(|member| json!({ "Name": member, "Value": "yes" }))
            .collect(),
    )
}

/// One row: what the reply asks for, which values the registration submits, and what the
/// registering operation then answers.
struct Row {
    case: &'static str,
    /// The response members the function sets.
    asked: &'static [&'static str],
    /// The attributes the registration submits.
    submitted: &'static [(&'static str, &'static str)],
    /// Whether the registration is the ADMINISTRATIVE create, which drops what the reply
    /// asked for.
    administrative: bool,
    /// Whether the account is stored at all.
    served: bool,
    /// The message the refusal states, for a row that is refused.
    refused_with: &'static str,
}

/// The message a reply asking the pool to vouch for an unset value is refused with: Amazon
/// Cognito states which flag the reply set and that the registration carried no value for it,
/// in text that is fixed per attribute — written out here rather than built from the service's
/// own helper, so the wording has something to be wrong about.
const EMAIL_AUTO_VERIFY_UNSET: &str =
    "Email auto verified was set to true, but no email was provided during signup.";
const PHONE_AUTO_VERIFY_UNSET: &str =
    "Phone number auto verified was set to true, but no phone number was provided during \
     signup.";

/// RULE: a reply asking for an attribute the registration stores no value for registers
/// nobody and is reported as an invalid Lambda response.
#[tokio::test]
async fn a_reply_verifying_an_unset_attribute_registers_nobody() {
    let router = router();
    let function = running_function(&router, "pre-sign-up-auto-verify", ASKING_HANDLER).await;
    let (user_pool_id, client_id) = pool_with_client(
        &router,
        "auto-verify",
        json!({ "PreSignUp": function }),
    )
    .await;

    let rows: &[Row] = &[
        Row {
            case: "a reply verifying the email of a registration carrying none",
            asked: &["autoVerifyEmail"],
            submitted: &[],
            administrative: false,
            served: false,
            refused_with: EMAIL_AUTO_VERIFY_UNSET,
        },
        Row {
            case: "a reply verifying the email of a registration carrying one",
            asked: &["autoVerifyEmail"],
            submitted: &[("email", "registrant@example.test")],
            administrative: false,
            served: true,
            refused_with: "",
        },
        Row {
            case: "a reply verifying the phone number of a registration carrying none",
            asked: &["autoVerifyPhone"],
            submitted: &[],
            administrative: false,
            served: false,
            refused_with: PHONE_AUTO_VERIFY_UNSET,
        },
        Row {
            case: "a reply verifying the phone number of a registration carrying one",
            asked: &["autoVerifyPhone"],
            submitted: &[("phone_number", PHONE_NUMBER)],
            administrative: false,
            served: true,
            refused_with: "",
        },
        Row {
            case: "a reply verifying both values where only the email was submitted",
            asked: &["autoVerifyEmail", "autoVerifyPhone"],
            submitted: &[("email", "half@example.test")],
            administrative: false,
            served: false,
            refused_with: PHONE_AUTO_VERIFY_UNSET,
        },
        Row {
            case: "a reply verifying both values where only the phone number was submitted",
            asked: &["autoVerifyEmail", "autoVerifyPhone"],
            submitted: &[("phone_number", PHONE_NUMBER)],
            administrative: false,
            served: false,
            refused_with: EMAIL_AUTO_VERIFY_UNSET,
        },
        Row {
            case: "a reply verifying both values where both were submitted",
            asked: &["autoVerifyEmail", "autoVerifyPhone"],
            submitted: &[
                ("email", "both@example.test"),
                ("phone_number", PHONE_NUMBER),
            ],
            administrative: false,
            served: true,
            refused_with: "",
        },
        Row {
            case: "a reply bypassing the confirmation alone, which vouches for no value",
            asked: &["autoConfirmUser"],
            submitted: &[],
            administrative: false,
            served: true,
            refused_with: "",
        },
        Row {
            case: "the administrative create, which drops what the reply asked for",
            asked: &["autoVerifyEmail"],
            submitted: &[],
            administrative: true,
            served: true,
            refused_with: "",
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let username = format!("registrant{index}");
        let attributes: Vec<Value> = row
            .submitted
            .iter()
            .map(|(name, value)| json!({ "Name": name, "Value": value }))
            .collect();
        let request = if row.administrative {
            json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "MessageAction": "SUPPRESS",
                "UserAttributes": attributes,
                "ValidationData": validation_data(row.asked),
            })
        } else {
            json!({
                "ClientId": client_id,
                "Username": username,
                "Password": GOOD_PASSWORD,
                "UserAttributes": attributes,
                "ValidationData": validation_data(row.asked),
            })
        };
        let operation = if row.administrative {
            "AdminCreateUser"
        } else {
            "SignUp"
        };
        let (status, answered) = cognito(&router, operation, &request).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the registration to be served, got {status} with \
                 {answered}"
            );
        } else {
            let (code, message) = refusal(&answered);
            assert_eq!(
                (status, code.as_str()),
                (400, INVALID_LAMBDA_RESPONSE),
                "case {case:?}: expected the reply to be reported as one this service cannot \
                 act on, got {status} {code:?} with {answered}"
            );
            assert_eq!(
                message, row.refused_with,
                "case {case:?}: expected the refusal to state the rule the reply broke, got \
                 {message:?}"
            );
        }

        // The other half: a refused registration stored no account, and a served one is
        // readable with the flags the reply asked for.
        let (status, read) = cognito(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": user_pool_id, "Username": username }),
        )
        .await;
        let held = status == 200;
        assert_eq!(
            held, row.served,
            "case {case:?}: expected the pool to hold the account={}, got {status} with {read}",
            row.served
        );
    }

    // A served registration's flags are the ones the reply asked for, read back from the
    // stored account: the rule refuses a reply that vouches for nothing and applies one that
    // vouches for a value.
    let case = "the flags of a registration whose reply verified a submitted value";
    let username = "flagged-registrant";
    ok(
        &router,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "UserAttributes": [
                { "Name": "email", "Value": "flagged@example.test" },
                { "Name": "phone_number", "Value": PHONE_NUMBER },
            ],
            "ValidationData": validation_data(&["autoVerifyEmail", "autoVerifyPhone"]),
        }),
    )
    .await;
    let read = ok(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    for flag in ["email_verified", "phone_number_verified"] {
        let stored = read["UserAttributes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|attribute| attribute["Name"] == json!(flag))
            .and_then(|attribute| attribute["Value"].as_str())
            .map(str::to_string);
        assert_eq!(
            stored.as_deref(),
            Some("true"),
            "case {case:?}: expected {flag} to vouch for the submitted value, got {read}"
        );
    }
}
