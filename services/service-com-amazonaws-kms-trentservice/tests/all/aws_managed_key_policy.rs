// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the key POLICY an Amazon Web Services managed key carries, driven
//! over the wire through the shared [`super::harness`].
//!
//! The rule under test: a key AWS manages — the key behind a predefined
//! `alias/aws/<service-name>` alias — carries the OWNING SERVICE's own default key policy
//! rather than the account-delegating document a key the customer created gets. That
//! document confines every cryptographic use of the key to the requests that reach it
//! through that service and come from the key's own account, with `kms:ViaService` naming
//! the service's regional endpoint and `kms:CallerAccount` the account, and leaves the
//! account only the key's metadata — so a caller calling KMS directly cannot use the key,
//! whichever cryptographic operation it asks for, while it can still read what the key is.
//!
//! The rows span what the rule generalises over rather than one alias: the service-name
//! segment of the alias (services whose managed key policy names them by a name of their
//! own and one it does not, and a hyphenated segment, which `aws/<service-name>` admits),
//! the REGION the key lives in, which is the one its via-service value names, and the
//! cryptographic operation a direct caller is refused.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    call, create_key, describe, describe_in, error_code, ok_in, principal, refused, router, text,
    REGION,
};

/// The reserved prefix a predefined Amazon Web Services alias lives under: "the alias name
/// cannot begin with alias/aws/. The alias/aws/ prefix is reserved for Amazon Web Services
/// managed keys"
/// (`smithy_query(query="doc",shape="CreateAliasRequest",member="AliasName")`).
const RESERVED_PREFIX: &str = "alias/aws/";

/// The condition keys the statement that grants the owning service its use of the key is
/// scoped by (KMS's own condition keys).
const VIA_SERVICE: &str = "kms:ViaService";
const CALLER_ACCOUNT: &str = "kms:CallerAccount";

/// The `Sid` of the statement that leaves the ACCOUNT the key's metadata.
const METADATA_SID: &str = "Allow direct access to key metadata to the account";

/// The action every row asserts is confined, since it is the one a reader of a managed key's
/// policy looks for: a statement that grants it must carry the via-service scope.
const DECRYPT_ACTION: &str = "kms:Decrypt";

/// One row of the alias table: the service-name segment, and the name the policy calls that
/// service by — a name of its own for a service the catalogue records, and the segment with
/// its first character upper-cased for every other.
const ALIASES: [(&str, &str); 5] = [
    ("secretsmanager", "AWS Secrets Manager"),
    ("s3", "S3"),
    ("dynamodb", "DynamoDB"),
    ("glue", "Glue"),
    ("kinesis-video", "Kinesis-video"),
];

/// The policy `identifier` holds, parsed, as `GetKeyPolicy` serves it.
async fn served_policy(router: &MultiServiceRouter, identifier: &str) -> Value {
    served_policy_in(router, REGION, identifier).await
}

/// [`served_policy`] at the endpoint of `region`.
async fn served_policy_in(router: &MultiServiceRouter, region: &str, identifier: &str) -> Value {
    let answer = ok_in(
        router,
        region,
        "GetKeyPolicy",
        &json!({"KeyId": identifier, "PolicyName": "default"}),
    )
    .await;
    let document = answer["Policy"]
        .as_str()
        .unwrap_or_else(|| panic!("case {identifier}: expected a Policy, got {answer}"));
    serde_json::from_str(document)
        .unwrap_or_else(|error| panic!("case {identifier}: the policy is JSON: {error}"))
}

