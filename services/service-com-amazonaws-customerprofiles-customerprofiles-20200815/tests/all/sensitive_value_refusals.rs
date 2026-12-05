// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the one half of a constraint refusal this service withholds.
//!
//! The rule under test: a clause about a member the model marks `@sensitive` names the
//! member and the requirement and states NO value — `Value at '<member path>' failed to
//! satisfy constraint: …` — whatever the member IS. The framework's own validating walk
//! drops the value of a sensitive LEAF as it records the violation, because it carries that
//! member's schema; a clause about the COLLECTION a sensitive member is (its `@length`) is
//! reported against the collection, whose rendering this service otherwise restores from the
//! request, and a collection the service must not disclose is as undisclosable as the values
//! inside it. A member the model does NOT mark sensitive keeps the value half, collection or
//! scalar: the decision is the `@sensitive` trait and nothing else.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test harness,
//! in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};

/// The domain the refusals are asked for, inside the modelled `name` charset so the refusal
/// under test is the only one.
const DOMAIN: &str = "withholddom";

/// AWS's validation envelope over one clause.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// Drive one request and answer the `Message` of the `BadRequestException` it was refused
/// with.
async fn refusal(
    emulator: &Emulator,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> String {
    let (status, answered) = emulator.send(method, path, body).await;
    assert_eq!(
        (status, error_code(&answered)),
        (400, "BadRequestException"),
        "case {case:?}: expected a 400 BadRequestException, got {status} {answered:?}"
    );
    error_message(&answered).to_string()
}

/// RULE over the members the model marks `@sensitive`: the clause states the member and the
/// requirement and no value, for a sensitive LEAF and for the sensitive COLLECTION alike,
/// on each bound a collection publishes.
///
/// The members are `DetectProfileObjectTypeRequest$Objects` (`Objects`, `@sensitive`,
/// `@length` 1..5) and `PutProfileObjectRequest$Object` (`stringifiedJson`, `@sensitive`,
/// `@length` 1..256000), per `smithy_query(query="operation",
/// operation="DetectProfileObjectType,PutProfileObject")`.
#[tokio::test]
async fn a_clause_about_a_sensitive_member_states_no_value() {
    let emulator = Emulator::new();
    emulator.create_domain(DOMAIN, 90).await;

    let object = json!({ "FirstName": "Dana" }).to_string();
    // (case, method, path, body, the requirement the clause states)
    let rows: Vec<(&str, &str, String, Value, &str, &str)> = vec![
        (
            "a sensitive collection below its floor",
            "POST",
            format!("/domains/{DOMAIN}/detect/object-types"),
            json!({ "Objects": [] }),
            "objects",
            "Member must have length greater than or equal to 1",
        ),
        (
            "a sensitive collection past its ceiling",
            "POST",
            format!("/domains/{DOMAIN}/detect/object-types"),
            json!({ "Objects": vec![object.clone(); 6] }),
            "objects",
            "Member must have length less than or equal to 5",
        ),
        (
            "a sensitive scalar below its floor",
            "PUT",
            format!("/domains/{DOMAIN}/profiles/objects"),
            json!({ "ObjectTypeName": "Any_Type", "Object": "" }),
            "object",
            "Member must have length greater than or equal to 1",
        ),
    ];

    for (case, method, path, body, member, requirement) in rows {
        let stated = refusal(&emulator, case, method, &path, Some(body.clone())).await;
        assert_eq!(
            stated,
            one_error(&format!(
                "Value at '{member}' failed to satisfy constraint: {requirement}"
            )),
            "case {case:?}: expected the clause to state no value, got {stated:?}"
        );
        // Whatever the request carried must appear nowhere in the sentence.
        for carried in ["FirstName", "Dana"] {
            assert!(
                !stated.contains(carried),
                "case {case:?}: the refusal must disclose nothing the request carried, \
                 got {stated:?}"
            );
        }
    }
}

/// RULE, the other way: a member the model does NOT mark `@sensitive` keeps the value half
/// of its clause — a collection as much as a scalar — so the withholding above is keyed on
/// the trait and not on the kind of member.
///
/// The members are `SearchProfilesRequest$AdditionalSearchKeys` (`additionalSearchKeysList`,
/// `@length` 1..4) and `ListDomainsRequest$MaxResults` (`maxSize100`, 1..100), per
/// `smithy_query(query="operation", operation="SearchProfiles,ListDomains")`.
#[tokio::test]
async fn a_clause_about_a_member_the_model_does_not_mark_sensitive_states_its_value() {
    let emulator = Emulator::new();
    emulator.create_domain(DOMAIN, 90).await;

    let additional = json!({ "KeyName": "_email", "Values": ["ada@example.org"] });
    let stated = refusal(
        &emulator,
        "a collection past its ceiling",
        "POST",
        &format!("/domains/{DOMAIN}/profiles/search"),
        Some(json!({
            "KeyName": "_account",
            "Values": ["A-1"],
            "AdditionalSearchKeys": vec![additional; 5],
        })),
    )
    .await;
    assert!(
        stated.starts_with("1 validation error detected: Value '")
            && stated.contains("at 'additionalSearchKeys' failed to satisfy constraint: \
                                Member must have length less than or equal to 4"),
        "case \"a collection past its ceiling\": expected the clause to quote the collection \
         the request carried, got {stated:?}"
    );

    let stated = refusal(
        &emulator,
        "a page size below its floor",
        "GET",
        "/domains?max-results=0",
        None,
    )
    .await;
    assert_eq!(
        stated,
        one_error(
            "Value '0' at 'maxResults' failed to satisfy constraint: \
             Member must have value greater than or equal to 1"
        ),
        "case \"a page size below its floor\": expected the clause to quote the number, \
         got {stated:?}"
    );
}
