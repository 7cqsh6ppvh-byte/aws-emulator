// SPDX-License-Identifier: CC0-1.0

//! How a rule broken on the KMS key reference a request carries is worded.
//!
//! THE RULE: Secrets Manager does not answer a KMS key reference against the rules the
//! reference's own member declares — it hands the reference to KMS and relays the answer that
//! path came back with. So such a refusal is AWS's standard validation report introduced by
//! the fixed text `KMS validation failed - `, stated at the parameter of the KMS call the
//! reference was handed to rather than at the member of this model it arrived in, and quoting
//! the reference AS THE REQUEST SENT IT — a relayed report is not re-rendered, so the bound
//! this service's own clauses hold an echo to does not apply to it. A client branching on that
//! prefix can tell a key reference it cannot use from a secret parameter it cannot use, which
//! is the whole point of the prefix.
//!
//! The rows span what the rule generalises over rather than the one recorded request: the
//! OPERATION that carries the reference (`CreateSecret`, `UpdateSecret`,
//! `ReplicateSecretToRegions`), the DEPTH of the member carrying it (a top-level `KmsKeyId`,
//! and the one inside a replica region — an element of a list of structures), the FORM an
//! over-long reference takes (an alias, a bare key id, a key ARN), how far past the maximum
//! it is, both sides of the declared bound, and the contrast that keeps the rule keyed on the
//! member rather than on the length: a rule broken on another member of the same request
//! keeps this service's own report.

use serde_json::{json, Value};

use crate::secret_kms_key_state::Emulator;

/// How long a KMS key reference may be, read off the model: `KmsKeyIdType` is `@length`
/// `{min: 0, max: 2048}` (`smithy_query(query="shape",shape="KmsKeyIdType")`), the shape
/// every member of this model that names a KMS key targets.
const KEY_REFERENCE_CHARS: usize = 2048;

/// The parameter of the KMS call a reference is handed to, which is where the relayed report
/// states its clause: `DescribeKeyRequest$KeyId` -> `KeyIdType` (the KMS model), bounded at
/// the same 2048 bytes, so the requirement the clause states is the same number whichever
/// side counted.
const KMS_KEY_ID_PARAMETER: &str = "keyId";

/// What a refusal Secrets Manager reached through its KMS path states before the report
/// itself.
const KMS_VALIDATION_PREFIX: &str = "KMS validation failed - ";

/// The code every constraint report of this service travels under.
const CONSTRAINT_CODE: &str = "ValidationException";

/// The Region a replica region names below: any Region other than the one the requests are
/// signed for, since what is under test is the member's own clause rather than the
/// replication.
const REPLICA_REGION: &str = "us-east-1";

/// One request that carries a KMS key reference: the operation and the body built around a
/// reference. The member path the clause is stated at is the KMS parameter
/// ([`KMS_KEY_ID_PARAMETER`]) for every one of them, which is the half of the rule the DEPTH
/// of the member carrying the reference puts to the test.
struct Carrier {
    case: &'static str,
    operation: &'static str,
    /// The request, built from the secret the row addresses and the reference it sends.
    body: fn(&str, &str) -> Value,
}

/// Every member of this model that carries a KMS key reference, at each operation that takes
/// one: the key a create names, the key an update moves a secret to, and the key a replica
/// Region is encrypted under — which `CreateSecret` and `ReplicateSecretToRegions` both carry
/// inside `AddReplicaRegions` (`ReplicaRegionType$KmsKeyId`, this service's Smithy model).
const CARRIERS: &[Carrier] = &[
    Carrier {
        case: "the key a create names",
        operation: "CreateSecret",
        body: |name, reference| json!({"Name": name, "KmsKeyId": reference}),
    },
    Carrier {
        case: "the key an update moves a secret to",
        operation: "UpdateSecret",
        body: |secret_id, reference| json!({"SecretId": secret_id, "KmsKeyId": reference}),
    },
    Carrier {
        case: "the key a replica Region of a create names",
        operation: "CreateSecret",
        body: |name, reference| {
            json!({
                "Name": name,
                "AddReplicaRegions": [{"Region": REPLICA_REGION, "KmsKeyId": reference}],
            })
        },
    },
    Carrier {
        case: "the key a replication names",
        operation: "ReplicateSecretToRegions",
        body: |secret_id, reference| {
            json!({
                "SecretId": secret_id,
                "AddReplicaRegions": [{"Region": REPLICA_REGION, "KmsKeyId": reference}],
            })
        },
    },
];

/// The forms a KMS key reference takes — "The ARN, key ID, or alias of the KMS key"
/// (`CreateSecretRequest$KmsKeyId`, this service's Smithy model) — each built past the
/// declared maximum, and at more than one distance past it.
fn over_long_references() -> Vec<(&'static str, String)> {
    let one_past = KEY_REFERENCE_CHARS + 1;
    let alias = "alias/";
    let arn_prefix = format!("arn:aws:kms:us-west-2:{}:key/", ::engine::EMULATOR_ACCOUNT_ID);
    vec![
        (
            "an alias one character past the maximum",
            format!("{alias}{}", "k".repeat(one_past - alias.len())),
        ),
        (
            "a bare key id one character past the maximum",
            "0123456789abcdef".repeat(one_past / 16 + 1)[..one_past].to_string(),
        ),
        (
            "a key ARN one character past the maximum",
            format!(
                "{arn_prefix}{}",
                "a".repeat(one_past - arn_prefix.len())
            ),
        ),
        (
            "an alias far past the maximum",
            format!("{alias}{}", "z".repeat(KEY_REFERENCE_CHARS * 2)),
        ),
    ]
}

