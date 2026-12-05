// SPDX-License-Identifier: CC0-1.0

//! The ORDER the clauses about ONE member are stated in, pinned across every binding a
//! constrained member travels in.
//!
//! The rule this suite spans: when one value breaks both the `@length` bound and the
//! `@pattern` of the member that carries it, the refusal states both violations in one
//! counted `ValidationException` envelope with that member's BOUND clause before its
//! EXPRESSION clause — the order the request-validation pass evaluates them in — whatever
//! binding carried the value (a URI label, a query parameter, a body member), whichever
//! bound was broken (the minimum or the maximum) and whichever operation was called.
//! Members whose clauses are stated in several of them keep the order the operation's input
//! shape declares them.
//!
//! The rows below drive every binding the shapes that declare both classes appear in. Five
//! shapes do, each `@length 1..64`: `ScheduleGroupName` (`DeleteSchedule$GroupName`,
//! `CreateScheduleGroup$Name`, `ListSchedules$GroupName`), `Name`
//! (`DeleteSchedule$Name`), `NamePrefix` (`ListSchedules$NamePrefix`) and
//! `ScheduleGroupNamePrefix` (`ListScheduleGroups$NamePrefix`), which declare
//! `@pattern ^[0-9a-zA-Z-_.]+$`, and `ClientToken` (`DeleteSchedule$ClientToken`,
//! `CreateScheduleGroup$ClientToken`), which declares `@pattern ^[a-zA-Z0-9-_]+$` — read off
//! `smithy_query(query="operation", operation="DeleteSchedule,CreateScheduleGroup,ListSchedules,ListScheduleGroups")`.
//! Every row is a REFUSAL answered before the request is resolved against anything this
//! service holds, so no row needs a schedule or a group to exist.

use crate::wire_harness::{
    call, clause, envelope, error_code, error_message, pattern_requirement, scheduler_router,
};

/// The expression `ScheduleGroupName`, `Name` and `NamePrefix` each declare, as this service
/// publishes it: the modelled `@pattern` without the whole-value anchors the model writes it
/// with. Source: `smithy_query(query="shape", shape="com.amazonaws.scheduler#ScheduleGroupName")`.
const NAME_PATTERN: &str = "[0-9a-zA-Z-_.]+";

/// The same for `ClientToken`. Source: `smithy_query(query="shape",
/// shape="com.amazonaws.scheduler#ClientToken")`.
const TOKEN_PATTERN: &str = "[a-zA-Z0-9-_]+";

/// The inclusive `@length` maximum every one of those shapes declares.
const MAX_LENGTH: usize = 64;

/// A character outside BOTH expressions, so a value carrying it breaks the pattern whatever
/// the member targets. Unreserved in a URI, so it survives a query parameter unencoded.
const OUTSIDE: char = '~';

