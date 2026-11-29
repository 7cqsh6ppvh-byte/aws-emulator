// SPDX-License-Identifier: CC0-1.0

//! A `LAMBDA` validator's `Content` is read as an ARN when the configuration profile that
//! would carry it is WRITTEN, not only when the validator runs.
//!
//! RULE: a validator of type `LAMBDA` carries "the Amazon Resource Name (ARN) of an Lambda
//! function" (`smithy_query(query="doc",shape="Validator",member="Content")`), so
//! `CreateConfigurationProfile` and `UpdateConfigurationProfile` refuse a request whose
//! `LAMBDA` entry carries no account id — twelve digits — in the ARN field an account id
//! sits in, with `BadRequestException` / HTTP 400 and the message
//! `ARN <content> is invalid due to not containing a twelve digit account ID.`, and store
//! nothing. A `JSON_SCHEMA` entry carries a schema document rather than an ARN, so the rule
//! does not touch it.
//!
//! The rows below span what the rule generalises over: the FORM of the `Content` (a
//! function ARN, a qualified one, one of another partition, text that is no ARN at all, an
//! ARN whose account field is the wrong length, holds non-digits, is empty or is padded),
//! the account it names (this emulator's and another twelve-digit one), the TYPE of the
//! entry it sits in, and the POSITION of the offending entry in a `ValidatorList`
//! (`length 0..2`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::appconfig_workflow::{account, create_application, json_call, router, Answer};

/// The Region the ARNs below name, which is also the Region every request is signed for.
const REGION: &str = "us-east-1";

/// One entry of a profile's `Validators` list.
fn validator(validator_type: &str, content: &str) -> Value {
    json!({ "Type": validator_type, "Content": content })
}

/// The ARN of a Lambda function in `account`, with an optional qualifier — the two forms
/// Lambda publishes a function ARN in (`…:function:<name>` and
/// `…:function:<name>:<qualifier>`).
fn function_arn(partition: &str, region: &str, account: &str, name: &str) -> String {
    format!("arn:{partition}:lambda:{region}:{account}:function:{name}")
}

/// A twelve-digit account that is not the one this emulator serves, so the rule is about the
/// FORM of the account field and not about whose account it names.
const OTHER_ACCOUNT: &str = "111122223333";

/// The JSON Schema text the recorded instance pasted into a `LAMBDA` entry: a `Content`
/// that is no ARN at all, which the rule refuses on the same field as a malformed ARN.
const SCHEMA_TEXT: &str = concat!(
    r#"{"$schema": "http://json-schema.org/draft-07/schema#", "type": "object", "#,
    r#""properties": {"limit": {"type": "integer"}}, "required": ["limit"]}"#
);

/// How AppConfig refuses a `LAMBDA` validator whose `Content` carries no account id. The
/// fixed text is spelled here rather than read from the crate, so a change of wording fails
/// this suite; the variable part is the value the request submitted.
fn expected_message(content: &str) -> String {
    format!("ARN {content} is invalid due to not containing a twelve digit account ID.")
}

