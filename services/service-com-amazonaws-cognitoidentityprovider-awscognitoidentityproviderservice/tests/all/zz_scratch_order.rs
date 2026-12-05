// SPDX-License-Identifier: CC0-1.0

//! The order an app client's authentication flows are HELD in, at the state helper that
//! owns it — the unit-level half of [`super::app_client_held_auth_flow_order`], which
//! asserts the same rule over the wire.
//!
//! The rule under test: **the flows are held in the order `ExplicitAuthFlowsType` DECLARES
//! its values (`smithy_query(query="shape",shape="ExplicitAuthFlowsType")`)** — not in the
//! order of their text, and not in the order a hash table keyed on those values is walked,
//! which is the order this endpoint states an enumerated type's admissible SET in and a
//! different order for the same values. The ORDER is all it decides: a value named twice
//! stays named twice.
//!
//! The rows span what the rule generalises over: the sequence the flows arrive in, a
//! repeated value, a legacy value beside a current one, and the count. One further test
//! holds the two in-crate listings of the value set to the same values, so a value the
//! overlay model adds cannot reach one listing and miss the other.

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use cognito_idp::ops::types::EXPLICIT_AUTH_FLOWS_TYPE_VALUES;
use cognito_idp::state::{held_explicit_auth_flows, EXPLICIT_AUTH_FLOWS_DECLARED_ORDER};

/// The flows of `submitted`, held.
fn held(submitted: &[&str]) -> Vec<String> {
    held_explicit_auth_flows(submitted.iter().map(|flow| (*flow).to_string()).collect())
}

#[test]
fn the_declared_order_holds_the_whole_modelled_value_set() {
    // The order is a second listing of one value set: the set the wire surface validates
    // against (`ops::types::EXPLICIT_AUTH_FLOWS_TYPE_VALUES`, in the order a refusal states
    // it in) and the order an app client holds it in are the same values, so a value the
    // overlay model adds to one cannot be missed by the other.
    let mut declared: Vec<&str> = EXPLICIT_AUTH_FLOWS_DECLARED_ORDER.to_vec();
    declared.sort_unstable();
    let mut modelled: Vec<&str> = EXPLICIT_AUTH_FLOWS_TYPE_VALUES.to_vec();
    modelled.sort_unstable();
    assert_eq!(
        declared, modelled,
        "the held order must list exactly the modelled value set, got {declared:?} against \
         {modelled:?}"
    );
}

#[test]
fn a_set_of_flows_is_held_in_the_declared_order() {
    // (case, submitted, held)
    let rows: &[(&str, &[&str], &[&str])] = &[
        (
            "two flows in the reverse of the declared order",
            &["ALLOW_CUSTOM_AUTH", "ALLOW_ADMIN_USER_PASSWORD_AUTH"],
            &["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_CUSTOM_AUTH"],
        ),
        (
            "the documented default set a create that names no flow configures",
            &[
                "ALLOW_REFRESH_TOKEN_AUTH",
                "ALLOW_USER_SRP_AUTH",
                "ALLOW_CUSTOM_AUTH",
            ],
            &[
                "ALLOW_CUSTOM_AUTH",
                "ALLOW_USER_SRP_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        ),
        (
            "a legacy value is declared ahead of every current one",
            &["ALLOW_USER_AUTH", "CUSTOM_AUTH_FLOW_ONLY"],
            &["CUSTOM_AUTH_FLOW_ONLY", "ALLOW_USER_AUTH"],
        ),
        (
            "a value named twice keeps its place twice",
            &["ALLOW_USER_AUTH", "ALLOW_USER_AUTH"],
            &["ALLOW_USER_AUTH", "ALLOW_USER_AUTH"],
        ),
        ("no flow at all", &[], &[]),
        (
            "the machine-to-machine flow the overlay model declares, behind the snapshot's",
            &["ALLOW_CLIENT_TOKEN_AUTH", "ALLOW_USER_AUTH"],
            &["ALLOW_USER_AUTH", "ALLOW_CLIENT_TOKEN_AUTH"],
        ),
    ];
    for (case, submitted, expected) in rows {
        let actual = held(submitted);
        assert_eq!(
            actual, *expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

#[test]
fn the_held_order_follows_the_values_alone() {
    // One set, three sequences: the held order reads the values and nothing else, so no
    // sequence a request writes can move it.
    let sequences: &[&[&str]] = &[
        &["ALLOW_USER_AUTH", "ALLOW_CUSTOM_AUTH", "ADMIN_NO_SRP_AUTH"],
        &["ADMIN_NO_SRP_AUTH", "ALLOW_USER_AUTH", "ALLOW_CUSTOM_AUTH"],
        &["ALLOW_CUSTOM_AUTH", "ADMIN_NO_SRP_AUTH", "ALLOW_USER_AUTH"],
    ];
    let first = held(sequences[0]);
    for sequence in sequences {
        let actual = held(sequence);
        assert_eq!(
            actual, first,
            "case {sequence:?}: one set is held one way, expected {first:?}, got {actual:?}"
        );
    }
}
