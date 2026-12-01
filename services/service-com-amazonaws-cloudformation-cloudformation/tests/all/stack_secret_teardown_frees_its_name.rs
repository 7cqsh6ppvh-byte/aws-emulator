// SPDX-License-Identifier: CC0-1.0

//! The whole create/delete/recreate loop of a stack that owns a secret, end to end over the
//! wire.
//!
//! RULE: **a stack's deletion removes the secret it created from the owning service OUTRIGHT
//! — with no recovery window** — so once the stack reports `DELETE_COMPLETE` that service
//! holds nothing under the secret's identity: every read of it is refused as a secret that
//! does not exist (by the ARN the stack published and by the name it was created under,
//! through Secrets Manager itself and through the reserved Parameter Store hierarchy that
//! resolves a name to it), and the NAME is free again, so the very same template redeploys
//! under the same stack name instead of colliding.
//!
//! A secret left merely SCHEDULED for deletion fails that rule twice over in ways a client
//! sees: `DescribeSecret` still answers 200 (carrying a `DeletedDate` and the version it
//! still holds), so a teardown meant to revoke a credential leaves it readable — and the
//! name is still taken, so the redeployment every `destroy`/`deploy` loop ends with is
//! refused.
//!
//! [`crate::stack_owned_secret_teardown`] asserts the refusals one teardown leaves behind
//! over the name SHAPES the rule generalises over; this suite carries the loop on past them:
//! the same template is deployed AGAIN, which is what proves the name was released and not
//! merely unreadable. Its rows differ along the form the declaration states the value in
//! (verbatim, a bare generated password, a password generated into a declared document) and
//! along where the name comes from (the declaration's own literal, or the stack-name pseudo
//! parameter the recorded template builds it from).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_secretsmanager_secretsmanager::state::{
    ARN_SUFFIX_LEN, SECRET_NOT_FOUND_MESSAGE,
};

use crate::dynamic_references::ssm;
use crate::stack_lifecycle::{
    call, create_stack, describe_stack, member, output_value, router, settled_stack, xml_text,
    ACCOUNT_ID, REGION,
};
use crate::stack_owned_secret_teardown::{
    error_code, expected_reference_miss, secretsmanager, text, PARAMETER_NOT_FOUND,
    REFERENCE_ROOT, SECRET_NOT_FOUND,
};

/// The stack the loop is driven on: it is deployed, deleted and deployed AGAIN under this one
/// name, because the second deployment is what says the names the first one took are free.
const STACK: &str = "secret-teardown-loop";

/// What a row's declaration asks the secret's value to be, and so what a read of it must
/// serve.
#[derive(Debug, Clone, Copy)]
enum Expected {
    /// `SecretString`: the value the declaration stated, served byte for byte.
    Verbatim(&'static str),
    /// A bare `GenerateSecretString`: the whole value is the password the owning service
    /// generated, of the declared length and drawn from the character types the declaration
    /// left included.
    Password {
        /// The `PasswordLength` the declaration asked for.
        length: usize,
        /// Whether the declaration states `ExcludePunctuation`, in which case no character of
        /// the punctuation type may appear.
        excludes_punctuation: bool,
    },
    /// `GenerateSecretString` with a `SecretStringTemplate` and a `GenerateStringKey`: the
    /// declared document, with the generated password put in under that key.
    Document {
        /// A member of the declared document, which the generation leaves as declared.
        username: &'static str,
        /// The key the generated password is put under.
        key: &'static str,
        /// The `PasswordLength` the declaration asked for.
        length: usize,
    },
}

/// One secret the stack declares.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    /// The logical id the template declares it under, which also names its output.
    logical_id: &'static str,
    /// The `Name` property as the TEMPLATE states it, in JSON text: a literal string, or an
    /// `Fn::Sub` over the stack-name pseudo parameter.
    name_property: &'static str,
    /// The name that property resolves to — the name Secrets Manager creates the secret under
    /// and the leaf of the Parameter Store reference that resolves to it.
    expected_name: &'static str,
    /// The properties stating the value, in JSON text, merged into the declaration beside the
    /// name.
    value_properties: &'static str,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        // The recorded shape: a bare generated password, under a name built from the stack's.
        case: "a bare generated password, named from the stack-name pseudo parameter",
        logical_id: "Generated",
        name_property: r#"{"Fn::Sub": "${AWS::StackName}-secret"}"#,
        expected_name: "secret-teardown-loop-secret",
        value_properties: r#"{
            "Description": "the owning service generates the whole value",
            "GenerateSecretString": {"PasswordLength": 20, "ExcludePunctuation": true}
        }"#,
        expected: Expected::Password {
            length: 20,
            excludes_punctuation: true,
        },
    },
    Row {
        // A value stated verbatim, under the declaration's own literal name.
        case: "a value stated verbatim, under a literal declared name",
        logical_id: "Verbatim",
        name_property: r#""secret-teardown-loop-literal""#,
        expected_name: "secret-teardown-loop-literal",
        value_properties: r#"{
            "SecretString": "{\"username\":\"probeadmin\",\"password\":\"a-declared-example\"}"
        }"#,
        expected: Expected::Verbatim(
            "{\"username\":\"probeadmin\",\"password\":\"a-declared-example\"}",
        ),
    },
    Row {
        // A password generated INTO a declared document, under a hierarchical name the
        // stack's own name is the first level of.
        case: "a password generated into a declared document, under a hierarchical name",
        logical_id: "Document",
        name_property: r#"{"Fn::Sub": "${AWS::StackName}/team/db-credentials"}"#,
        expected_name: "secret-teardown-loop/team/db-credentials",
        value_properties: r#"{
            "GenerateSecretString": {
                "SecretStringTemplate": "{\"username\":\"probeadmin\"}",
                "GenerateStringKey": "password",
                "PasswordLength": 28
            }
        }"#,
        expected: Expected::Document {
            username: "probeadmin",
            key: "password",
            length: 28,
        },
    },
];

