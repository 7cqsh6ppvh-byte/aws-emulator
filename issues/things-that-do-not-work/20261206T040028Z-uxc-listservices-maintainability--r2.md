Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: ce04c57e4b46610d6aa6a09b5c3dee6e97550098

# The ListServices nextToken rule is re-derived in two test suites instead of stated once beside the crate's other shared expectations

_Filed: 2026-12-06T04:00:28Z_
_Operation: ListServices | Class: maintainability_

> _Note: this issue was identified against the code base at commit `ce04c57e4b46610d6aa6a09b5c3dee6e97550098`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states its shared test expectations in one place by design, and `is_legal_service` / `reported` / `answer` / `prime` live there. But the two rules a `ListServices` nextToken row is judged by are implemented TWICE, byte-for-byte, in two separate suites:

1. `assert_well_formed_token` — the computation that re-checks a row against the modelled `NextToken` `@length(32, 512)` and `@pattern ^[-A-Za-z0-9+/_]+=*$` (the length range check, the split at the first `=`, the charset predicate over the body bytes, the all-`=` check over the padding). It exists identically in `tests/all/account_customizations.rs:429` and `tests/all/page_cursor_positions.rs:44`; the only textual difference is the first parameter's name (`name` vs `case`).
2. `pagination_token_message` — the template of the refusal both suites assert, at `tests/all/account_customizations.rs:418` and `tests/all/page_cursor_positions.rs:33`.

The two copies can drift: if the modelled constraint (or the handler's refusal template in `src/ops/list_services.rs:144`) changes, one suite can be updated and the other left asserting the old rule, and the suite left behind would then "accidentally exercise the member validator instead of the cursor guard" — exactly the failure mode its own doc comment says the helper exists to prevent.

The fix is to state each of the two once, in the crate's existing shared module for suite expectations (`tests/all/support.rs`, which is also where `wire.rs` keeps the sibling predicate `is_legal_service`), and call it from both suites. No handler changes, no response changes, no assertion changes: every row keeps the same expectations it has today.

## Evidence

The crate states the rule this breaks, in its own shared-expectation module — services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/support.rs:3-8:

    //! What a suite EXPECTS, in one place: how a list setting reads back, and how a
    //! body this service refuses at its front door is answered.
    //!
    //! The harness that drives requests is `crate::wire`; this module holds only the
    //! expectation helpers the suites share, so none of them re-derives the rule it is
    //! asserting in its own words.

Copy 1 — services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/account_customizations.rs:418-446:

    fn pagination_token_message(operation: &str) -> String {
        format!(
            "Pagination token exception in operation '{operation}': invalid payload wrapping schema 0"
        )
    }
    ...
    fn assert_well_formed_token(name: &str, token: &str) {
        assert!(
            (32..=512).contains(&token.len()),
            "case {name:?}: a row must satisfy @length(32, 512), got {} chars",
            token.len()
        );
        let (body, padding) = match token.find('=') {
            Some(at) => token.split_at(at),
            None => (token, ""),
        };
        let charset_ok = body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'/' | b'_'));
        assert!(
            !body.is_empty() && charset_ok && padding.bytes().all(|b| b == b'='),
            "case {name:?}: a row must satisfy @pattern ^[-A-Za-z0-9+/_]+=*$, got {token:?}"
        );
    }

Copy 2 — services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/page_cursor_positions.rs:33-61 (same two functions, first parameter renamed `case`):

    fn pagination_token_message(operation: &str) -> String {
        format!(
            "Pagination token exception in operation '{operation}': invalid payload wrapping schema 0"
        )
    }
    ...
    fn assert_well_formed_token(case: &str, token: &str) {
        assert!(
            (32..=512).contains(&token.len()),
            "case {case:?}: a row must satisfy @length(32, 512), got {} chars ({token:?})",
            token.len()
        );
        let (body, padding) = match token.find('=') {
            Some(at) => token.split_at(at),
            None => (token, ""),
        };
        let charset_ok = body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'/' | b'_'));
        assert!(
            !body.is_empty() && charset_ok && padding.bytes().all(|b| b == b'='),
            "case {case:?}: a row must satisfy @pattern ^[-A-Za-z0-9+/_]+=*$, got {token:?}"
        );
    }

Why a drifting copy matters, stated by the copies themselves — page_cursor_positions.rs:39-43: "The modelled `NextToken` constraints — `@length(32, 512)` and `@pattern ^[-A-Za-z0-9+/_]+=*$` ... asserted on every row, so no case can accidentally exercise the member validator instead of the cursor guard."

The crate already shares predicates of exactly this kind rather than copying them: services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/wire.rs:325 `pub fn is_legal_service(value: &str) -> bool {`, used from five suites (visible_services_round_trip.rs:116, service_catalog.rs:155, console_identifier_namespace.rs:78, visible_service_catalog_membership.rs:160, 342).

Test coverage the fix must leave unchanged: `account_customizations.rs:459` `a_well_formed_non_cursor_next_token_is_refused_with_the_pagination_token_message`, `account_customizations.rs:536` `a_member_constraint_violation_is_not_reported_as_a_pagination_token_exception`, and `page_cursor_positions.rs:94`/`:147` `a_cursor_at_a_mintable_position_resumes_the_listing` / `a_cursor_at_a_position_the_mint_cannot_issue_is_refused` — all callers of the two duplicated helpers. The handler side is `src/ops/list_services.rs:144-166` (`PAGINATION_TOKEN_EXCEPTION_DETAIL`, `pagination_token_exception`).

## Steps to Reproduce

1. Open services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/account_customizations.rs and read lines 415-446 (`pagination_token_message`, `assert_well_formed_token`).
2. Open services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/page_cursor_positions.rs and read lines 30-61: the same two functions, identical bodies, only the first parameter renamed.
3. Read services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/support.rs:3-8, which states that the shared expectation helpers live in that one module "so none of them re-derives the rule it is asserting in its own words", and note that neither of the two duplicated helpers is there.
4. Confirm the crate's convention for a shared predicate of this kind: `grep -n 'pub fn is_legal_service' services/service-com-amazonaws-uxc-awsaccountuxsetting/tests/all/wire.rs` -> line 325, called from five suites.
5. Note the drift risk: edit the `@length` bound or the charset in one copy only; the other suite keeps asserting the old rule, and its rows can then exercise the member validator instead of the cursor guard the suite exists to pin.
