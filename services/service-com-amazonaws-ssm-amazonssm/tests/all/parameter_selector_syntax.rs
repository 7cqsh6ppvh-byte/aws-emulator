// SPDX-License-Identifier: CC0-1.0

//! How a `GetParameter` `Name` that cannot be read as a parameter and a version/label
//! SELECTOR is answered, end to end over the front door.
//!
//! RULE under test: a selector is written in one of the two forms `Parameter$Selector`
//! documents ("Specify selectors by using one of the following formats:
//! parameter_name:version parameter_name:label"), so the separator occurs ONCE in a `Name`
//! that carries one and what follows it is the version or the label. A `Name` carrying a
//! second separator — in the name or in the selector — or ending in one with nothing after
//! it names neither form, so it is refused as the request-syntax fault it is (HTTP 400
//! `ValidationException`, quoting the syntax back) rather than resolved to a name nothing is
//! held under; and the refusal is taken BEFORE anything is resolved, so it does not depend on
//! what the name addresses or on whether that thing exists. A `Name` carrying ONE separator
//! is read as name plus selector whatever symbols the selector holds: such a selector
//! resolves against the parameter's versions and labels (or, under the reserved
//! `/aws/reference/secretsmanager` hierarchy, against the secret's staging labels) and a
//! selector nothing carries is the ordinary miss, never a syntax refusal.
//!
//! Every case goes through the wire a client uses: `POST /` with `X-Amz-Target:
//! AmazonSSM.<Operation>` over `awsJson1_1`, on the router this crate's suites share. The
//! parameter, its versions and its label are written through `PutParameter` and
//! `LabelParameterVersion`, and the secret a reference row reads is one Secrets Manager's own
//! `CreateSecret` made, so nothing reaches into a state struct.
//!
//! The tables span what the rule generalises over rather than the one recorded read: WHERE
//! the offending separator sits (inside the selector, inside the name, doubled, trailing,
//! leading), HOW MANY separators the value carries, WHICH hierarchy the name addresses (a
//! parameter of the account, one nothing is held under, a Secrets Manager reference), and
//! which spelling it uses (bare name or full ARN).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::parameter_store::{call, error_code, error_message, ACCOUNT, REGION};
use super::secretsmanager_reference::{emulator, secrets_ok, REFERENCE_ROOT};

/// The sentence a `Name` whose selector cannot be read is refused with: fixed text, the two
/// spaces the service leaves before the form it quotes included.
const SYNTAX_REFUSAL: &str = concat!(
    "Invalid parameter name. Please use correct syntax for referencing a version/label",
    "  ",
    "<name>:<version/label>"
);

/// The parameter every row reads: a hierarchical name holding two versions.
const PARAMETER: &str = "/Dev/DBServer";

/// The value of its version 1, which the label below points at.
const FIRST_VALUE: &str = "first-value";

/// The value of its version 2, which a read naming no selector resolves to.
const SECOND_VALUE: &str = "second-value";

/// A label of the caller's own, on version 1.
const LABEL: &str = "release";

/// The secret a reference row reads, by the name its reference path ends in.
const SECRET: &str = "emu/selector/credentials";

/// The secret's value, which a reference read asking for decryption serves.
const SECRET_VALUE: &str = r#"{"username":"admin","password":"selector-syntax"}"#;

/// The staging label Secrets Manager keeps on a secret's current value.
const STAGE_CURRENT: &str = "AWSCURRENT";

