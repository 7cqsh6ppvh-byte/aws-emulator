Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 6047d0b77f808934fd9db832855f5dc4004fff05

# ListVersions refuses a nextToken it issued once the workspace's version moved, where its three sibling listings resume at the next entry

_Filed: 2026-12-02T01:49:09Z_
_Operation: ListVersions | Class: pagination_

> _Note: this issue was identified against the code base at commit `6047d0b77f808934fd9db832855f5dc4004fff05`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

ListVersions resolves its `nextToken` by EXACT MEMBERSHIP in the set it is currently serving: `versions.iter().position(|version| version == token)`, and when the token is not an element it answers the modelled `ValidationException` whose message states the token is "not a token returned by ListVersions". For the workspace-scoped listing the set is `upgrade_targets(workspace.grafana_version)`, which changes whenever that workspace is upgraded — so a client that holds a token ListVersions ITSELF handed out, and sends it back with the SAME request parameters after `UpdateWorkspaceConfiguration` moved the workspace's version past the token's value, is answered 400 with a message that is false about its own token, instead of being served the versions after it.

Every other paginated read of this crate implements the opposite rule for exactly this situation, and says so in a comment next to the code: the page resumes at the first stored entry AT OR AFTER the token, so a listing is not cut short when the record the token named is gone between two pages (ListWorkspaces, ListWorkspaceServiceAccounts, and the shared `permissions::page` used by ListPermissions). The ordering ListVersions needs for an at-or-after resume already exists in the same module it reads its catalogue from (`crate::state::version_order`, which `is_downgrade` and `upgrade_targets` are both built on), so nothing new has to be designed: this is one listing skipping the resume rule the other three apply.

## Evidence

Model — `ListVersionsRequest$nextToken` (`smithy_query(query="doc",shape="ListVersionsRequest",member="nextToken")`):
```
The token to use when requesting the next set of results. You receive this token from a previous ListVersions operation.
```

Side 1 — ListVersions refuses anything not currently in the set, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/list_versions.rs:209-224:
```
        // The token is the version the next page starts at, so the only tokens
        // this operation issues — and accepts — are versions of the set it is
        // serving. Anything else is a parameter value it cannot honour, which is
        // what the modelled `ValidationException` reports.
        let start = match input.next_token.as_deref() {
            None => 0,
            Some(token) => {
                let Some(index) = versions.iter().position(|version| version == token) else {
                    return Err(ListVersionsErrorModeled::ValidationException(
                        crate::state::not_a_pagination_token(Self::NAME, token),
                    )
                    .into());
                };
                index
            }
        };
```
and the sentence that refusal carries, src/state.rs:1580-1592:
```
pub fn not_a_pagination_token(operation: &str, token: &str) -> ValidationException {
    ValidationException {
        message: format!("nextToken {token:?} is not a token returned by {operation}"),
```
The same helper's own doc scopes that refusal to a token "from a call made with other parameters" (src/state.rs:1575-1579: "a token resumes the ordering of the set the SAME request parameters select — the workspace a listing is scoped to, the versions one workspace can upgrade to ... so a token from a call made with other parameters is no more usable than one this service never issued") — the reproduction below uses the SAME parameters.

Side 2 — the rule the three sibling listings apply instead:
src/ops/list_workspaces.rs:205-213:
```
            // Resume at the first id at or after the token, so a page is still
            // served when the workspace the token named was deleted meanwhile.
            if input
                .next_token
                .as_deref()
                .is_some_and(|token| id.as_str() < token)
            {
                continue;
            }
```
src/ops/list_workspace_service_accounts.rs:236-242:
```
            // Resume at the first account at or after the token, so a page is still
            // served when the account the token named was deleted meanwhile.
            let before_token = resume_at.is_some_and(|start| {
```
src/state/permissions.rs:179-182:
```
/// `resume_at` is the identity the page starts at — the first stored identity at or after
/// it — so an identity whose role was revoked between two pages does not cut the listing
/// short.
```

The ordering an at-or-after resume needs is already in the module ListVersions reads, src/state.rs:1189-1191 and 1199-1201:
```
pub fn is_downgrade(current: &str, requested: &str) -> bool {
    version_order(requested) < version_order(current)
}
...
pub fn upgrade_targets(current: &str) -> Vec<String> {
    let current = version_order(current);
```

Test coverage: the sibling rule is pinned — tests/all/list_workspace_service_accounts.rs:447-461:
```
    // Resuming at a token whose account was removed meanwhile still serves the rest.
...
        "a token whose account is gone must still serve a page, got {} with {:?}",
```
No case in tests/all/list_versions.rs covers a token issued before the workspace's version moved: its pagination case only walks an unchanging set (list_versions.rs:277-278 "`nextToken` to the end enumerates the served set exactly once in one stable order, no page is longer than was asked for, and a token this operation never issued is refused"), so the version-moved-between-pages case is unpinned.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"],"grafanaVersion":"9.4"} and note the id; wait out state::LIFECYCLE_TRANSITION so it reports ACTIVE.
3. GET /versions?workspace-id=<id>&maxResults=1 — observe grafanaVersions ["10.4"] and nextToken "12.4" (a token this operation just issued).
4. PUT /workspaces/<id>/configuration with {"configuration":"{}","grafanaVersion":"12.4"} (202) and wait out state::LIFECYCLE_TRANSITION.
5. GET /versions?workspace-id=<id>&nextToken=12.4 — the SAME parameters as step 3 — observe 400 ValidationException with message 'nextToken "12.4" is not a token returned by ListVersions', instead of the page ["13.2"] an at-or-after resume serves.
6. Contrast with the sibling behaviour: GET /workspaces/<id>/serviceaccounts?nextToken=<id of a deleted account> still serves the accounts after the token (tests/all/list_workspace_service_accounts.rs:447-470), and src/ops/list_workspaces.rs:205-213 / src/state/permissions.rs:179-182 state the same rule.
