// SPDX-License-Identifier: CC0-1.0

//! What a constraint refusal of this service states about a COLLECTION member: the value it
//! quotes, and the member it is stated at.
//!
//! The rule under test: a constraint refusal reports the value the caller submitted, and for
//! a member whose value is a LIST that value is the list, rendered as a list renders —
//! `[<element>, <element>, …]`. A `@length` on the list is checked on the member, so one
//! clause names the member, quotes the list and states the bound; a constraint the list's
//! ELEMENTS break is stated at the list too, quoting the same list and listing every
//! requirement the element shape declares, so one offending list is ONE validation error
//! however many of its elements broke it.
//!
//! The table differs along what the rule generalises over: the operation, the member
//! (`GrantTokens`, declared on every cryptographic operation, and `ResourceOwners`, declared
//! on one reader), the element type (a bounded string, an enumerated value), which bound is
//! crossed (the list's own minimum and maximum, and its elements') and how many elements
//! broke it. The element sets are the model's: `GrantTokenList` is `@length(0..10)` over
//! `GrantTokenType`, itself `@length(1..8192)`, and `ResourceOwnersList` is `@length(1..2)`
//! over the two values `ResourceOwnerType` declares
//! (`smithy_query(query="shape",shape="GrantTokenList,ResourceOwnersList")`).
//!
//! A clause about anything that is NOT a collection is unchanged by any of this, which the
//! last rows pin: a scalar still quotes its own value, and a member this service does not
//! disclose the value of still states none.

use serde_json::{json, Value};

use super::harness::{
    b64, call, create_key, error_code, error_message, ok, one_violation, text, REGION,
};

/// A deterministic grant token of `len` characters: a value `GrantTokenType` admits, so a
/// row that is about the LIST's bound is not also about its elements'.
fn token(len: usize) -> String {
    "t".repeat(len)
}

/// One row: what the request carries, and the one clause it is refused with.
struct Refusal {
    case: &'static str,
    operation: &'static str,
    request: Value,
    clause: String,
}

/// Every refusal a collection member of this service earns, each stating the list the
/// request carried.
#[tokio::test]
async fn a_clause_about_a_collection_quotes_the_collection_the_request_carried() {
    let router = super::harness::router();
    let key = create_key(&router, &json!({"Description": "collection clauses"})).await;
    let key_id = text("setup", &key, "KeyId");
    let sealed = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": key_id, "Plaintext": b64(b"a plaintext")}),
    )
    .await;
    let blob = text("setup", &sealed, "CiphertextBlob");

    // One more token than `GrantTokenList` admits, each a value its element shape admits.
    let eleven: Vec<String> = (0..11).map(|index| format!("token-{index}")).collect();
    let quoted_eleven = eleven.join(", ");
    // The requirement set `GrantTokenType` declares, in the order a clause states it: the
    // `@length` maximum, then its minimum.
    let token_set = "Member must satisfy constraint: [Member must have length less than or \
                     equal to 8192, Member must have length greater than or equal to 1]";
    let owner_set = "Member must satisfy constraint: [Member must satisfy enum value set: \
                     [SELF, OTHER_ACCOUNTS_VIA_RAM]]";

    let rows = vec![
        Refusal {
            case: "more GrantTokens than Encrypt's list admits",
            operation: "Encrypt",
            request: json!({"KeyId": key_id, "Plaintext": b64(b"short"),
                            "GrantTokens": eleven}),
            clause: format!(
                "Value '[{quoted_eleven}]' at 'grantTokens' failed to satisfy constraint: \
                 Member must have length less than or equal to 10"
            ),
        },
        Refusal {
            // The same member of another operation: the clause is the member's, not the
            // operation's.
            case: "more GrantTokens than GenerateDataKeyWithoutPlaintext's list admits",
            operation: "GenerateDataKeyWithoutPlaintext",
            request: json!({"KeyId": key_id, "KeySpec": "AES_256", "GrantTokens": eleven}),
            clause: format!(
                "Value '[{quoted_eleven}]' at 'grantTokens' failed to satisfy constraint: \
                 Member must have length less than or equal to 10"
            ),
        },
        Refusal {
            case: "more GrantTokens than Decrypt's list admits",
            operation: "Decrypt",
            request: json!({"CiphertextBlob": blob, "GrantTokens": eleven}),
            clause: format!(
                "Value '[{quoted_eleven}]' at 'grantTokens' failed to satisfy constraint: \
                 Member must have length less than or equal to 10"
            ),
        },
        Refusal {
            // An ELEMENT outside what its own shape admits, stated at the list with the
            // element shape's whole set: an empty token renders as nothing, so a list of
            // one renders `[]`.
            case: "one GrantToken shorter than its element shape admits",
            operation: "Encrypt",
            request: json!({"KeyId": key_id, "Plaintext": b64(b"short"),
                            "GrantTokens": [""]}),
            clause: format!(
                "Value '[]' at 'grantTokens' failed to satisfy constraint: {token_set}"
            ),
        },
        Refusal {
            // TWO elements breaking it is still ONE validation error about one member.
            case: "two GrantTokens shorter than their element shape admits",
            operation: "Encrypt",
            request: json!({"KeyId": key_id, "Plaintext": b64(b"short"),
                            "GrantTokens": ["", ""]}),
            clause: format!(
                "Value '[, ]' at 'grantTokens' failed to satisfy constraint: {token_set}"
            ),
        },
        Refusal {
            case: "one GrantToken longer than its element shape admits",
            operation: "Encrypt",
            request: json!({"KeyId": key_id, "Plaintext": b64(b"short"),
                            "GrantTokens": [token(8193)]}),
            clause: format!(
                "Value '[{}]' at 'grantTokens' failed to satisfy constraint: {token_set}",
                token(8193)
            ),
        },
        Refusal {
            // A list of another member, of another element type, below ITS minimum: the
            // empty list renders `[]`.
            case: "fewer ResourceOwners than the list admits",
            operation: "ListKeys",
            request: json!({"ResourceOwners": []}),
            clause: "Value '[]' at 'resourceOwners' failed to satisfy constraint: Member \
                     must have length greater than or equal to 1"
                .to_string(),
        },
        Refusal {
            case: "more ResourceOwners than the list admits",
            operation: "ListKeys",
            request: json!({"ResourceOwners": ["SELF", "OTHER_ACCOUNTS_VIA_RAM", "SELF"]}),
            clause: "Value '[SELF, OTHER_ACCOUNTS_VIA_RAM, SELF]' at 'resourceOwners' failed \
                     to satisfy constraint: Member must have length less than or equal to 2"
                .to_string(),
        },
        Refusal {
            case: "a ResourceOwners value the element enum does not declare",
            operation: "ListKeys",
            request: json!({"ResourceOwners": ["EVERYONE"]}),
            clause: format!(
                "Value '[EVERYONE]' at 'resourceOwners' failed to satisfy constraint: \
                 {owner_set}"
            ),
        },
    ];

    for row in rows {
        let (status, body) = call(&router, REGION, row.operation, &row.request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {}: expected HTTP 400 ValidationException, got {status} with {body}",
            row.case
        );
        let answered = error_message(&body);
        let expected = one_violation(&row.clause);
        assert_eq!(
            answered, expected,
            "case {}: expected {expected:?}, got {answered:?}",
            row.case
        );
    }
}