/// The statements of a policy document.
fn statements(case: &str, policy: &Value) -> Vec<Value> {
    policy["Statement"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a Statement list, got {policy}"))
        .clone()
}

/// Whether `statement` grants `action`, reading `Action` in both the single-value and the
/// list form a document may state it in, and honouring the `*` suffix a pattern carries.
fn grants(statement: &Value, action: &str) -> bool {
    let named: Vec<&str> = match &statement["Action"] {
        Value::String(one) => vec![one.as_str()],
        Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    statement["Effect"] == json!("Allow")
        && named.iter().any(|pattern| match pattern.strip_suffix('*') {
            Some(prefix) => action.starts_with(prefix),
            None => *pattern == action,
        })
}

#[tokio::test]
async fn every_cryptographic_grant_of_an_aws_managed_key_is_confined_to_its_service() {
    let router = router();
    let account = engine::emulator_account_id().to_string();

    for (service, name) in ALIASES {
        let case = format!("alias/aws/{service}");
        let alias = format!("{RESERVED_PREFIX}{service}");
        // `DescribeKey` on a predefined alias is what associates it with the managed key,
        // so the policy below is the one that key was seeded with.
        let metadata = describe(&router, &alias).await;
        assert_eq!(
            metadata["KeyManager"],
            json!("AWS"),
            "case {case}: expected an Amazon Web Services managed key, got {metadata}"
        );
        let key_id = text(&case, &metadata, "KeyId");
        let policy = served_policy(&router, &key_id).await;

        assert_eq!(
            policy["Id"],
            json!(format!("auto-{service}-1")),
            "case {case}: expected the managed key's own policy id, got {policy}"
        );
        let held = statements(&case, &policy);
        assert_eq!(
            held.len(),
            2,
            "case {case}: expected the service statement and the metadata statement, got \
             {policy}"
        );

        // EVERY statement that grants a cryptographic action is scoped to this service's
        // path to the key and to this account: that is what makes the key unusable outside
        // its service.
        let confined: Vec<&Value> = held
            .iter()
            .filter(|statement| grants(statement, DECRYPT_ACTION))
            .collect();
        assert!(
            !confined.is_empty(),
            "case {case}: expected the policy to grant the owning service its use of the \
             key, got {policy}"
        );
        for statement in confined {
            let condition = &statement["Condition"]["StringEquals"];
            assert_eq!(
                condition[VIA_SERVICE],
                json!(format!("{service}.{REGION}.amazonaws.com")),
                "case {case}: expected the grant to be confined to this service's endpoint, \
                 got {statement}"
            );
            assert_eq!(
                condition[CALLER_ACCOUNT],
                json!(account),
                "case {case}: expected the grant to be confined to this account, got \
                 {statement}"
            );
            assert!(
                statement["Sid"]
                    .as_str()
                    .is_some_and(|sid| sid.contains(name)),
                "case {case}: expected the statement to name {name:?}, got {statement}"
            );
        }

        // The account's own statement reads the key and nothing more: it names the account
        // root, and it grants no cryptographic action at all.
        let metadata_statement = held
            .iter()
            .find(|statement| statement["Sid"] == json!(METADATA_SID))
            .unwrap_or_else(|| panic!("case {case}: expected a metadata statement, got {policy}"));
        assert_eq!(
            metadata_statement["Principal"]["AWS"],
            json!(format!("arn:aws:iam::{account}:root")),
            "case {case}: expected the account root, got {metadata_statement}"
        );
        for action in [
            DECRYPT_ACTION,
            "kms:Encrypt",
            "kms:GenerateDataKey",
            "kms:CreateGrant",
            "kms:PutKeyPolicy",
        ] {
            assert!(
                !grants(metadata_statement, action),
                "case {case}: the account's statement must not grant {action}, got \
                 {metadata_statement}"
            );
        }
        for action in ["kms:DescribeKey", "kms:GetKeyPolicy", "kms:ListGrants"] {
            assert!(
                grants(metadata_statement, action),
                "case {case}: the account reads the key, so {action} is granted, got \
                 {metadata_statement}"
            );
        }
    }
}

#[tokio::test]
async fn the_via_service_value_names_the_region_the_managed_key_lives_in() {
    let router = router();

    // A managed key is regional, so each endpoint holds its own and each of those keys is
    // confined to its OWN Region's endpoint of the owning service.
    for region in ["us-east-1", "eu-west-1", "ap-south-1"] {
        for (service, _) in ALIASES {
            let case = format!("alias/aws/{service} at {region}");
            let alias = format!("{RESERVED_PREFIX}{service}");
            let metadata = describe_in(&router, region, &alias).await;
            let key_id = text(&case, &metadata, "KeyId");
            let policy = served_policy_in(&router, region, &key_id).await;
            let granting = statements(&case, &policy)
                .into_iter()
                .find(|statement| grants(statement, DECRYPT_ACTION))
                .unwrap_or_else(|| panic!("case {case}: expected a confined grant, got {policy}"));
            assert_eq!(
                granting["Condition"]["StringEquals"][VIA_SERVICE],
                json!(format!("{service}.{region}.amazonaws.com")),
                "case {case}: expected this Region's endpoint, got {granting}"
            );
        }
    }
}

#[tokio::test]
async fn a_caller_cannot_use_an_aws_managed_key_directly_but_can_read_it() {
    let router = router();
    let alias = format!("{RESERVED_PREFIX}secretsmanager");
    let metadata = describe(&router, &alias).await;
    let key_id = text("the managed key", &metadata, "KeyId");

    // Every cryptographic use a caller can ask for directly, each refused by the key's own
    // policy: the statement that grants them applies only to a request that reached the key
    // through the owning service, and a caller's own request did not.
    let rows: Vec<(&str, Value)> = vec![
        (
            "Encrypt",
            json!({"KeyId": &key_id, "Plaintext": "cGF5bG9hZA=="}),
        ),
        (
            "GenerateDataKey",
            json!({"KeyId": &key_id, "KeySpec": "AES_256"}),
        ),
        (
            "GenerateDataKeyWithoutPlaintext",
            json!({"KeyId": &key_id, "KeySpec": "AES_256"}),
        ),
        (
            "CreateGrant",
            json!({
                "KeyId": &key_id,
                "GranteePrincipal": principal("role/Grantee"),
                "Operations": ["Decrypt"],
            }),
        ),
    ];
    for (operation, body) in rows {
        let (status, code, message) = refused(&router, REGION, operation, &body).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "AccessDeniedException"),
            "case {operation} on the managed key: expected the key's own policy to refuse a \
             direct use, got {status} {code} ({message:?})"
        );
    }

    // What the account keeps is the key's metadata, which the second statement grants.
    for (operation, body) in [
        ("DescribeKey", json!({"KeyId": &key_id})),
        (
            "GetKeyPolicy",
            json!({"KeyId": &key_id, "PolicyName": "default"}),
        ),
        ("ListGrants", json!({"KeyId": &key_id})),
        ("GetKeyRotationStatus", json!({"KeyId": &key_id})),
    ] {
        let (status, payload) = call(&router, REGION, operation, &body).await;
        assert_eq!(
            status,
            200,
            "case {operation} on the managed key: expected the account to read the key, got \
             {status} with {} ({})",
            error_code(&payload),
            payload
        );
    }
}

#[tokio::test]
async fn a_customer_managed_key_still_carries_the_account_delegating_default_policy() {
    let router = router();
    let created = create_key(&router, &json!({"Description": "a key the caller created"})).await;
    let key_id = text("a customer managed key", &created, "KeyId");
    let policy = served_policy(&router, &key_id).await;
    assert_eq!(
        policy["Id"],
        json!("key-default-1"),
        "a key the caller created keeps AWS's default key policy, got {policy}"
    );
    let held = statements("a customer managed key", &policy);
    assert_eq!(
        held.len(),
        1,
        "the default key policy is one statement, got {policy}"
    );
    assert!(
        held[0]["Condition"].is_null(),
        "the default key policy confines nothing, got {policy}"
    );
    assert!(
        grants(&held[0], DECRYPT_ACTION),
        "the default key policy gives the account every cryptographic operation, got {policy}"
    );
}
