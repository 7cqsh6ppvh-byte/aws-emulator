// SPDX-License-Identifier: CC0-1.0

//! Which members `ListConfigurationCheckOperations` filters by, driven over the wire.
//!
//! Every case goes through the real router (the harness `tests/all/application_lifecycle.rs`
//! owns), so the restJson1 routing, the boundary constraint validation, the handler and
//! the response serialization all run exactly as they do in the emulator binary. Nothing
//! reaches into `crate::state` directly: what a row reports is read off the listing
//! itself, and every expectation is stated over that.
//!
//! RULE under test: a filtered listing admits as `Filter$Name` exactly the string-valued
//! members of the shape it returns, and compares a filter against the very value the
//! reported row carries for that member — so every value a row shows can be filtered by,
//! a member the row reports nothing for matches no filter, and a name the shape does not
//! give as a string member is refused as `ValidationException` (HTTP 400) naming the
//! catalogue.
//!
//! The rows span what the rule generalises over: every string-valued member of
//! `ConfigurationCheckOperation` (its identifiers, its status, its status message and
//! both of its prose members), every `FilterOperator` the model declares, each distinct
//! value the rows report for a member and a value none of them reports, a member no row
//! reports at all, values short enough to compare whole and prose longer than the
//! modelled `Filter$Value` bound compared by its leading characters, and, as the refused
//! rows, the shape's non-string members, a member of another listing's shape, a name in
//! the wrong case and a name no shape carries.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::{
    CONFIGURATION_CHECK_TYPE_VALUES, FILTER_OPERATOR_VALUES,
};
use service_com_amazonaws_ssmsap_ssmsap::state::{
    CONFIGURATION_CHECK_FILTER_NAMES, FILTER_VALUE_MAX_LENGTH,
};

use crate::application_lifecycle::{Emulator, Reply};
use crate::configuration_checks::{field, settle, started, string_field};
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// The application the rows are started against.
const APPLICATION: &str = "HDB-CHECK-FILTERS";

/// `ConfigurationCheckOperationListingMode$ALL_OPERATIONS`, as the model spells it: every
/// run of every check, so the rows a filter is judged over are all of them.
const ALL_OPERATIONS: &str = "ALL_OPERATIONS";

/// The string-valued members the model gives `ConfigurationCheckOperation`, the shape
/// `ListConfigurationCheckOperations` returns — `smithy_query(query="shape",
/// shape="ConfigurationCheckOperation")`: `Id` and `ApplicationId` target strings,
/// `Status` and `ConfigurationCheckId` string enums, and `StatusMessage`,
/// `ConfigurationCheckName` and `ConfigurationCheckDescription` target `String`. Its
/// other members are two timestamps and a structure, so no single string of a row
/// answers a filter on them.
///
/// Written out here rather than read off the crate, so the crate's catalogue is checked
/// against the model instead of against itself.
const STRING_VALUED_MEMBERS: &[&str] = &[
    "Id",
    "ApplicationId",
    "Status",
    "StatusMessage",
    "ConfigurationCheckId",
    "ConfigurationCheckName",
    "ConfigurationCheckDescription",
];

/// The members `ConfigurationCheckOperation` gives that are NOT string-valued, from the
/// same query: two timestamps and the rule-status structure.
const NON_STRING_MEMBERS: &[&str] = &["StartTime", "EndTime", "RuleStatusCounts"];

/// A `Filter$Value` no row reports for any member, inside the modelled length bound.
const UNREPORTED_VALUE: &str = "no-row-reports-this-value";

/// One `ListConfigurationCheckOperations` request.
async fn list_checks(emulator: &Emulator, body: Value) -> Reply {
    emulator
        .send("/list-configuration-check-operations", body)
        .await
}

