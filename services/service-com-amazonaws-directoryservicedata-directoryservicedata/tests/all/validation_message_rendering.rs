// SPDX-License-Identifier: CC0-1.0

//! The three renderings of a `ValidationException` message that are Directory Service
//! Data's own rather than the framework's, each read end to end over HTTP.
//!
//! Every constraint refusal of this service states the same envelope — `<N> validation
//! error(s) detected: Value '<value>' at '<member path>' failed to satisfy constraint:
//! <requirement>` — and the sibling suite `validation_envelope` covers that envelope over
//! the constraint classes the model declares. What this suite pins is the three halves of
//! it the framework cannot state, each over the SET its rule generalises across:
//!
//! 1. **An enumerated type's value set is listed in the order this service publishes for
//!    that enum**, which is a property of the enum and not of the request or the
//!    operation: the same enum reached through two operations states one order, and an
//!    enum this service publishes no order for is listed as the model declares it.
//! 2. **A clause about a LIST quotes the list the request carried** — every element, in
//!    order, comma-joined inside brackets — for every constraint class, whatever the
//!    element count, including none.
//! 3. **A constraint broken by a list's ELEMENTS is stated once at the list**, with the
//!    whole constraint set the element shape declares, so a caller is told what a value
//!    that member admits has to look like rather than only which rule one element broke.
//!
//! The value half of a SCALAR clause is the same rule as (2): it is the value the request
//! carried, however long, rather than a summary of it.

use serde_json::{json, Value};
use service_com_amazonaws_directoryservicedata_directoryservicedata::ops::types::{
    GROUP_SCOPE_VALUES, GROUP_TYPE_VALUES, MEMBER_TYPE_VALUES, UPDATE_TYPE_VALUES,
};
use service_com_amazonaws_directoryservicedata_directoryservicedata::service::validation::STATED_ENUM_VALUE_SETS;

use super::validation_envelope::{
    call, emulator, one_violation, search_attribute_element_set, Answer, DIRECTORY,
    LDAP_DISPLAY_NAME_CEILING, LDAP_DISPLAY_NAME_FLOOR, SEARCH_ATTRIBUTES_CEILING,
    SEARCH_ATTRIBUTES_FLOOR, VALIDATION_EXCEPTION,
};

/// `Realm`'s `@length` maximum (`smithy_query(query="shape", shape="Realm")` — len
/// 1..255), the longest value any member of this service admits that a refusal of it can
/// quote without the value also breaking that member's `@pattern`.
const REALM_CEILING: usize = 255;

/// A list as a clause quotes one: the elements in order, comma-separated, in brackets.
fn rendered_list<S: AsRef<str>>(elements: &[S]) -> String {
    let joined: Vec<&str> = elements.iter().map(AsRef::as_ref).collect();
    format!("[{}]", joined.join(", "))
}

/// `values` as a SET, for comparing one value set with another whatever order each is
/// written in.
fn sorted<'v>(values: &'v [&'v str]) -> Vec<&'v str> {
    let mut ordered: Vec<&'v str> = values.to_vec();
    ordered.sort_unstable();
    ordered
}

/// `count` attribute names inside `LdapDisplayName`'s own pattern and length, so a list of
/// them breaks only the LIST's `@length`.
fn valid_attributes(count: usize) -> Vec<String> {
    (0..count)
        .map(|position| format!("Attr{}", "a".repeat(position % 7)))
        .collect()
}

/// Assert one refused call: 400 `ValidationException` in both the body and the header,
/// with exactly this `Message`.
fn assert_refused(case: &str, refused: &Answer, expected: &str) {
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected error code {VALIDATION_EXCEPTION}, got {:?}",
        refused.body
    );
    assert_eq!(
        refused.error_type, VALIDATION_EXCEPTION,
        "case {case:?}: expected x-amzn-errortype {VALIDATION_EXCEPTION}, got {:?}",
        refused.error_type
    );
    assert_eq!(
        refused.message(),
        Some(expected),
        "case {case:?}: expected Message {expected:?}, got {:?}",
        refused.body
    );
}