/// A list AT its bounds, and elements inside theirs, are no violation at all: the clauses
/// above are about values the model does not admit, not about carrying the member.
#[tokio::test]
async fn a_collection_inside_its_bounds_is_not_refused() {
    let router = super::harness::router();
    let key = create_key(&router, &json!({"Description": "at the bound"})).await;
    let key_id = text("setup", &key, "KeyId");
    // As many tokens as the list admits, each as long as its element shape admits; a token
    // this endpoint resolves to no grant adds no permission and takes none away.
    let ten: Vec<String> = (0..10).map(|_| token(8192)).collect();

    let answer = ok(
        &router,
        "Encrypt",
        &json!({"KeyId": key_id, "Plaintext": b64(b"at the bound"),
                "GrantTokens": ten}),
    )
    .await;
    assert!(
        answer["CiphertextBlob"].is_string(),
        "case ten tokens of 8192 characters: expected a ciphertext, got {answer}"
    );

    let listed = ok(&router, "ListKeys", &json!({"ResourceOwners": ["SELF"]})).await;
    assert!(
        listed["Keys"].is_array(),
        "case one resource owner: expected a listing, got {listed}"
    );
}

/// A clause about a value that is NOT a collection is untouched: a scalar quotes its own
/// value, and a member this service does not disclose states none.
#[tokio::test]
async fn a_clause_about_a_value_that_is_not_a_collection_is_unchanged() {
    let router = super::harness::router();
    let key = create_key(&router, &json!({"Description": "scalar clauses"})).await;
    let key_id = text("setup", &key, "KeyId");

    // (the case, the operation, the request, the clause)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a Plaintext past its ceiling, a member this service does not disclose",
            "Encrypt",
            json!({"KeyId": key_id, "Plaintext": b64(&vec![0u8; 4097])}),
            "Value at 'plaintext' failed to satisfy constraint: Member must have length \
             less than or equal to 4096"
                .to_string(),
        ),
        (
            "an AliasName outside the modelled pattern, a value it does disclose",
            "CreateAlias",
            json!({"AliasName": "alias/bad name!", "TargetKeyId": key_id}),
            "Value 'alias/bad name!' at 'aliasName' failed to satisfy constraint: Member \
             must satisfy regular expression pattern: ^[a-zA-Z0-9:/_-]+$"
                .to_string(),
        ),
    ];

    for (case, operation, request, clause) in rows {
        let (status, body) = call(&router, REGION, operation, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case}: expected HTTP 400 ValidationException, got {status} with {body}"
        );
        let answered = error_message(&body);
        let expected = one_violation(&clause);
        assert_eq!(
            answered, expected,
            "case {case}: expected {expected:?}, got {answered:?}"
        );
    }
}
