// SPDX-License-Identifier: CC0-1.0

//! What the dashboard operations report about a FIELD whose value breaks their rule.
//!
//! The rule under test: **a field refusal is the whole answer about that field — every rule the
//! value broke is reported, as one newline-terminated sentence each, in one order** — so a
//! caller that repairs what the refusal names is not refused again for a violation the same
//! call already knew about.
//!
//! "The maximum length is 255, and valid characters are A-Z, a-z, 0-9, \"-\", and \"_\"."
//! (`smithy_query(query="doc",shape="PutDashboardInput",member="DashboardName")`) — two rules
//! over one value, which a single value can break at once, and the model carries no `pattern`
//! or `length` for the member (`GetDashboardInput$DashboardName` is a bare required string), so
//! the service answers them. The class is `InvalidParameterValueException` (HTTP 400,
//! `awsQueryError` code `InvalidParameterValue`, "The value of an input parameter is bad or
//! out-of-range.").
//!
//! The rows differ along WHICH rules one value breaks (the character set, the length bound,
//! both at once, the length floor), along the member the value arrives in — every member of
//! this service that carries a dashboard name or a prefix of one — and along the length of the
//! value at and past the published bound.

use serde_json::{json, Value};

use crate::harness::{build_router, call, error_code, error_message, ok};

/// The published bound on a dashboard name: 255 characters.
const MAX_NAME_LEN: usize = 255;

/// The class a bad field value is refused under, as the JSON wire names the shape.
const PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// Which rules one value breaks. Listed per row rather than derived, so the table states what
/// each value is a case OF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Broken {
    /// No rule: the value is a name.
    Nothing,
    /// The character set only.
    Characters,
    /// The length bound only.
    Length,
    /// The character set and the length bound at once.
    CharactersAndLength,
    /// The length FLOOR: a value of no characters names nothing.
    Floor,
}

impl Broken {
    /// The sentences a refusal must carry for these violations, concatenated in the order the
    /// service states them, or `None` when the value breaks no rule.
    fn message(self, field: &str) -> Option<String> {
        match self {
            Self::Nothing => None,
            Self::Characters => Some(outside_the_set(field)),
            Self::Length => Some(over_the_bound(field)),
            Self::CharactersAndLength => Some(outside_the_set(field) + &over_the_bound(field)),
            Self::Floor => Some(under_the_floor(field)),
        }
    }
}

/// The sentence for a value built from a character the field does not admit.
fn outside_the_set(field: &str) -> String {
    format!(
        "The value for field {field} contains invalid characters. It can only contain \
         alphanumerics, dash (-) and underscore (_).\n"
    )
}

/// The sentence for a value longer than the field may carry.
fn over_the_bound(field: &str) -> String {
    format!(
        "The value for field {field} is too long. It must have length less than or equal to \
         {MAX_NAME_LEN}.\n"
    )
}

/// The sentence for a value shorter than the field may carry.
fn under_the_floor(field: &str) -> String {
    format!(
        "The value for field {field} is too short. It must have length greater than or equal \
         to 1.\n"
    )
}

/// One value every name-carrying member below is asked with.
struct ValueRow {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    /// The value itself.
    value: String,
    /// The rules it breaks.
    broken: Broken,
}

/// The values a NAME member is asked with: rows at and past the published bound, inside and
/// outside the character set, and a value breaking both rules at once.
fn name_values() -> Vec<ValueRow> {
    vec![
        ValueRow {
            case: "a name the rule admits",
            value: "fleet-view_1".to_string(),
            broken: Broken::Nothing,
        },
        ValueRow {
            case: "255 characters, the published bound",
            value: "n".repeat(MAX_NAME_LEN),
            broken: Broken::Nothing,
        },
        ValueRow {
            case: "256 characters, one past the bound",
            value: "n".repeat(MAX_NAME_LEN + 1),
            broken: Broken::Length,
        },
        ValueRow {
            case: "a character the set does not admit",
            value: "my dashboard".to_string(),
            broken: Broken::Characters,
        },
        ValueRow {
            case: "the period only a prefix may carry",
            value: "my.dashboard".to_string(),
            broken: Broken::Characters,
        },
        ValueRow {
            case: "both rules broken at once, one character past the bound",
            value: "bad:name".to_string() + &"n".repeat(MAX_NAME_LEN - 7),
            broken: Broken::CharactersAndLength,
        },
        ValueRow {
            case: "both rules broken at once, far past the bound",
            value: "bad:dashboard/name#".repeat(20) + "!",
            broken: Broken::CharactersAndLength,
        },
        ValueRow {
            case: "no characters at all",
            value: String::new(),
            broken: Broken::Floor,
        },
    ]
}