/// The `ConfigurationCheckOperations` of a listing reply.
fn listed(reply: &Reply) -> Vec<Value> {
    reply
        .member("ConfigurationCheckOperations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `Id`s of some rows, as a set: the listing is ordered by `Id`, so a set is what a
/// selection is stated over.
fn id_set(rows: &[Value]) -> BTreeSet<String> {
    rows.iter().map(|row| string_field(row, "Id")).collect()
}

/// Start the whole modelled catalogue of checks against a fresh application, wait out the
/// clock, and return the rows the unfiltered listing reports for it.
async fn settled_rows(emulator: &Emulator) -> Vec<Value> {
    emulator.with_application(APPLICATION).await;
    let reply = emulator
        .start_checks(json!({"ApplicationId": APPLICATION}))
        .await;

    assert_eq!(
        reply.status, 200,
        "expected 200 from StartConfigurationChecks, got {reply:?}"
    );
    assert_eq!(
        started(&reply).len(),
        CONFIGURATION_CHECK_TYPE_VALUES.len(),
        "expected one started operation per modelled check, got {reply:?}"
    );
    settle().await;

    let reply = list_checks(
        emulator,
        json!({"ApplicationId": APPLICATION, "ListMode": ALL_OPERATIONS}),
    )
    .await;
    assert_eq!(reply.status, 200, "expected 200 from the listing, got {reply:?}");
    let rows = listed(&reply);
    assert_eq!(
        rows.len(),
        CONFIGURATION_CHECK_TYPE_VALUES.len(),
        "expected one row per started check, got {rows:?}"
    );
    rows
}

/// The value `row` reports for `member`, or `None` when it reports none.
fn reported(row: &Value, member: &str) -> Option<String> {
    field(row, member)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Send one filtered listing and assert it reports EXACTLY the rows whose reported value
/// for `name` satisfies the filter — the rule, restated over what the unfiltered listing
/// showed, with a row that reports nothing for the member matching nothing.
async fn assert_selects(
    emulator: &Emulator,
    rows: &[Value],
    name: &str,
    operator: &str,
    value: &str,
) -> BTreeSet<String> {
    let case = format!("{name} {operator} {value}");
    assert!(
        value.chars().count() <= FILTER_VALUE_MAX_LENGTH,
        "case {case:?}: the row's value must be inside the modelled bound of \
         {FILTER_VALUE_MAX_LENGTH} characters, got {}",
        value.chars().count()
    );

    let expected: BTreeSet<String> = rows
        .iter()
        .filter(|row| match reported(row, name) {
            None => false,
            Some(actual) => value.split(',').any(|wanted| match operator {
                "Equals" => actual == wanted,
                "GreaterThanOrEquals" => actual.as_str() >= wanted,
                "LessThanOrEquals" => actual.as_str() <= wanted,
                other => panic!("case {case:?}: unmodelled operator {other:?}"),
            }),
        })
        .map(|row| string_field(row, "Id"))
        .collect();

    let reply = list_checks(
        emulator,
        json!({
            "ApplicationId": APPLICATION,
            "ListMode": ALL_OPERATIONS,
            "Filters": [{"Name": name, "Value": value, "Operator": operator}],
        }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200, got {}: {:?}",
        reply.status, reply.body
    );
    let selected = id_set(&listed(&reply));
    assert_eq!(
        selected, expected,
        "case {case:?}: expected exactly the rows the filter selects, got {selected:?}"
    );
    selected
}

/// RULE: the crate's catalogue of filter names for this listing is exactly the set of
/// string-valued members of the shape the listing returns — nothing the model gives is
/// missing from it, and nothing it holds is absent from the model.
#[test]
fn the_catalogue_is_the_string_valued_members_of_the_reported_shape() {
    assert_eq!(
        CONFIGURATION_CHECK_FILTER_NAMES, STRING_VALUED_MEMBERS,
        "the catalogue must hold every string-valued member of the returned shape and \
         nothing else, spelled as the model spells them, got {CONFIGURATION_CHECK_FILTER_NAMES:?}"
    );
    let catalogue: BTreeSet<&str> = CONFIGURATION_CHECK_FILTER_NAMES.iter().copied().collect();
    for member in NON_STRING_MEMBERS {
        assert!(
            !catalogue.contains(member),
            "case {member:?}: a member that is not string-valued is not filterable, got \
             {catalogue:?}"
        );
    }
}

/// RULE: a filter on any string-valued member of the reported shape selects exactly the
/// rows whose reported value for it satisfies the filter — so a value a row shows selects
/// that row, and a value no row shows selects none.
#[tokio::test]
async fn a_filter_selects_by_the_value_the_row_reports() {
    let emulator = Emulator::new();
    let rows = settled_rows(&emulator).await;

    // What the rows report for each member of the shape, read off the listing rather
    // than assumed, and over the members the MODEL gives rather than the catalogue the
    // crate admits.
    let mut values: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for member in STRING_VALUED_MEMBERS {
        values.insert(
            *member,
            rows.iter().filter_map(|row| reported(row, member)).collect(),
        );
    }

    // The prose members are what the listing reports beside the identifiers, so the
    // rows really do exercise a filter on them rather than on an absent member.
    for member in ["ConfigurationCheckName", "ConfigurationCheckDescription"] {
        let reported = values.get(member).cloned().unwrap_or_default();
        assert_eq!(
            reported.len(),
            CONFIGURATION_CHECK_TYPE_VALUES.len(),
            "case {member:?}: every row must report its own value for this member, got \
             {reported:?}"
        );
    }

    for member in STRING_VALUED_MEMBERS {
        let reported = values.get(member).cloned().unwrap_or_default();
        for value in &reported {
            // A value longer than the modelled `Filter$Value` bound cannot be compared
            // whole; its leading characters are compared by the ordering operators below.
            if value.chars().count() > FILTER_VALUE_MAX_LENGTH {
                continue;
            }
            let selected = assert_selects(&emulator, &rows, member, "Equals", value).await;
            assert!(
                !selected.is_empty(),
                "case {member:?} {value:?}: a value a row reports must select it"
            );
        }
        // A value no row reports selects none, whatever the member — including a member
        // no row reports at all, which nothing matches.
        let selected = assert_selects(&emulator, &rows, member, "Equals", UNREPORTED_VALUE).await;
        assert!(
            selected.is_empty(),
            "case {member:?}: no row reports {UNREPORTED_VALUE:?}, got {selected:?}"
        );
    }

    // `StatusMessage` explains a non-success status, so a settled run reports none: the
    // filter is served and selects nothing rather than being refused.
    let status_messages = values.get("StatusMessage").cloned().unwrap_or_default();
    assert!(
        status_messages.is_empty(),
        "a settled run has nothing to explain, got {status_messages:?}"
    );
}

/// RULE: every operator the model declares compares the value the row reports — exact
/// equality for `Equals`, lexicographic order for the two ordering operators — over every
/// string-valued member, including prose longer than the modelled `Filter$Value` bound,
/// which a filter can only compare by as many of its leading characters as the bound
/// admits.
#[tokio::test]
async fn every_modelled_operator_compares_the_reported_value() {
    let emulator = Emulator::new();
    let rows = settled_rows(&emulator).await;

    for member in STRING_VALUED_MEMBERS {
        let mut bounds: BTreeSet<String> = rows
            .iter()
            .filter_map(|row| reported(row, member))
            .map(|value| value.chars().take(FILTER_VALUE_MAX_LENGTH).collect())
            .collect();
        // A value none of the rows reports, to pin the comparison from outside the set.
        bounds.insert(UNREPORTED_VALUE.to_string());
        for value in &bounds {
            // Read off the model's own enum, so an operator added to it is exercised
            // here instead of going untested.
            for operator in FILTER_OPERATOR_VALUES {
                assert_selects(&emulator, &rows, member, operator, value).await;
            }
        }
    }
}

/// RULE: a name the reported shape does not give as a string-valued member is refused as
/// `ValidationException` (HTTP 400) naming the catalogue the listing could have used.
#[tokio::test]
async fn a_name_outside_the_catalogue_is_refused() {
    let emulator = Emulator::new();
    let rows = settled_rows(&emulator).await;
    let some_value = reported(
        rows.first().expect("the catalogue started a row"),
        "ConfigurationCheckId",
    )
    .expect("a row reports the check it ran");

    // Rows: each non-string member of this shape, a member of another listing's shape,
    // every filterable member in the wrong case (filter names are case-sensitive, as
    // `Filter$Name`'s documentation states), and a name no shape of this service carries.
    let mut refused: Vec<String> = NON_STRING_MEMBERS.iter().map(|m| (*m).to_string()).collect();
    refused.push("DiscoveryStatus".to_string());
    refused.push("NotAMember".to_string());
    for member in STRING_VALUED_MEMBERS {
        refused.push(member.to_lowercase());
    }

    let expected_catalogue = CONFIGURATION_CHECK_FILTER_NAMES.join(", ");
    for name in refused {
        let reply = list_checks(
            &emulator,
            json!({
                "ApplicationId": APPLICATION,
                "Filters": [{"Name": name, "Value": some_value, "Operator": "Equals"}],
            }),
        )
        .await;
        assert_eq!(
            reply.status, 400,
            "case {name:?}: expected 400, got {}: {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.code(),
            VALIDATION_EXCEPTION,
            "case {name:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
        );
        let actual = message(&reply);
        let expected = format!("Filter Name must be one of {expected_catalogue}, but was {name}");
        assert_eq!(
            actual, expected,
            "case {name:?}: expected {expected:?}, got {actual:?}"
        );
    }
}
