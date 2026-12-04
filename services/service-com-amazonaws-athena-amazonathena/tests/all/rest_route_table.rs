// SPDX-License-Identifier: CC0-1.0

//! The route table this crate's suites drive the emulator through, against the model's own.
//!
//! THE RULE UNDER TEST: `crate::harness::ROUTES` says, for every operation this service binds,
//! which HTTP method and URI template `restJson1` names it by. A suite's call is only a call to
//! the operation it names if that row agrees with the model — a row naming the wrong template
//! would quietly drive another operation, or none — so the table is checked against the
//! contract the scaffold renders from the model (`OPERATIONS.md`) rather than trusted.
//!
//! The document is read at COMPILE time, so this suite cannot drift from the crate it checks.

/// The operation contract, as the scaffold renders it from this service's Smithy model.
const OPERATIONS: &str = include_str!("../../OPERATIONS.md");

/// The method and URI template `OPERATIONS` gives each operation it lists.
///
/// The document names each operation in an `## <Operation>` heading and gives its route in the
/// `- **Route:** `<METHOD> <URI> -> <status>`` line under it, so the parse pairs each route
/// line with the heading above it.
fn modelled_routes() -> Vec<(String, String, String)> {
    let mut routes: Vec<(String, String, String)> = Vec::new();
    let mut operation: Option<&str> = None;
    for line in OPERATIONS.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            operation = Some(heading.trim());
            continue;
        }
        let Some(route) = line.strip_prefix("- **Route:** `") else {
            continue;
        };
        let route = route.trim_end_matches('`');
        let route = route.split(" -> ").next().unwrap_or(route);
        let (method, uri) = route
            .split_once(' ')
            .unwrap_or_else(|| panic!("the route {route:?} names a method and a URI"));
        let operation = operation
            .unwrap_or_else(|| panic!("the route {route:?} sits under an operation heading"));
        routes.push((
            operation.to_string(),
            method.to_string(),
            uri.to_string(),
        ));
    }
    routes
}

/// RULE: the harness holds exactly one row per operation the model binds, with that
/// operation's own method and URI template.
#[test]
fn the_harness_route_table_is_the_models_own() {
    let modelled = modelled_routes();
    assert!(
        modelled.len() > 1,
        "the operation contract must list routes, got {}",
        modelled.len()
    );

    for (operation, method, uri) in &modelled {
        let row = crate::harness::route_of(operation).unwrap_or_else(|| {
            panic!("case {operation:?}: the harness must hold a route for every bound operation")
        });
        assert_eq!(
            (row.method, row.uri),
            (method.as_str(), uri.as_str()),
            "case {operation:?}: expected the route {method} {uri}, got {} {}",
            row.method,
            row.uri
        );
    }

    let names: Vec<&str> = modelled
        .iter()
        .map(|(operation, _, _)| operation.as_str())
        .collect();
    for row in crate::harness::ROUTES {
        assert!(
            names.contains(&row.operation),
            "case {:?}: the harness holds a route for an operation the model does not bind",
            row.operation
        );
    }
    assert_eq!(
        crate::harness::ROUTES.len(),
        modelled.len(),
        "the harness must hold exactly one row per bound operation, got {} against {}",
        crate::harness::ROUTES.len(),
        modelled.len()
    );
}

/// RULE: every `{Member}` a row's template names is a member the model binds to the path of
/// that operation, and the members a row names for the query string and for a header are
/// bound there — which the contract marks with `@httpLabel`, `@httpQuery` and `@httpHeader`.
#[test]
fn every_member_a_row_routes_is_one_the_model_binds_there() {
    for row in crate::harness::ROUTES {
        let input = operation_input(row.operation);
        for segment in row.uri.split('/') {
            let Some(member) = segment
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            else {
                continue;
            };
            assert!(
                input.contains(&format!("`{member}` (")) && input.contains("@httpLabel"),
                "case {:?}: {member} must be a member the model binds to the path, got {input:?}",
                row.operation
            );
        }
        for member in row.query {
            assert!(
                input.contains(&format!("@httpQuery({member})")),
                "case {:?}: {member} must be a member the model binds to the query string, got \
                 {input:?}",
                row.operation
            );
        }
        for (member, _) in row.headers {
            assert!(
                input.contains(&format!("@httpHeader({member})")),
                "case {:?}: {member} must be a member the model binds to a header, got \
                 {input:?}",
                row.operation
            );
        }
    }
}

/// The `Input:` line `OPERATIONS` gives `operation`, or the empty string for an operation whose
/// input has no members at all.
fn operation_input(operation: &str) -> String {
    let mut named = false;
    for line in OPERATIONS.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            named = heading.trim() == operation;
            continue;
        }
        if named {
            if let Some(input) = line.strip_prefix("- **Input:** ") {
                return input.to_string();
            }
        }
    }
    String::new()
}
