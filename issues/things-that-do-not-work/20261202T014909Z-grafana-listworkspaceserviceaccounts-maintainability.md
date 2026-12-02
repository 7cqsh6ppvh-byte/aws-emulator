Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 6047d0b77f808934fd9db832855f5dc4004fff05

# The decimal-id pagination rule (token shape check plus the resume/page-cut loop) is written out twice across the two service-account listings

_Filed: 2026-12-02T01:49:09Z_
_Operation: ListWorkspaceServiceAccounts | Class: maintainability_

> _Note: this issue was identified against the code base at commit `6047d0b77f808934fd9db832855f5dc4004fff05`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

ListWorkspaceServiceAccounts and ListWorkspaceServiceAccountTokens page over the same kind of sequence — records whose ids are the decimal counters `mint_service_account_id` / `mint_token_id` produce — and each writes the whole rule out itself: resolve the `nextToken` through `crate::state::decimal_id_order` or refuse it with `not_a_pagination_token`, then walk the stored list skipping every record whose id orders before the token, cut the page at `page_size`, and issue the id of the first unserved record as the next token. The two copies are line-for-line the same computation, differing only in the collection walked and the summary pushed, so a change to the rule (for example making the resume inclusive, or issuing the token differently) applied to one listing and not the other leaves the two paginations disagreeing while both still compile.

The crate already keeps exactly this kind of rule in one place: `crate::state::permissions::page` holds the resume/page-cut rule once for ListPermissions, and `crate::state::page_size` holds the page-size rule once for all five listings. A helper in `crate::state` taking the stored slice, the resolved token and the page size (or the token-order closure) would hold the decimal-id version once, leaving every response byte-identical and every existing test unchanged — the computation does not change, only its home.

## Evidence

Copy 1 — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/list_workspace_service_accounts.rs:198-211 and 232-250:
```
        let resume_at = match input.next_token.as_deref() {
            None => None,
            Some(token) => {
                let Some(order) = crate::state::decimal_id_order(token) else {
                    return Err(
                        ListWorkspaceServiceAccountsErrorModeled::ValidationException(
                            crate::state::not_a_pagination_token(Self::NAME, token),
                        )
                        .into(),
                    );
                };
                Some(order)
            }
        };
...
        let mut service_accounts =
            Vec::with_capacity(page_size.min(workspace.service_accounts.len()));
        let mut next_token = None;
        for account in &workspace.service_accounts {
            // Resume at the first account at or after the token, so a page is still
            // served when the account the token named was deleted meanwhile.
            let before_token = resume_at.is_some_and(|start| {
                crate::state::decimal_id_order(&account.id)
                    .is_some_and(|order| order < start)
            });
            if before_token {
                continue;
            }
            if service_accounts.len() == page_size {
                next_token = Some(account.id.clone());
                break;
            }
            service_accounts.push(account.to_summary());
        }
```

Copy 2 — src/ops/list_workspace_service_account_tokens.rs:202-215 and 243-259:
```
        let resume_at = match input.next_token.as_deref() {
            None => None,
            Some(token) => {
                let Some(order) = crate::state::decimal_id_order(token) else {
                    return Err(
                        ListWorkspaceServiceAccountTokensErrorModeled::ValidationException(
                            crate::state::not_a_pagination_token(Self::NAME, token),
                        )
                        .into(),
                    );
                };
                Some(order)
            }
        };
...
        let mut service_account_tokens = Vec::with_capacity(page_size.min(account.tokens.len()));
        let mut next_token = None;
        for token in &account.tokens {
            // Resume at the first token at or after the one the page token named, so a
            // page is still served when that record was deleted meanwhile.
            let before_token = resume_at.is_some_and(|start| {
                crate::state::decimal_id_order(&token.id).is_some_and(|order| order < start)
            });
            if before_token {
                continue;
            }
            if service_account_tokens.len() == page_size {
                next_token = Some(token.id.clone());
                break;
            }
            service_account_tokens.push(token.to_summary());
        }
```

The crate's own precedent for one home — src/state/permissions.rs:177-205 holds the same rule once for ListPermissions:
```
/// One page of the entries `filter` admits, and the token that resumes after it.
...
pub fn page(
    permissions: &BTreeMap<PermissionHolder, String>,
```
and src/state.rs:259-260 for the page-size half: "Every list operation of this service resolves its page size the same way, so the rule lives here ONCE instead of once per handler".

Tests that already cover both copies, so a single-home extraction must leave them green: tests/all/list_workspace_service_accounts.rs:305 `pages_bounded_by_max_results_cover_every_account_once`, :373 `a_max_results_outside_the_published_range_is_refused`, :409 `a_next_token_this_operation_never_issued_is_refused` (including the "a token whose account is gone must still serve a page" case at :447-470), tests/all/service_account_tokens.rs:414 `the_read_pages_over_the_stored_tokens`, and tests/all/workspace_lifecycle/shared_page_size_rule.rs, which drives both listings.

## Steps to Reproduce

1. Open src/ops/list_workspace_service_accounts.rs and read lines 198-211 and 232-250.
2. Open src/ops/list_workspace_service_account_tokens.rs and read lines 202-215 and 243-259.
3. Observe the identical decimal_id_order/not_a_pagination_token token resolution and the identical skip-before-token / cut-at-page_size / issue-next-token loop in both, differing only in the collection walked and the summary pushed.
4. Note that src/state/permissions.rs:183-205 (`page`) and src/state.rs:271-279 (`page_size`) already hold the analogous rules once for all listings, so one helper in crate::state would hold this one once with no response or test change.
