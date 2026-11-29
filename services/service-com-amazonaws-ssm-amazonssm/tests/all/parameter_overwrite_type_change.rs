// SPDX-License-Identifier: CC0-1.0

//! What an OVERWRITE that states another `Type` stores, end to end over the front door.
//!
//! RULE under test: **a parameter's `Type` belongs to the VERSION a put appends, not to the
//! parameter — so a put carrying `Overwrite` stores the type it states whatever type the
//! versions before it carry, and that version is the one every later read, the version
//! numbering and the history report.** Promoting a plaintext parameter to `SecureString` is
//! the documented way to encrypt one that already exists, and the reverse and every other
//! transition between the modelled types is the same single write.
//!
//! The rows are the transitions between the `ParameterType` values the model declares
//! (`smithy_query(query="shape", shape="ParameterType")`: `String`, `StringList`,
//! `SecureString`), taken in both directions and including a type restated unchanged, rather
//! than the one promotion a recorded unit happened to make. Each row writes three versions —
//! the type, then the other type, then the first type again — so the version numbering is
//! read across a transition in each direction and the history holds one entry per write.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body. Nothing reaches into the
//! state struct: every read follows the puts that created the versions it reports.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, router};

/// The `ParameterType` that is stored encrypted ("To use a custom KMS key, choose the
/// SecureString data type", `smithy_query(query="doc", shape="PutParameterRequest",
/// member="KeyId")`), so a read of it asks for the value decrypted and its history entry
/// carries the key it was sealed under.
const SECURE_STRING: &str = "SecureString";

/// The key alias a `SecureString` is encrypted under when the put names none ("the system
/// uses the default key associated with your Amazon Web Services account",
/// `smithy_query(query="doc", shape="PutParameterRequest", member="KeyId")`).
const DEFAULT_KEY_ALIAS: &str = "alias/aws/ssm";

/// The tier a put that names none is served in: "The default tier when you begin using
/// Parameter Store is the standard-parameter tier"
/// (`smithy_query(query="doc", shape="PutParameterRequest", member="Tier")`).
const DEFAULT_TIER: &str = "Standard";

/// One history entry, as the suite compares one: the version it is, the type and value that
/// version carries, and the key it was sealed under (none for a type that is not encrypted).
type Entry<'a> = (Option<i64>, Option<&'a str>, Option<&'a str>, Option<&'a str>);

/// A value of `type_`: "Items in a StringList must be separated by a comma (,)"
/// (`smithy_query(query="doc", shape="PutParameterRequest", member="Type")`), so a list's
/// value is a comma-separated one and every other type's is the plain string.
fn value_of(type_: &str, round: usize) -> String {
    if type_ == "StringList" {
        format!("first-{round},second-{round}")
    } else {
        format!("value-{round}")
    }
}

/// `GetParameter` of `name`, asking for the value decrypted — a `SecureString` is stored as
/// the ciphertext its put sealed, and the flag "is ignored for String and StringList
/// parameter types".
async fn read(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(
        router,
        "GetParameter",
        &json!({ "Name": name, "WithDecryption": true }),
    )
    .await
}

/// A put, asserting it was served and answering with the version it appended and the tier it
/// was served in.
async fn put_ok(router: &MultiServiceRouter, case: &str, body: &Value, version: i64) {
    let (status, response) = call(router, "PutParameter", body).await;
    assert_eq!(
        (status, response["Version"].as_i64(), response["Tier"].as_str()),
        (200, Some(version), Some(DEFAULT_TIER)),
        "case {case:?}: expected 200 with Version {version} and Tier {DEFAULT_TIER}, got \
         {status} {response}"
    );
}