/// The output key a row's ARN is published under.
fn arn_output(row: &Row) -> String {
    format!("{}Arn", row.logical_id)
}

/// The template declaring every row, publishing each secret's ARN as an output — "Ref returns
/// the ARN of the secret", which is the handle every Secrets Manager call takes.
fn template() -> String {
    let mut resources = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    for row in ROWS {
        let mut properties: serde_json::Map<String, Value> =
            serde_json::from_str(row.value_properties).expect("a row's value properties are JSON");
        properties.insert(
            "Name".to_string(),
            serde_json::from_str(row.name_property).expect("a row's name property is JSON"),
        );
        resources.insert(
            row.logical_id.to_string(),
            json!({
                "Type": "AWS::SecretsManager::Secret",
                "Properties": Value::Object(properties),
            }),
        );
        outputs.insert(arn_output(row), json!({"Value": {"Ref": row.logical_id}}));
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// The reserved Parameter Store name that resolves to the secret called `name`.
fn reference_to(name: &str) -> String {
    format!("{REFERENCE_ROOT}/{name}")
}

/// Assert `arn` is the ARN Secrets Manager mints for a secret of `name`: the account's and the
/// Region's, the name, and the six characters that service draws per secret.
///
/// Those six characters are the OWNING service's own, so the rule is the FORM — no request
/// fixes them, and a redeployment under the same name draws new ones.
fn assert_secret_arn(case: &str, name: &str, arn: &str) {
    let prefix = format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT_ID}:secret:{name}-");
    let suffix = arn.strip_prefix(&prefix).unwrap_or_else(|| {
        panic!("case {case:?}: expected an ARN starting {prefix:?}, got {arn:?}")
    });
    assert!(
        suffix.len() == ARN_SUFFIX_LEN && suffix.chars().all(|c| c.is_ascii_alphanumeric()),
        "case {case:?}: expected the ARN to end in {ARN_SUFFIX_LEN} alphanumeric characters \
         the owning service drew, got {arn:?}"
    );
}

/// Assert the value a read served is the one the row's declaration asked for.
fn assert_value(case: &str, expected: Expected, value: &str) {
    match expected {
        Expected::Verbatim(stated) => assert_eq!(
            value, stated,
            "case {case:?}: expected the declared value {stated:?}, got {value:?}"
        ),
        Expected::Password {
            length,
            excludes_punctuation,
        } => {
            assert_eq!(
                value.chars().count(),
                length,
                "case {case:?}: expected a generated password of {length} characters, got \
                 {value:?}"
            );
            if excludes_punctuation {
                assert!(
                    value.chars().all(|c| c.is_ascii_alphanumeric()),
                    "case {case:?}: expected no punctuation in the generated password, got \
                     {value:?}"
                );
            }
        }
        Expected::Document {
            username,
            key,
            length,
        } => {
            let document: Value = serde_json::from_str(value).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: expected the value to be the declared JSON document, got \
                     {value:?} ({error})"
                )
            });
            assert_eq!(
                document.get("username").and_then(Value::as_str),
                Some(username),
                "case {case:?}: expected the declared document's members to survive the \
                 generation, got {document}"
            );
            let generated = document
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: no {key} in {document}"));
            assert_eq!(
                generated.chars().count(),
                length,
                "case {case:?}: expected a generated password of {length} characters under \
                 {key:?}, got {generated:?}"
            );
        }
    }
}