/// RULE 1: an enum value set is stated in the order this service lists for that enum,
/// whatever operation carried the rejected value and whatever member it sat at.
///
/// The rows differ along which enum the rejected value targets, which operation carried it,
/// which member it sat at and which off-enum value it carried — every enum a request member
/// of this service targets, each reached through two operations, so a per-operation,
/// per-member or per-value answer fails here. The other half of the rule — an enum this
/// service lists no order for is left as presented — is pinned by
/// [`an_enum_with_no_stated_order_is_left_as_presented`], because no request member of this
/// service targets such an enum.
#[tokio::test]
async fn an_enum_value_set_is_stated_in_the_order_this_service_publishes() {
    let router = emulator();

    // Each expected set holds exactly the enum's modelled values
    // (`smithy_query(query="shape", shape="GroupType"/"GroupScope"/"UpdateType")`), in the
    // order a refusal lists them, which for each of the three is this service's own order
    // rather than the order the model declares its members in.
    let cases: [(&str, &str, Value, &str, &str, &str); 6] = [
        (
            "GroupType on CreateGroup",
            "/Groups/CreateGroup",
            json!({"SAMAccountName": "engineering", "GroupType": "NotAGroupType"}),
            "groupType",
            "NotAGroupType",
            "[Security, Distribution]",
        ),
        (
            "the same GroupType enum reached through UpdateGroup",
            "/Groups/UpdateGroup",
            json!({"SAMAccountName": "engineering", "GroupType": "NotAGroupType"}),
            "groupType",
            "NotAGroupType",
            "[Security, Distribution]",
        ),
        (
            "GroupScope on CreateGroup",
            "/Groups/CreateGroup",
            json!({"SAMAccountName": "engineering", "GroupScope": "NotAGroupScope"}),
            "groupScope",
            "NotAGroupScope",
            "[Global, DomainLocal, BuiltinLocal, Universal]",
        ),
        (
            "the same GroupScope enum reached through UpdateGroup",
            "/Groups/UpdateGroup",
            json!({"SAMAccountName": "engineering", "GroupScope": "Planetary"}),
            "groupScope",
            "Planetary",
            "[Global, DomainLocal, BuiltinLocal, Universal]",
        ),
        (
            "UpdateType on UpdateGroup",
            "/Groups/UpdateGroup",
            json!({"SAMAccountName": "engineering", "UpdateType": "NotAnUpdateType"}),
            "updateType",
            "NotAnUpdateType",
            "[ADD, REMOVE, REPLACE]",
        ),
        (
            "the same UpdateType enum reached through UpdateUser",
            "/Users/UpdateUser",
            json!({"SAMAccountName": "jdoe", "UpdateType": "MERGE"}),
            "updateType",
            "MERGE",
            "[ADD, REMOVE, REPLACE]",
        ),
    ];

    for (what, route, body, member, rejected, value_set) in cases {
        let refused = call(&router, route, DIRECTORY, &body).await;
        let expected = one_violation(
            &format!("'{rejected}'"),
            member,
            &format!("Member must satisfy enum value set: {value_set}"),
        );
        assert_refused(what, &refused, &expected);
    }
}

/// Every order this service states holds exactly the values the model declares for that
/// enum: it reorders the set and adds nothing to it, so a refusal can never advertise a
/// value the enum does not admit, nor leave out one it does.
///
/// Read off the table itself, so a row added later is covered without being listed again
/// here; the second half pins that the table holds a row for every enum a request member of
/// this service targets.
#[test]
fn every_stated_set_holds_exactly_the_modelled_values() {
    for (modelled, stated) in STATED_ENUM_VALUE_SETS {
        assert_eq!(
            sorted(stated),
            sorted(modelled),
            "case {modelled:?}: the stated order must hold exactly the modelled values, \
             got {stated:?}"
        );
    }

    // One row per enum a request member targets, each named by its generated modelled values
    // (`crate::ops::types`'s value lists, which are the model half of a row).
    for (what, modelled) in [
        ("GroupType", GROUP_TYPE_VALUES),
        ("GroupScope", GROUP_SCOPE_VALUES),
        ("UpdateType", UPDATE_TYPE_VALUES),
    ] {
        assert!(
            STATED_ENUM_VALUE_SETS
                .iter()
                .any(|(row, _)| sorted(row) == sorted(modelled)),
            "case {what:?}: this service states an order for it, got the rows {:?}",
            STATED_ENUM_VALUE_SETS
                .iter()
                .map(|(row, _)| *row)
                .collect::<Vec<_>>()
        );
    }
}

