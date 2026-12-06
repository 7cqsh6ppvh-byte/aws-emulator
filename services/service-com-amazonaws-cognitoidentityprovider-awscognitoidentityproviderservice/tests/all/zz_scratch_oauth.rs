// SPDX-License-Identifier: CC0-1.0

//! An UNMODELLED value in a list of enumerated values, over the wire, driven exactly as an
//! SDK drives it (`POST /` with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test is the one `element_constraint_refusals.rs` states over every element
//! constraint class, here over the one class whose set is an enumerated TYPE's: a value
//! outside the set the list's element shape declares is reported at the LIST member, quoting
//! the whole list the request carried, with that shape's set nested inside `Member must
//! satisfy constraint: [ … ]` — so the clause names no element position, and one offending
//! list is one validation error.
//!
//! The set nested there is the element shape's whole set, listed in the order this endpoint
//! states an enumerated type's set in — ascending bucket of each value's string hash, which
//! belongs to the TYPE rather than to the position that carried it
//! (`stated_enum_value_set_order.rs` owns that order and the rows that span it). Each row
//! below therefore asserts the listing against the model's own value list from `ops::types`
//! and the shared derivation of that order, and a type two of whose values share a bucket —
//! whose listing then depends on the order the values reached the clause in, which this
//! crate's value lists do not carry — only against the membership and the bucket order.
//!
//! The rows differ along which operation carries the list, which enumerated type its
//! elements are (a two-value type, a three-value type and a twelve-value type with a
//! collision), and how many entries the list carried.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};
use service_common::validation_message::{enum_value_bucket, hashed_enum_order};
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::ops::types::{
    DELIVERY_MEDIUM_TYPE_VALUES, EXPLICIT_AUTH_FLOWS_TYPE_VALUES, O_AUTH_FLOW_TYPE_VALUES,
};

use crate::log_delivery_configuration::{call, error_code, error_message, router};

/// The error every constraint refusal of this service carries.
const INVALID_PARAMETER_EXCEPTION: &str = "InvalidParameterException";

/// The value every row submits: one no enumerated type of this model admits.
const OUTSIDE_EVERY_SET: &str = "password";

/// A `UserPoolId` inside `UserPoolIdType`'s rules: no row's request reaches a handler.
const POOL_ID: &str = "us-east-1_enumelementset";

/// A `ClientName` inside `ClientNameType`'s rules.
const CLIENT_NAME: &str = "enum-element-client";

/// A `Username` inside `UsernameType`'s rules.
const USERNAME: &str = "jane.doe";

/// The clause a refusal states at the list member `member` holding `quoted`, over the set
/// its element shape declares.
fn element_set_clause(quoted: &str, member: &str, listed: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted}' at '{member}' failed to satisfy \
         constraint: Member must satisfy constraint: [Member must satisfy enum value set: \
         [{listed}]]"
    )
}

/// The values a clause listed, taken out of its nested `enum value set: [...]` half, or
/// `None` when the message states no such clause.
fn listed_value_set(message: &str) -> Option<Vec<&str>> {
    let (_, tail) = message.split_once("enum value set: [")?;
    Some(tail.split_once(']')?.0.split(", ").collect())
}

/// Whether two of `declared` fall in one bucket of the table the stated order walks, in
/// which case the listing depends on the order the values reached the clause in.
fn shares_a_bucket(declared: &[&str]) -> bool {
    let mut buckets: Vec<u32> = declared.iter().map(|value| enum_value_bucket(value)).collect();
    buckets.sort_unstable();
    buckets.windows(2).any(|pair| pair[0] == pair[1])
}

/// One row: the request an unmodelled element refuses, the list member the clause names,
/// the list as that clause quotes it and the model's own values for the element shape.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    member: &'static str,
    quoted: String,
    declared: &'static [&'static str],
}

#[tokio::test]
async fn an_unmodelled_element_of_an_enumerated_list_is_refused_at_the_list() {
    let router = router();

    let rows: Vec<Row> = vec![
        Row {
            case: "an OAuth flow no app client may be configured for",
            operation: "CreateUserPoolClient",
            body: json!({
                "UserPoolId": POOL_ID,
                "ClientName": CLIENT_NAME,
                "AllowedOAuthFlows": [OUTSIDE_EVERY_SET],
            }),
            member: "allowedOAuthFlows",
            quoted: format!("[{OUTSIDE_EVERY_SET}]"),
            declared: O_AUTH_FLOW_TYPE_VALUES,
        },
        Row {
            case: "an authentication flow this API does not name",
            operation: "CreateUserPoolClient",
            body: json!({
                "UserPoolId": POOL_ID,
                "ClientName": CLIENT_NAME,
                "ExplicitAuthFlows": [OUTSIDE_EVERY_SET],
            }),
            member: "explicitAuthFlows",
            quoted: format!("[{OUTSIDE_EVERY_SET}]"),
            declared: EXPLICIT_AUTH_FLOWS_TYPE_VALUES,
        },
        Row {
            case: "a delivery medium beside an admitted one, which quotes the whole list",
            operation: "AdminCreateUser",
            body: json!({
                "UserPoolId": POOL_ID,
                "Username": USERNAME,
                "DesiredDeliveryMediums": ["EMAIL", OUTSIDE_EVERY_SET],
            }),
            member: "desiredDeliveryMediums",
            quoted: format!("[EMAIL, {OUTSIDE_EVERY_SET}]"),
            declared: DELIVERY_MEDIUM_TYPE_VALUES,
        },
    ];

    for row in rows {
        let case = row.case;
        let (status, payload) = call(&router, row.operation, &row.body).await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER_EXCEPTION),
            "case {case:?}: a value outside the element shape's set is refused, got {status} \
             with {payload}"
        );
        let message = error_message(&payload);
        let listed = listed_value_set(message).unwrap_or_else(|| {
            panic!("case {case:?}: the refusal must nest an enum value set, got {message:?}")
        });

        // The clause is the collection's, over the listing it carried: the member it names,
        // the whole list it quotes and the nested wrapper around the set.
        assert_eq!(
            message,
            element_set_clause(&row.quoted, row.member, &listed.join(", ")),
            "case {case:?}: expected the clause at {:?}, got {message:?}",
            row.member
        );
        assert!(
            !message.contains(".member'"),
            "case {case:?}: no clause may name an element's own position, got {message:?}"
        );

        // The listing holds exactly the values the model declares for the element shape —
        // none dropped, none invented and none repeated.
        let mut sorted_listing = listed.clone();
        sorted_listing.sort_unstable();
        let mut sorted_declared: Vec<&str> = row.declared.to_vec();
        sorted_declared.sort_unstable();
        assert_eq!(
            sorted_listing, sorted_declared,
            "case {case:?}: the listing must hold the model's values, got {listed:?}"
        );

        // The buckets rise across the listing, which is the order the table is walked in.
        let buckets: Vec<u32> = listed.iter().map(|value| enum_value_bucket(value)).collect();
        assert!(
            buckets.windows(2).all(|pair| pair[0] <= pair[1]),
            "case {case:?}: expected a listing in ascending bucket order, got {listed:?} at \
             buckets {buckets:?}"
        );

        // For a type no two of whose values share a bucket, the whole listing is decided by
        // the values alone, so it is asserted entire.
        if !shares_a_bucket(row.declared) {
            assert_eq!(
                listed,
                hashed_enum_order(row.declared),
                "case {case:?}: expected the table's own walk of {:?}, got {listed:?}",
                row.declared
            );
        }
    }
}