/// Deploy the template under [`STACK`] and answer the ARN each row's secret was published
/// under, having asserted that the owning service really holds it, that it is not marked for
/// deletion, and that the reserved Parameter Store hierarchy resolves its name to it.
async fn deploy_and_read(router: &MultiServiceRouter, phase: &str) -> Vec<String> {
    let (status_code, body) = create_stack(router, STACK, &template(), &[]).await;
    assert_eq!(
        status_code, 200,
        "{phase}: CreateStack must answer 200, got {status_code} {body}"
    );
    let described = settled_stack(router, phase, STACK).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "{phase}: expected the deployment to complete, got {described}"
    );

    let mut arns = Vec::new();
    for row in ROWS {
        let case = row.case;
        let arn = output_value(&described, &arn_output(row)).unwrap_or_else(|| {
            panic!("case {case:?} ({phase}): the stack published no ARN in {described}")
        });
        assert_secret_arn(case, row.expected_name, &arn);

        let (status_code, answered) =
            secretsmanager(router, "DescribeSecret", &json!({"SecretId": arn})).await;
        assert_eq!(
            status_code, 200,
            "case {case:?} ({phase}): expected the owning service to hold the secret the \
             stack created, got {status_code} {answered}"
        );
        assert_eq!(
            text(case, &answered, "/Name"),
            row.expected_name,
            "case {case:?} ({phase}): expected the secret created under the name the \
             declaration resolves to, got {answered}"
        );
        assert!(
            answered.get("DeletedDate").is_none(),
            "case {case:?} ({phase}): expected a secret the stack just created to carry no \
             DeletedDate, got {answered}"
        );

        let reference = reference_to(row.expected_name);
        let (status_code, served) = ssm(
            router,
            "GetParameter",
            &json!({"Name": reference, "WithDecryption": true}),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?} ({phase}): expected GetParameter({reference}) to resolve the \
             secret, got {status_code} {served}"
        );
        assert_eq!(
            text(case, &served, "/Parameter/ARN"),
            arn,
            "case {case:?} ({phase}): expected the reference to carry the secret's own ARN, \
             got {served}"
        );
        assert_value(case, row.expected, &text(case, &served, "/Parameter/Value"));
        arns.push(arn);
    }
    arns
}

#[tokio::test]
async fn a_deleted_stack_releases_its_secrets_names_for_a_redeployment() {
    let router = router();

    // The first deployment: every declared secret exists in the owning service, and the
    // reserved hierarchy resolves each name to it.
    let first = deploy_and_read(&router, "the first deployment").await;

    // The stack id, because a completed deletion is no longer reported under the NAME.
    let (status_code, described) = describe_stack(&router, STACK).await;
    assert_eq!(
        status_code, 200,
        "DescribeStacks must answer 200 before the teardown, got {status_code} {described}"
    );
    let stack_id = xml_text(&described, "StackId")
        .unwrap_or_else(|| panic!("the stack must report a StackId, got {described}"));

    let (status_code, body) = call(&router, "DeleteStack", &[member("StackName", STACK)]).await;
    assert_eq!(
        status_code, 200,
        "DeleteStack must answer 200, got {status_code} {body}"
    );
    let described = settled_stack(&router, "the teardown", &stack_id).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some("DELETE_COMPLETE"),
        "expected the teardown to reach DELETE_COMPLETE, got {described}"
    );

    // What the teardown left: nothing. Each secret is gone however it is addressed, and the
    // reference resolves to nothing either.
    for (row, arn) in ROWS.iter().zip(&first) {
        let case = row.case;
        for addressed in [arn.as_str(), row.expected_name] {
            for operation in ["DescribeSecret", "GetSecretValue"] {
                let (status_code, refused) =
                    secretsmanager(&router, operation, &json!({"SecretId": addressed})).await;
                assert_eq!(
                    (status_code, error_code(case, &refused).as_str()),
                    (400, SECRET_NOT_FOUND),
                    "case {case:?}: expected {operation}({addressed}) on the deleted stack's \
                     secret to be refused with {SECRET_NOT_FOUND}, got {status_code} {refused}"
                );
                assert_eq!(
                    refused
                        .get("Message")
                        .or_else(|| refused.get("message"))
                        .and_then(Value::as_str),
                    Some(SECRET_NOT_FOUND_MESSAGE),
                    "case {case:?}: expected {operation}({addressed}) to state that the secret \
                     cannot be found, got {refused}"
                );
            }
        }
        let reference = reference_to(row.expected_name);
        let (status_code, refused) = ssm(
            &router,
            "GetParameter",
            &json!({"Name": reference, "WithDecryption": true}),
        )
        .await;
        assert_eq!(
            (status_code, error_code(case, &refused).as_str()),
            (400, PARAMETER_NOT_FOUND),
            "case {case:?}: expected GetParameter({reference}) to be refused with \
             {PARAMETER_NOT_FOUND} once the stack that owned the secret is deleted, got \
             {status_code} {refused}"
        );
        let expected = expected_reference_miss(row.expected_name);
        assert_eq!(
            refused
                .get("Message")
                .or_else(|| refused.get("message"))
                .and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the refusal to state why the reference resolved to \
             nothing ({expected:?}), got {refused}"
        );
    }

    // And the loop closes: the same template, under the same stack name, deploys again —
    // every name the first deployment took is free, and each secret is a NEW one of the
    // owning service's own minting.
    let second = deploy_and_read(&router, "the redeployment").await;
    for ((row, before), after) in ROWS.iter().zip(&first).zip(&second) {
        let case = row.case;
        assert_ne!(
            before, after,
            "case {case:?}: expected the redeployed secret to be a new one of the owning \
             service's minting, got the first deployment's ARN {before:?} again"
        );
    }
}