/// An enum this service states no order for is left as presented: the table answers only
/// the enums it holds a row for.
///
/// `MemberType` is such an enum — no request member of this service targets it, so no
/// refusal states its set and nothing says this service lists it in an order of its own.
#[test]
fn an_enum_with_no_stated_order_is_left_as_presented() {
    let stated = STATED_ENUM_VALUE_SETS
        .iter()
        .find(|(modelled, _)| sorted(modelled) == sorted(MEMBER_TYPE_VALUES));
    assert!(
        stated.is_none(),
        "case \"MemberType\": no row states an order for it, got {stated:?}"
    );
}

/// RULE 2: a clause about a list quotes the list the request carried, whatever its size
/// and whichever `@length` bound it broke.
///
/// The rows differ along the element COUNT (none, one past the maximum, well past it) and
/// along which bound the count broke, over both operations that declare the member. The
/// expected value is built from the request's own elements, so a row cannot pass against a
/// count summary or against another row's list.
#[tokio::test]
async fn a_clause_about_a_list_quotes_the_list_the_request_carried() {
    let router = emulator();

    let cases: [(&str, &str, Vec<String>, String); 5] = [
        (
            "an empty list, under the @length floor, on SearchUsers",
            "/Users/SearchUsers",
            Vec::new(),
            format!("Member must have length greater than or equal to {SEARCH_ATTRIBUTES_FLOOR}"),
        ),
        (
            "an empty list, under the @length floor, on SearchGroups",
            "/Groups/SearchGroups",
            Vec::new(),
            format!("Member must have length greater than or equal to {SEARCH_ATTRIBUTES_FLOOR}"),
        ),
        (
            "one element past the @length ceiling, on SearchGroups",
            "/Groups/SearchGroups",
            valid_attributes(SEARCH_ATTRIBUTES_CEILING + 1),
            format!("Member must have length less than or equal to {SEARCH_ATTRIBUTES_CEILING}"),
        ),
        (
            "one element past the @length ceiling, on SearchUsers",
            "/Users/SearchUsers",
            valid_attributes(SEARCH_ATTRIBUTES_CEILING + 1),
            format!("Member must have length less than or equal to {SEARCH_ATTRIBUTES_CEILING}"),
        ),
        (
            "four times the @length ceiling, on SearchUsers",
            "/Users/SearchUsers",
            valid_attributes(SEARCH_ATTRIBUTES_CEILING * 4),
            format!("Member must have length less than or equal to {SEARCH_ATTRIBUTES_CEILING}"),
        ),
    ];

    for (what, route, attributes, requirement) in cases {
        let body = json!({"SearchString": "j", "SearchAttributes": attributes});
        let refused = call(&router, route, DIRECTORY, &body).await;
        let expected = one_violation(
            &format!("'{}'", rendered_list(&attributes)),
            "searchAttributes",
            &requirement,
        );
        assert_refused(what, &refused, &expected);
        assert!(
            !refused.message().unwrap_or_default().contains(" items"),
            "case {what:?}: the clause must quote the list, not count it, got {:?}",
            refused.body
        );
    }
}