/// The `Validators` lists this suite accepts, each with the case it stands for.
fn accepted_rows() -> Vec<(String, Value)> {
    vec![
        (
            "a function ARN of this account".to_string(),
            json!([validator(
                "LAMBDA",
                &function_arn("aws", REGION, account(), "validate")
            )]),
        ),
        (
            "a function ARN of another twelve-digit account".to_string(),
            json!([validator(
                "LAMBDA",
                &function_arn("aws", REGION, OTHER_ACCOUNT, "validate")
            )]),
        ),
        (
            "a function ARN carrying a version qualifier".to_string(),
            json!([validator(
                "LAMBDA",
                &format!("{}:2", function_arn("aws", REGION, account(), "validate"))
            )]),
        ),
        (
            "a function ARN carrying an alias qualifier".to_string(),
            json!([validator(
                "LAMBDA",
                &format!("{}:live", function_arn("aws", REGION, account(), "validate"))
            )]),
        ),
        (
            "a function ARN of another partition".to_string(),
            json!([validator(
                "LAMBDA",
                &function_arn("aws-us-gov", "us-gov-west-1", account(), "validate")
            )]),
        ),
        (
            "a function ARN of a partition-global form, whose Region field is empty"
                .to_string(),
            json!([validator(
                "LAMBDA",
                &function_arn("aws", "", account(), "validate")
            )]),
        ),
        (
            "schema text under a JSON_SCHEMA entry".to_string(),
            json!([validator("JSON_SCHEMA", SCHEMA_TEXT)]),
        ),
        (
            "text that is no ARN under a JSON_SCHEMA entry".to_string(),
            json!([validator("JSON_SCHEMA", "not an ARN at all")]),
        ),
        // The boundary of the rule: the account id is what AppConfig states about this
        // member, so a value carrying one in that field is admitted here and whatever it
        // names is resolved where the validator runs.
        (
            "an account id in the account field of a value that is no ARN".to_string(),
            json!([validator("LAMBDA", &format!("a:b:c:d:{OTHER_ACCOUNT}:e"))]),
        ),
        (
            "a function ARN beside a JSON_SCHEMA entry".to_string(),
            json!([
                validator("JSON_SCHEMA", r#"{"type":"object"}"#),
                validator(
                    "LAMBDA",
                    &function_arn("aws", REGION, account(), "validate")
                ),
            ]),
        ),
        ("no validators at all".to_string(), json!([])),
    ]
}

/// The `Validators` lists this suite refuses, each with the `Content` the refusal must
/// name.
fn refused_rows() -> Vec<(String, Value, String)> {
    // (case, the offending Content) — one entry per form the account field can be broken
    // in, plus the recorded instance's schema text.
    let offenders: Vec<(&str, String)> = vec![
        ("the schema text of the recorded instance", SCHEMA_TEXT.to_string()),
        ("a bare function name", "validate".to_string()),
        ("the empty Content", String::new()),
        (
            "an account field one digit short",
            format!("arn:aws:lambda:{REGION}:11112222333:function:validate"),
        ),
        (
            "an account field one digit long",
            format!("arn:aws:lambda:{REGION}:1111222233334:function:validate"),
        ),
        (
            "an account field carrying non-digits",
            format!("arn:aws:lambda:{REGION}:1111-2222-333:function:validate"),
        ),
        (
            "an empty account field",
            format!("arn:aws:lambda:{REGION}::function:validate"),
        ),
        (
            "twelve digits with a leading space in the account field",
            format!("arn:aws:lambda:{REGION}: 11112222333:function:validate"),
        ),
        (
            "twelve digits in another script in the account field",
            format!("arn:aws:lambda:{REGION}:١١١١٢٢٢٢٣٣٣٣:function:validate"),
        ),
        (
            "an ARN with no account field at all",
            "arn:aws:lambda:function".to_string(),
        ),
        (
            "an account id written where the Region belongs",
            format!("arn:aws:lambda:{}:{REGION}:function:validate", account()),
        ),
    ];

    let mut rows = Vec::new();
    for (case, content) in offenders {
        // The entry on its own.
        rows.push((
            format!("{case}, alone"),
            json!([validator("LAMBDA", &content)]),
            content.clone(),
        ));
        // The same entry in the SECOND position of the list, behind one that is fine: every
        // entry of the list is read, not only the first.
        rows.push((
            format!("{case}, behind a JSON_SCHEMA entry"),
            json!([
                validator("JSON_SCHEMA", r#"{"type":"object"}"#),
                validator("LAMBDA", &content),
            ]),
            content.clone(),
        ));
        // And in the FIRST position, with a well-formed LAMBDA entry behind it.
        rows.push((
            format!("{case}, before a function ARN"),
            json!([
                validator("LAMBDA", &content),
                validator(
                    "LAMBDA",
                    &function_arn("aws", REGION, account(), "validate")
                ),
            ]),
            content,
        ));
    }
    rows
}

/// `POST` a configuration profile.
async fn create_profile(
    router: &MultiServiceRouter,
    application: &str,
    body: &Value,
) -> Answer {
    json_call(
        router,
        "POST",
        &format!("/applications/{application}/configurationprofiles"),
        body,
    )
    .await
}

/// `GET` one configuration profile.
async fn get_profile(router: &MultiServiceRouter, application: &str, id: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("/applications/{application}/configurationprofiles/{id}"),
        &Value::Null,
    )
    .await
}

/// The ids `ListConfigurationProfiles` reports for `application`.
async fn listed_ids(router: &MultiServiceRouter, application: &str, case: &str) -> Vec<String> {
    let listed = json_call(
        router,
        "GET",
        &format!("/applications/{application}/configurationprofiles"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        listed.status,
        200,
        "case {case:?}: ListConfigurationProfiles expected 200, got {} / {}",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    listed.json()["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item["Id"].as_str().map(str::to_string))
        .collect()
}

/// Assert `answer` is the modelled refusal of a validator whose `Content` names no account.
fn assert_refusal(case: &str, answer: &Answer, content: &str) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: expected the modelled 400 refusal, got {} / {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(
        answer.error_code().split('#').next_back(),
        Some("BadRequestException"),
        "case {case:?}: expected BadRequestException, got {}",
        answer.error_code()
    );
    assert_eq!(
        answer.string("Message"),
        Some(expected_message(content)),
        "case {case:?}: expected {:?}, got {:?}",
        expected_message(content),
        answer.string("Message")
    );
}

/// A create whose `LAMBDA` validator names an account is accepted, and the list it carried
/// reads back through `GetConfigurationProfile` exactly as sent.
#[tokio::test]
async fn a_lambda_validator_naming_an_account_is_stored_as_sent() {
    let router = router();
    let application = create_application(&router, "validator-arn-accepted").await;

    for (index, (case, validators)) in accepted_rows().into_iter().enumerate() {
        let case = case.as_str();
        let created = create_profile(
            &router,
            &application,
            &json!({
                "Name": format!("accepted-{index}"),
                "LocationUri": "hosted",
                "Validators": validators,
            }),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: CreateConfigurationProfile expected 201, got {} / {}",
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        let id = created
            .string("Id")
            .unwrap_or_else(|| panic!("case {case:?}: no Id in {}", created.json()));

        // The stored record, read back: an accepted list is persisted verbatim.
        let fetched = get_profile(&router, &application, &id).await;
        assert_eq!(
            fetched.status,
            200,
            "case {case:?}: GetConfigurationProfile expected 200, got {} / {}",
            fetched.status,
            String::from_utf8_lossy(&fetched.body)
        );
        let expected = validators.as_array().cloned().unwrap_or_default();
        let read = fetched.json()["Validators"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            read, expected,
            "case {case:?}: expected the validators as sent, got {read:?}"
        );
    }
}

/// A create whose `LAMBDA` validator carries no account id is refused, and no profile is
/// left behind.
#[tokio::test]
async fn a_lambda_validator_without_an_account_refuses_the_create() {
    let router = router();
    let application = create_application(&router, "validator-arn-refused").await;

    // One profile the application already holds, so a refused create is visible as a
    // listing that did not grow.
    let held = create_profile(
        &router,
        &application,
        &json!({ "Name": "already-here", "LocationUri": "hosted" }),
    )
    .await;
    assert_eq!(
        held.status,
        201,
        "the profile the application starts with must be created, got {} / {}",
        held.status,
        String::from_utf8_lossy(&held.body)
    );
    let held_id = held.string("Id").expect("a created profile carries an Id");

    for (index, (case, validators, content)) in refused_rows().into_iter().enumerate() {
        let case = case.as_str();
        let refused = create_profile(
            &router,
            &application,
            &json!({
                "Name": format!("refused-{index}"),
                "LocationUri": "hosted",
                "Validators": validators,
            }),
        )
        .await;
        assert_refusal(case, &refused, &content);
        assert_eq!(
            listed_ids(&router, &application, case).await,
            vec![held_id.clone()],
            "case {case:?}: a refused create must leave the application holding only the \
             profile it already had"
        );
    }
}

/// The same rule on `UpdateConfigurationProfile`: a patch whose `Validators` carry a
/// `LAMBDA` entry without an account id is refused and changes nothing, while one whose
/// entries all name an account replaces the list.
#[tokio::test]
async fn a_lambda_validator_without_an_account_refuses_the_update() {
    let router = router();
    let application = create_application(&router, "validator-arn-update").await;
    let baseline = json!([validator(
        "LAMBDA",
        &function_arn("aws", REGION, account(), "baseline")
    )]);
    let created = create_profile(
        &router,
        &application,
        &json!({
            "Name": "patched",
            "LocationUri": "hosted",
            "Validators": baseline,
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "the profile under test must be created, got {} / {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let id = created.string("Id").expect("a created profile carries an Id");

    for (case, validators, content) in refused_rows() {
        let case = case.as_str();
        let refused = json_call(
            &router,
            "PATCH",
            &format!("/applications/{application}/configurationprofiles/{id}"),
            &json!({ "Validators": validators }),
        )
        .await;
        assert_refusal(case, &refused, &content);

        // Nothing was written: the profile still carries the list it was created with.
        let fetched = get_profile(&router, &application, &id).await;
        assert_eq!(
            fetched.json()["Validators"],
            baseline,
            "case {case:?}: a refused update must leave the stored validators alone, got {}",
            fetched.json()
        );
    }

    // A patch every entry of which names an account replaces the list, so the refusal above
    // is about the account field and not about patching validators at all.
    let replacement = json!([
        validator("JSON_SCHEMA", r#"{"type":"object"}"#),
        validator(
            "LAMBDA",
            &function_arn("aws", REGION, OTHER_ACCOUNT, "replacement")
        ),
    ]);
    let updated = json_call(
        &router,
        "PATCH",
        &format!("/applications/{application}/configurationprofiles/{id}"),
        &json!({ "Validators": replacement }),
    )
    .await;
    assert_eq!(
        updated.status,
        200,
        "the accepted patch expected 200, got {} / {}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );
    assert_eq!(
        get_profile(&router, &application, &id).await.json()["Validators"],
        replacement,
        "the accepted patch must replace the stored validators"
    );
}