/// One member that carries a dashboard name: the operation, the field a refusal names, and how
/// a request carrying `value` in it is built.
type NamingMember = (&'static str, &'static str, fn(&str) -> Value);

/// Every member of this service that carries a dashboard NAME.
fn naming_members() -> Vec<NamingMember> {
    vec![
        ("GetDashboard", "DashboardName", |value| {
            json!({"DashboardName": value})
        }),
        ("PutDashboard", "DashboardName", |value| {
            json!({"DashboardName": value, "DashboardBody": "{}"})
        }),
        ("DeleteDashboards", "DashboardNames", |value| {
            json!({"DashboardNames": [value]})
        }),
    ]
}

#[tokio::test]
async fn a_dashboard_name_refusal_reports_every_rule_the_value_broke() {
    let router = build_router();
    // One dashboard no row names, so "the refused call changed nothing" is asserted against
    // something rather than against emptiness.
    let bystander = "bystander";
    ok(
        &router,
        "PutDashboard",
        &json!({"DashboardName": bystander, "DashboardBody": "{}"}),
    )
    .await;

    for (operation, field, build) in naming_members() {
        for row in name_values() {
            let case = format!("{operation} {field}: {}", row.case);
            let request = build(&row.value);
            let (status, body) = call(&router, operation, &request).await;
            match row.broken.message(field) {
                Some(expected) => {
                    assert_eq!(
                        (status, error_code(&body).as_str()),
                        (400, PARAMETER_VALUE),
                        "case {case:?}: expected HTTP 400 {PARAMETER_VALUE}, got {status} with \
                         {body}"
                    );
                    let message = error_message(&body);
                    assert_eq!(
                        message, expected,
                        "case {case:?}: expected {expected:?}, got {message:?}"
                    );
                }
                None => {
                    assert_ne!(
                        (status, error_code(&body).as_str()),
                        (400, PARAMETER_VALUE),
                        "case {case:?}: a value the rule admits is no bad parameter value, got \
                         {status} with {body}"
                    );
                }
            }
            // Whatever the answer, the dashboard no row names is still held.
            let listed = ok(&router, "ListDashboards", &json!({})).await;
            let names: Vec<&str> = listed["DashboardEntries"]
                .as_array()
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| entry.get("DashboardName").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                names.contains(&bystander),
                "case {case:?}: the dashboard the call did not name must still be held, got \
                 {listed}"
            );
        }
    }
}

#[tokio::test]
async fn the_list_prefix_reports_every_rule_its_value_broke_too() {
    let router = build_router();
    // A prefix is the opening characters of a name, so the empty prefix selects every dashboard
    // and the floor a NAME has does not apply to it; the other two rules do.
    let rows: Vec<ValueRow> = vec![
        ValueRow {
            case: "no characters at all, which selects every dashboard",
            value: String::new(),
            broken: Broken::Nothing,
        },
        ValueRow {
            case: "a prefix the rule admits",
            value: "fleet".to_string(),
            broken: Broken::Nothing,
        },
        ValueRow {
            case: "a character the set does not admit",
            value: "team/".to_string(),
            broken: Broken::Characters,
        },
        ValueRow {
            case: "256 characters, one past the bound",
            value: "n".repeat(MAX_NAME_LEN + 1),
            broken: Broken::Length,
        },
        ValueRow {
            case: "both rules broken at once",
            value: "team/".repeat(60),
            broken: Broken::CharactersAndLength,
        },
    ];

    for row in rows {
        let case = format!("ListDashboards DashboardNamePrefix: {}", row.case);
        let (status, body) = call(
            &router,
            "ListDashboards",
            &json!({"DashboardNamePrefix": row.value}),
        )
        .await;
        match row.broken.message("DashboardNamePrefix") {
            Some(expected) => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, PARAMETER_VALUE),
                    "case {case:?}: expected HTTP 400 {PARAMETER_VALUE}, got {status} with {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a prefix the rule admits is served, got {status} with {body}"
                );
            }
        }
    }
}
