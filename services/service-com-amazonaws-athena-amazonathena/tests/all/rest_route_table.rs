// SPDX-License-Identifier: CC0-1.0

//! The route table this crate's suites drive the emulator through, against the model's own.
//!
//! THE RULE UNDER TEST: `crate::harness::ROUTES` says, for every operation this service binds,
//! which HTTP method and URI template `restJson1` names it by. A suite's call is only a call to
//! the operation it names if that row agrees with the model — a row naming the wrong template
//! would quietly drive another operation, or none — so the table is checked against the
//! contract the scaffold renders from the model (`crate::harness::operation_contracts`, the one
//! reader of that document) rather than trusted.
//!
//! The document is read at COMPILE time, so this suite cannot drift from the crate it checks.

/// RULE: the harness holds exactly one row per operation the model binds, with that
/// operation's own method and URI template.
#[test]
fn the_harness_route_table_is_the_models_own() {
    let modelled = crate::harness::operation_contracts();
    assert!(
        modelled.len() > 1,
        "the operation contract must list routes, got {}",
        modelled.len()
    );

    for contract in &modelled {
        let operation = contract.operation.as_str();
        let row = crate::harness::route_of(operation).unwrap_or_else(|| {
            panic!("case {operation:?}: the harness must hold a route for every bound operation")
        });
        assert_eq!(
            (row.method, row.uri),
            (contract.method.as_str(), contract.uri.as_str()),
            "case {operation:?}: expected the route {} {}, got {} {}",
            contract.method,
            contract.uri,
            row.method,
            row.uri
        );
    }

    let names: Vec<&str> = modelled
        .iter()
        .map(|contract| contract.operation.as_str())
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

/// The `Input:` line the contract gives `operation`, or the empty string for an operation whose
/// input has no members at all.
fn operation_input(operation: &str) -> String {
    crate::harness::operation_contracts()
        .into_iter()
        .find(|contract| contract.operation == operation)
        .map(|contract| contract.input)
        .unwrap_or_default()
}