/// The requirement sentence a `@length` minimum states.
fn min_length(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The requirement sentence a `@length` maximum states.
fn max_length(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The `Message` the refusal of `body` on `uri` carries, asserting the status and the error
/// code every row of this suite shares.
async fn refusal_message(
    case: &str,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> String {
    let router = scheduler_router();
    let (status, answer) = call(&router, method, uri, body).await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {answer}"
    );
    error_message(&answer)
}

/// A value of `length` characters the expressions admit.
fn admitted(length: usize) -> String {
    "a".repeat(length)
}

/// A value of `length` characters that ends in a character the expressions refuse.
fn outside(length: usize) -> String {
    format!("{}{OUTSIDE}", "a".repeat(length.saturating_sub(1)))
}

/// One refused request: the case, the method and the URI, the body, the member path a
/// clause names, the value submitted, and the requirements that value breaks in the order
/// they are stated.
type Row = (
    String,
    &'static str,
    String,
    Option<serde_json::Value>,
    &'static str,
    String,
    Vec<String>,
);

#[tokio::test]
async fn one_members_bound_clause_precedes_its_expression_clause_in_every_binding() {
    let over_long_admitted = admitted(MAX_LENGTH + 1);
    let over_long_outside = outside(MAX_LENGTH + 1);
    let one_outside = outside(1);
    // (case, method, URI, body, the member path a clause names, the value submitted, the
    // requirements that value breaks in the order they are stated)
    let rows: Vec<Row> = vec![
        (
            "DeleteSchedule with an empty groupName query parameter".to_string(),
            "DELETE",
            "/schedules/clause-order?groupName=".to_string(),
            None,
            "groupName",
            String::new(),
            vec![min_length(1), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "DeleteSchedule with a groupName past the maximum and outside the expression"
                .to_string(),
            "DELETE",
            format!("/schedules/clause-order?groupName={over_long_outside}"),
            None,
            "groupName",
            over_long_outside.clone(),
            vec![max_length(MAX_LENGTH), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "DeleteSchedule with a groupName past the maximum the expression admits".to_string(),
            "DELETE",
            format!("/schedules/clause-order?groupName={over_long_admitted}"),
            None,
            "groupName",
            over_long_admitted.clone(),
            vec![max_length(MAX_LENGTH)],
        ),
        (
            "DeleteSchedule with a groupName inside the bounds and outside the expression"
                .to_string(),
            "DELETE",
            format!("/schedules/clause-order?groupName={one_outside}"),
            None,
            "groupName",
            one_outside.clone(),
            vec![pattern_requirement(NAME_PATTERN)],
        ),
        (
            "DeleteSchedule with an empty clientToken query parameter".to_string(),
            "DELETE",
            "/schedules/clause-order?clientToken=".to_string(),
            None,
            "clientToken",
            String::new(),
            vec![min_length(1), pattern_requirement(TOKEN_PATTERN)],
        ),
        (
            "DeleteSchedule with a name label past the maximum and outside the expression"
                .to_string(),
            "DELETE",
            format!("/schedules/{over_long_outside}"),
            None,
            "name",
            over_long_outside.clone(),
            vec![max_length(MAX_LENGTH), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "CreateScheduleGroup with an empty clientToken body member".to_string(),
            "POST",
            "/schedule-groups/clause-order".to_string(),
            Some(serde_json::json!({ "ClientToken": "" })),
            "clientToken",
            String::new(),
            vec![min_length(1), pattern_requirement(TOKEN_PATTERN)],
        ),
        (
            "CreateScheduleGroup with a clientToken past the maximum and outside the expression"
                .to_string(),
            "POST",
            "/schedule-groups/clause-order".to_string(),
            Some(serde_json::json!({ "ClientToken": over_long_outside.clone() })),
            "clientToken",
            over_long_outside.clone(),
            vec![max_length(MAX_LENGTH), pattern_requirement(TOKEN_PATTERN)],
        ),
        (
            "CreateScheduleGroup with a name label outside the expression".to_string(),
            "POST",
            format!("/schedule-groups/{one_outside}"),
            None,
            "name",
            one_outside.clone(),
            vec![pattern_requirement(NAME_PATTERN)],
        ),
        (
            "ListSchedules with an empty group query parameter".to_string(),
            "GET",
            "/schedules?ScheduleGroup=".to_string(),
            None,
            "groupName",
            String::new(),
            vec![min_length(1), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "ListSchedules with an empty name prefix query parameter".to_string(),
            "GET",
            "/schedules?NamePrefix=".to_string(),
            None,
            "namePrefix",
            String::new(),
            vec![min_length(1), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "ListSchedules with a name prefix past the maximum and outside the expression"
                .to_string(),
            "GET",
            format!("/schedules?NamePrefix={over_long_outside}"),
            None,
            "namePrefix",
            over_long_outside.clone(),
            vec![max_length(MAX_LENGTH), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "ListScheduleGroups with an empty name prefix query parameter".to_string(),
            "GET",
            "/schedule-groups?NamePrefix=".to_string(),
            None,
            "namePrefix",
            String::new(),
            vec![min_length(1), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "ListScheduleGroups with a name prefix past the maximum and outside the expression"
                .to_string(),
            "GET",
            format!("/schedule-groups?NamePrefix={over_long_outside}"),
            None,
            "namePrefix",
            over_long_outside.clone(),
            vec![max_length(MAX_LENGTH), pattern_requirement(NAME_PATTERN)],
        ),
        (
            "ListScheduleGroups with a name prefix past the maximum the expression admits"
                .to_string(),
            "GET",
            format!("/schedule-groups?NamePrefix={over_long_admitted}"),
            None,
            "namePrefix",
            over_long_admitted.clone(),
            vec![max_length(MAX_LENGTH)],
        ),
    ];

    for (case, method, uri, body, path, value, requirements) in rows {
        let message = refusal_message(&case, method, &uri, body).await;
        let expected = envelope(
            &requirements
                .iter()
                .map(|requirement| clause(&value, path, requirement))
                .collect::<Vec<String>>(),
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn several_members_keep_the_declared_member_order_around_each_bound_clause() {
    // `DeleteScheduleInput` declares `Name`, then `GroupName`, then `ClientToken`
    // (`smithy_query(query="operation", operation="DeleteSchedule")`), so a request breaking
    // both constraints of two of them states four clauses: the members in that declared
    // order, and each member's bound clause before its expression clause.
    let case = "DeleteSchedule with an empty groupName and an empty clientToken";
    let message = refusal_message(
        case,
        "DELETE",
        "/schedules/clause-order?groupName=&clientToken=",
        None,
    )
    .await;
    let expected = envelope(&[
        clause("", "groupName", &min_length(1)),
        clause("", "groupName", &pattern_requirement(NAME_PATTERN)),
        clause("", "clientToken", &min_length(1)),
        clause("", "clientToken", &pattern_requirement(TOKEN_PATTERN)),
    ]);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}