/// The report a reference past the declared maximum earns, as AWS words it.
fn expected_report(reference: &str) -> String {
    format!(
        "{KMS_VALIDATION_PREFIX}1 validation error detected: Value '{reference}' at \
         '{KMS_KEY_ID_PARAMETER}' failed to satisfy constraint: Member must have length less \
         than or equal to {KEY_REFERENCE_CHARS}"
    )
}

/// A secret to address the operations that take one, created under the Amazon Web Services
/// managed key so no customer key has to resolve.
async fn existing_secret(emulator: &Emulator, name: &str) -> String {
    emulator
        .sm_ok(
            "CreateSecret",
            &json!({"Name": name, "SecretString": "v"}),
            name,
        )
        .await;
    name.to_string()
}

/// THE RULE, over every member of this model that carries a KMS key reference: a reference
/// past the declared maximum is refused with the report the KMS path answered — the standard
/// envelope under the KMS-validation prefix, quoting the reference the request sent in full.
#[tokio::test]
async fn a_key_reference_past_its_maximum_states_the_report_the_kms_path_answered() {
    let emulator = Emulator::new();
    let secret = existing_secret(&emulator, "kms-reference-clause-addressed").await;
    for carrier in CARRIERS {
        for (form, reference) in over_long_references() {
            let case = format!("{} sent as {form}", carrier.case);
            let addressed = if carrier.operation == "CreateSecret" {
                format!("kms-reference-clause-{}", reference.len())
            } else {
                secret.clone()
            };
            let body = (carrier.body)(&addressed, &reference);
            let (code, message) = emulator.sm_err(carrier.operation, &body, &case).await;
            let expected = expected_report(&reference);
            assert_eq!(
                code, CONSTRAINT_CODE,
                "case {case:?}: expected the constraint class, got {code:?} with {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// THE RULE at both published bounds of the same member: the maximum ITSELF is served — such
/// a reference is answered for the key it names rather than for its length — and so is the
/// empty reference the declared minimum admits, which names the Amazon Web Services managed
/// key.
#[tokio::test]
async fn the_published_bounds_of_a_key_reference_are_served() {
    let emulator = Emulator::new();
    let secret = existing_secret(&emulator, "kms-reference-bounds-addressed").await;
    let at_the_maximum = format!("alias/{}", "k".repeat(KEY_REFERENCE_CHARS - "alias/".len()));
    for (case, operation, body) in [
        (
            "a create naming a reference of exactly the maximum length",
            "CreateSecret",
            json!({"Name": "kms-reference-bounds-at-max", "KmsKeyId": at_the_maximum}),
        ),
        (
            "an update naming a reference of exactly the maximum length",
            "UpdateSecret",
            json!({"SecretId": secret, "KmsKeyId": at_the_maximum}),
        ),
    ] {
        let (code, message) = emulator.sm_err(operation, &body, case).await;
        assert_ne!(
            code, CONSTRAINT_CODE,
            "case {case:?}: expected the published maximum to be served, got {message:?}"
        );
        assert!(
            !message.contains(KMS_VALIDATION_PREFIX),
            "case {case:?}: expected no validation report at the published maximum, got \
             {message:?}"
        );
    }

    // The minimum end: `@length {min: 0}` admits the empty reference, which names the Amazon
    // Web Services managed key ("If you set this to an empty string, Secrets Manager uses the
    // Amazon Web Services managed key", `UpdateSecretRequest$KmsKeyId`).
    for (case, operation, body) in [
        (
            "a create naming the empty reference",
            "CreateSecret",
            json!({"Name": "kms-reference-bounds-empty", "KmsKeyId": ""}),
        ),
        (
            "an update naming the empty reference",
            "UpdateSecret",
            json!({"SecretId": secret, "KmsKeyId": ""}),
        ),
    ] {
        emulator.sm_ok(operation, &body, case).await;
    }
}

/// THE CONTRAST that keeps the rule keyed on the MEMBER rather than on the length: a rule
/// broken on another member is one this service answers itself, so its report carries no
/// KMS-validation prefix and holds the echoed value to this service's own bound — and a
/// request that breaks a rule on both members is refused by the rules this service checks
/// before any reference is handed over, so it is that same report.
#[tokio::test]
async fn a_rule_broken_on_another_member_keeps_this_services_own_report() {
    let emulator = Emulator::new();
    let over_long = "d".repeat(KEY_REFERENCE_CHARS + 1);
    let reference = format!("alias/{}", "k".repeat(KEY_REFERENCE_CHARS));

    let case = "a description past its maximum";
    let (code, message) = emulator
        .sm_err(
            "CreateSecret",
            &json!({"Name": "kms-reference-contrast-one", "Description": over_long}),
            case,
        )
        .await;
    assert_eq!(
        code, CONSTRAINT_CODE,
        "case {case:?}: expected the constraint class, got {code:?} with {message:?}"
    );
    assert!(
        message.starts_with("1 validation error detected: Value '")
            && !message.contains(KMS_VALIDATION_PREFIX),
        "case {case:?}: expected this service's own report, got {message:?}"
    );
    assert!(
        !message.contains(over_long.as_str()),
        "case {case:?}: expected the echoed value held to this service's bound, got {message:?}"
    );

    let case = "a description and a key reference both past their maximum";
    let (code, message) = emulator
        .sm_err(
            "CreateSecret",
            &json!({
                "Name": "kms-reference-contrast-two",
                "Description": over_long,
                "KmsKeyId": reference,
            }),
            case,
        )
        .await;
    assert_eq!(
        code, CONSTRAINT_CODE,
        "case {case:?}: expected the constraint class, got {code:?} with {message:?}"
    );
    assert!(
        message.starts_with("2 validation errors detected: ")
            && !message.contains(KMS_VALIDATION_PREFIX),
        "case {case:?}: expected this service's own report over both members, got {message:?}"
    );
}