/// Write [`PARAMETER`]'s two versions, label its first, and create [`SECRET`] — through the
/// operations of the services that own them.
async fn staged() -> MultiServiceRouter {
    let router = emulator();
    for value in [FIRST_VALUE, SECOND_VALUE] {
        let (status, written) = call(
            &router,
            "PutParameter",
            &json!({
                "Name": PARAMETER,
                "Type": "String",
                "Value": value,
                "Overwrite": true,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case setup: PutParameter {value} must succeed, got {status} with {written}"
        );
    }
    let (status, labelled) = call(
        &router,
        "LabelParameterVersion",
        &json!({ "Name": PARAMETER, "ParameterVersion": 1, "Labels": [LABEL] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case setup: LabelParameterVersion must succeed, got {status} with {labelled}"
    );
    secrets_ok(
        &router,
        "CreateSecret",
        &json!({
            "Name": SECRET,
            "SecretString": SECRET_VALUE,
            "ClientRequestToken": format!("{:0<36}", "selector-syntax-"),
        }),
        "setup",
    )
    .await;
    router
}

/// The reference path [`SECRET`] is read through.
fn reference() -> String {
    format!("{REFERENCE_ROOT}/{SECRET}")
}

/// The ARN of [`PARAMETER`], the other spelling a read may name it by: a hierarchical name
/// keeps its whole path after the `parameter/` prefix, with its leading separator dropped.
fn parameter_arn() -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter{PARAMETER}")
}

/// `GetParameter` of `name`, returning `(status, body)`.
async fn get(router: &MultiServiceRouter, name: &str, with_decryption: bool) -> (u16, Value) {
    call(
        router,
        "GetParameter",
        &json!({ "Name": name, "WithDecryption": with_decryption }),
    )
    .await
}

/// RULE, the refusing half: a `Name` that carries a second selector separator, or ends in one
/// with nothing after it, is refused HTTP 400 `ValidationException` quoting the syntax —
/// whatever hierarchy it addresses, and whether or not anything is held under the name it
/// would have resolved to.
#[tokio::test]
async fn a_name_whose_selector_cannot_be_read_is_refused_as_a_syntax_fault() {
    let router = staged().await;
    let reference = reference();
    let arn = parameter_arn();
    // Each row differs along where the offending separator sits, how many the value carries,
    // which hierarchy the name addresses and which spelling it uses.
    let rows: &[(&str, String)] = &[
        (
            "a label holding the separator",
            format!("{PARAMETER}:{LABEL}:more"),
        ),
        ("three separators", format!("{PARAMETER}:1:2:3")),
        ("a trailing separator and no selector", format!("{PARAMETER}:")),
        ("a doubled separator before the selector", format!("{PARAMETER}::1")),
        ("a leading separator and nothing before it", format!(":{LABEL}")),
        (
            "a label holding the separator, on a Secrets Manager reference",
            format!("{reference}:{STAGE_CURRENT}:more"),
        ),
        (
            "a trailing separator on a Secrets Manager reference",
            format!("{reference}:"),
        ),
        (
            "a secret id holding the separator",
            format!("{REFERENCE_ROOT}/no:such:secret"),
        ),
        (
            "a label holding the separator, on a name nothing is held under",
            format!("/nothing/here:{LABEL}:more"),
        ),
        (
            "a label holding the separator, on the parameter's ARN",
            format!("{arn}:1:2"),
        ),
    ];

    for (case, name) in rows {
        for with_decryption in [false, true] {
            let (status, refused) = get(&router, name, with_decryption).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (400, "ValidationException"),
                "case {case:?} ({name}, WithDecryption {with_decryption}): expected 400 \
                 ValidationException, got {status} with {refused}"
            );
            assert_eq!(
                error_message(&refused),
                SYNTAX_REFUSAL,
                "case {case:?} ({name}): expected the syntax sentence {SYNTAX_REFUSAL:?}, got \
                 {refused}"
            );
        }
    }
}

/// RULE, the serving half: a `Name` carrying ONE separator names a parameter and a selector,
/// so the version, the label and the staging label it names still resolve — by bare name and
/// by ARN alike.
#[tokio::test]
async fn one_separator_still_names_a_version_a_label_or_a_staging_label() {
    let router = staged().await;
    let reference = reference();
    let arn = parameter_arn();
    // (case, the name asked, whether the value must be decrypted, the value served, the
    // `Selector` echoed)
    let rows: &[(&str, String, bool, &str, Option<String>)] = &[
        (
            "no selector at all",
            PARAMETER.to_string(),
            false,
            SECOND_VALUE,
            None,
        ),
        (
            "a version selector",
            format!("{PARAMETER}:1"),
            false,
            FIRST_VALUE,
            Some(":1".to_string()),
        ),
        (
            "a label selector",
            format!("{PARAMETER}:{LABEL}"),
            false,
            FIRST_VALUE,
            Some(format!(":{LABEL}")),
        ),
        (
            "a version selector on the ARN",
            format!("{arn}:1"),
            false,
            FIRST_VALUE,
            Some(":1".to_string()),
        ),
        (
            "a Secrets Manager reference with no selector",
            reference.clone(),
            true,
            SECRET_VALUE,
            None,
        ),
        (
            "a Secrets Manager reference selecting a staging label",
            format!("{reference}:{STAGE_CURRENT}"),
            true,
            SECRET_VALUE,
            Some(format!(":{STAGE_CURRENT}")),
        ),
    ];

    for (case, name, with_decryption, expected_value, expected_selector) in rows {
        let (status, served) = get(&router, name, *with_decryption).await;
        assert_eq!(
            status, 200,
            "case {case:?} ({name}): one separator names a selector, got {status} with {served}"
        );
        let parameter = &served["Parameter"];
        assert_eq!(
            parameter["Value"].as_str(),
            Some(*expected_value),
            "case {case:?} ({name}): expected the value {expected_value:?}, got {parameter}"
        );
        assert_eq!(
            parameter["Selector"].as_str(),
            expected_selector.as_deref(),
            "case {case:?} ({name}): expected the selector {expected_selector:?}, got \
             {parameter}"
        );
    }
}

/// RULE, the boundary: the separator is the one symbol the selector syntax turns on, so a
/// selector carrying any OTHER symbol is read as a selector and RESOLVED — one no version,
/// label or staging label carries is the ordinary miss its own hierarchy words, never the
/// syntax refusal.
#[tokio::test]
async fn a_selector_holding_other_symbols_is_resolved_rather_than_refused() {
    let router = staged().await;
    let reference = reference();
    // (case, the name asked, whether the value must be decrypted, the error code the miss
    // reports)
    let rows: &[(&str, String, bool, &str)] = &[
        (
            "a label nothing carries",
            format!("{PARAMETER}:no.such-label_1"),
            false,
            "ParameterVersionNotFound",
        ),
        (
            "a label holding a symbol a label may not hold",
            format!("{PARAMETER}:{LABEL}!"),
            false,
            "ParameterVersionNotFound",
        ),
        (
            "a label holding an at sign",
            format!("{PARAMETER}:{LABEL}@2"),
            false,
            "ParameterVersionNotFound",
        ),
        (
            "a version past the ones the parameter holds",
            format!("{PARAMETER}:99"),
            false,
            "ParameterVersionNotFound",
        ),
        (
            "a staging label the secret does not carry",
            format!("{reference}:{STAGE_CURRENT}!"),
            true,
            "ParameterNotFound",
        ),
        (
            "a staging label holding a slash",
            format!("{reference}:{STAGE_CURRENT}/2"),
            true,
            "ParameterNotFound",
        ),
    ];

    for (case, name, with_decryption, expected_code) in rows {
        let (status, missed) = get(&router, name, *with_decryption).await;
        assert_eq!(
            (status, error_code(&missed).as_str()),
            (400, *expected_code),
            "case {case:?} ({name}): expected 400 {expected_code}, got {status} with {missed}"
        );
        assert_ne!(
            error_message(&missed),
            SYNTAX_REFUSAL,
            "case {case:?} ({name}): a selector holding no separator is resolved, not refused \
             as a syntax fault, got {missed}"
        );
    }
}

/// RULE, the OTHER half for the batch read: the same reading of "this `Name` cannot be read
/// as a name and a selector" decides a batch read too, but a batch read REPORTS such a name
/// instead of refusing the call — "A list of parameters that aren't formatted correctly or
/// don't run during an execution" (`GetParametersResult$InvalidParameters`) — so the names
/// beside it are still served.
#[tokio::test]
async fn a_batch_read_reports_a_name_whose_selector_cannot_be_read() {
    let router = staged().await;
    let reference = reference();
    // The malformed names span the same axes as the refused table: the separator inside the
    // selector, trailing, doubled, and inside a Secrets Manager reference's secret id.
    let malformed = [
        format!("{PARAMETER}:{LABEL}:more"),
        format!("{PARAMETER}:"),
        format!("{PARAMETER}::1"),
        format!("{reference}:{STAGE_CURRENT}:more"),
    ];
    let served = [PARAMETER.to_string(), format!("{PARAMETER}:1")];
    let names: Vec<String> = served.iter().chain(malformed.iter()).cloned().collect();

    let (status, body) = call(
        &router,
        "GetParameters",
        &json!({ "Names": names, "WithDecryption": false }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a batch carrying malformed names\": a batch read reports them rather than \
         refusing the call, got {status} with {body}"
    );
    let reported: Vec<&str> = body["InvalidParameters"]
        .as_array()
        .map(|values| values.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for name in &malformed {
        assert!(
            reported.contains(&name.as_str()),
            "case {name:?}: expected it among InvalidParameters, got {body}"
        );
    }
    // The two well-formed names beside them are still served: the newest version, and the
    // version the one separator selected. Each is reported under the parameter's name, the
    // selector stripped, so the values are what tell the two entries apart.
    let values: Vec<&str> = body["Parameters"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|parameter| parameter["Value"].as_str())
                .collect()
        })
        .unwrap_or_default();
    for expected in [SECOND_VALUE, FIRST_VALUE] {
        assert!(
            values.contains(&expected),
            "case {expected:?}: a well-formed name beside the malformed ones is still served, \
             got {body}"
        );
    }
}