/// An overwrite that states another type is served, and what it stored is what every later
/// read, the version numbering and the history report.
#[tokio::test]
async fn an_overwrite_may_state_another_type_and_the_reads_follow_it() {
    let router = router();

    // (the type the parameter is created with, the type the overwrite states) — every
    // ordered pair of the modelled types, plus a type restated unchanged.
    let transitions: &[(&str, &str)] = &[
        ("String", SECURE_STRING),
        (SECURE_STRING, "String"),
        ("String", "StringList"),
        ("StringList", "String"),
        ("StringList", SECURE_STRING),
        (SECURE_STRING, "StringList"),
        (SECURE_STRING, SECURE_STRING),
        ("String", "String"),
    ];

    for (index, (from, to)) in transitions.iter().enumerate() {
        let case = format!("{from} overwritten as {to}");
        let name = format!("/typeswap/{index}/leaf");
        // The three writes: the first type, the other type, the first type again — so the
        // numbering is read across a transition in each direction.
        let rounds = [(*from, value_of(from, 1)), (*to, value_of(to, 2)), (*from, value_of(from, 3))];

        put_ok(
            &router,
            &case,
            &json!({ "Name": name, "Type": rounds[0].0, "Value": rounds[0].1 }),
            1,
        )
        .await;
        for (version, (type_, value)) in rounds.iter().enumerate().skip(1) {
            put_ok(
                &router,
                &case,
                &json!({
                    "Name": name,
                    "Type": type_,
                    "Value": value,
                    "Overwrite": true,
                }),
                version as i64 + 1,
            )
            .await;
            // The read reports the version this put appended, with that version's own type
            // and value.
            let (status, body) = read(&router, &name).await;
            let parameter = &body["Parameter"];
            assert_eq!(
                (
                    status,
                    parameter["Type"].as_str(),
                    parameter["Value"].as_str(),
                    parameter["Version"].as_i64(),
                ),
                (200, Some(*type_), Some(value.as_str()), Some(version as i64 + 1)),
                "case {case:?}: expected the version this put appended, got {status} {body}"
            );
        }

        // The history is the audit record of the parameter: one entry per write, in version
        // order, each carrying its own type and value — and the key only where the version
        // is one that was sealed.
        let (status, history) = call(
            &router,
            "GetParameterHistory",
            &json!({ "Name": name, "WithDecryption": true }),
        )
        .await;
        let entries = history["Parameters"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: a history read reports Parameters, got {history}"));
        let reported: Vec<Entry<'_>> = entries
            .iter()
            .map(|entry| {
                (
                    entry["Version"].as_i64(),
                    entry["Type"].as_str(),
                    entry["Value"].as_str(),
                    entry["KeyId"].as_str(),
                )
            })
            .collect();
        let expected: Vec<Entry<'_>> = rounds
            .iter()
            .enumerate()
            .map(|(index, (type_, value))| {
                (
                    Some(index as i64 + 1),
                    Some(*type_),
                    Some(value.as_str()),
                    (*type_ == SECURE_STRING).then_some(DEFAULT_KEY_ALIAS),
                )
            })
            .collect();
        assert_eq!(
            (status, reported),
            (200, expected),
            "case {case:?}: expected one history entry per write, each with its own type, \
             got {status} {history}"
        );
    }
}

/// The gate on an overwrite is `Overwrite` itself and not the type: a put against a name that
/// already exists without the flag is refused as the duplicate it is, whether or not it states
/// another type, and it stores nothing.
#[tokio::test]
async fn a_put_without_overwrite_is_still_refused_whatever_type_it_states() {
    let router = router();
    let name = "/typeswap/no-overwrite";
    put_ok(
        &router,
        "the parameter under test",
        &json!({ "Name": name, "Type": "String", "Value": "kept" }),
        1,
    )
    .await;

    // Both a put that restates the stored type and one that states another: neither creates
    // a version, because neither asked to overwrite.
    for type_ in ["String", SECURE_STRING, "StringList"] {
        let (status, body) = call(
            &router,
            "PutParameter",
            &json!({ "Name": name, "Type": type_, "Value": "replaced" }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ParameterAlreadyExists"),
            "case {type_:?}: expected the duplicate refusal, got {status} {body}"
        );
    }

    let (status, body) = read(&router, name).await;
    let parameter = &body["Parameter"];
    assert_eq!(
        (
            status,
            parameter["Type"].as_str(),
            parameter["Value"].as_str(),
            parameter["Version"].as_i64(),
        ),
        (200, Some("String"), Some("kept"), Some(1)),
        "expected the refused puts to have stored nothing, got {status} {body}"
    );
}