/// RULE 3: a constraint one of a list's elements broke is stated ONCE at the list member,
/// quoting the whole list and naming every requirement the element shape declares.
///
/// The rows differ along which of the element shape's constraints the request broke (the
/// `@pattern`, the `@length` ceiling, the `@length` floor, two at once), how many elements
/// broke one (one, two) and where the offender sat among valid elements — and every row
/// states the SAME clause, because the clause is about the member and its element shape
/// rather than about the element that failed.
#[tokio::test]
async fn an_element_constraint_is_stated_once_at_the_list_with_the_whole_element_set() {
    let router = emulator();

    let cases: [(&str, &str, Vec<String>); 6] = [
        (
            "one element outside the element @pattern",
            "/Users/SearchUsers",
            vec!["1BadAttribute".to_string()],
        ),
        (
            "the same, on SearchGroups",
            "/Groups/SearchGroups",
            vec!["1BadAttribute".to_string()],
        ),
        (
            "one element past the element @length ceiling",
            "/Users/SearchUsers",
            vec!["A".repeat(LDAP_DISPLAY_NAME_CEILING + 1)],
        ),
        (
            "one element under the element @length floor, breaking its @pattern too",
            "/Users/SearchUsers",
            vec![String::new()],
        ),
        (
            "two offending elements",
            "/Groups/SearchGroups",
            vec!["1BadAttribute".to_string(), "2BadAttribute".to_string()],
        ),
        (
            "one offender among valid elements",
            "/Users/SearchUsers",
            vec![
                "Cn".to_string(),
                "1BadAttribute".to_string(),
                "Sn".to_string(),
            ],
        ),
    ];

    for (what, route, attributes) in cases {
        let body = json!({"SearchString": "j", "SearchAttributes": attributes});
        let refused = call(&router, route, DIRECTORY, &body).await;
        let expected = one_violation(
            &format!("'{}'", rendered_list(&attributes)),
            // The member the request carries, never a position inside it.
            "searchAttributes",
            &search_attribute_element_set(),
        );
        assert_refused(what, &refused, &expected);
        assert!(
            !refused.message().unwrap_or_default().contains(".member"),
            "case {what:?}: no clause names a path inside the list, got {:?}",
            refused.body
        );
    }
}

/// A list whose elements are all inside the element shape's constraints, and whose own
/// size is inside the list's `@length`, is NOT refused by the constraint layer: the
/// clauses above are the constraints' doing and not the renderer's.
///
/// Each published bound of `LdapDisplayNameList` is covered, with an element at each
/// published bound of `LdapDisplayName`: the assertion is that no `ValidationException` is
/// stated and the request is not refused, which is what this rule decides — whatever the
/// handler past the constraint layer then answers.
#[tokio::test]
async fn a_list_inside_every_bound_is_not_refused_as_invalid() {
    let router = emulator();

    for (what, attributes) in [
        (
            "one element, at the list's @length floor",
            valid_attributes(SEARCH_ATTRIBUTES_FLOOR),
        ),
        (
            "as many elements as the list's @length ceiling admits",
            valid_attributes(SEARCH_ATTRIBUTES_CEILING),
        ),
        (
            "an element at the element shape's @length floor",
            vec!["A".repeat(LDAP_DISPLAY_NAME_FLOOR)],
        ),
        (
            "an element at the element shape's @length ceiling",
            vec!["A".repeat(LDAP_DISPLAY_NAME_CEILING)],
        ),
    ] {
        let body = json!({"SearchString": "j", "SearchAttributes": attributes});
        let served = call(&router, "/Users/SearchUsers", DIRECTORY, &body).await;
        assert_ne!(
            served.error_code(),
            VALIDATION_EXCEPTION,
            "case {what:?}: a list inside every bound must not be refused as invalid, got {:?}",
            served.body
        );
        assert_ne!(
            served.status, 400,
            "case {what:?}: a list inside every bound must not be refused, got {:?}",
            served.body
        );
    }
}

/// The value half of a SCALAR clause is the value the request carried too: a value past
/// the length a clause would otherwise summarise is quoted in full, with no marker
/// standing in for the bytes left out.
#[tokio::test]
async fn a_scalar_clause_quotes_the_whole_value_the_request_carried() {
    let router = emulator();

    // A realm inside `Realm`'s `@pattern` (labels separated by dots) and past its
    // `@length` maximum, so the `@length` clause is the only one and it has a long value
    // to quote.
    let suffix = ".example.com";
    let label = "a".repeat(REALM_CEILING + 5 - suffix.len());
    let over_long_realm = format!("{label}{suffix}");

    let refused = call(
        &router,
        "/Groups/ListGroups",
        DIRECTORY,
        &json!({"Realm": over_long_realm}),
    )
    .await;

    let expected = one_violation(
        &format!("'{over_long_realm}'"),
        "realm",
        &format!("Member must have length less than or equal to {REALM_CEILING}"),
    );
    assert_refused("a Realm past its @length maximum", &refused, &expected);
    assert!(
        !refused.message().unwrap_or_default().contains("bytes]"),
        "the clause must quote the whole value, got {:?}",
        refused.body
    );
}
