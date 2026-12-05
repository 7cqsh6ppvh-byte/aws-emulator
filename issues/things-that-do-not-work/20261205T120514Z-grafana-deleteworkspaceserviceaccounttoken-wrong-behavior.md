Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 5cb2f7554940a51506633770921f2106709f8187

# DeleteWorkspaceServiceAccountToken reports tokenId echoed from the request path, under a comment stating the ids are read off the records it reached

_Filed: 2026-12-05T12:05:14Z_
_Operation: DeleteWorkspaceServiceAccountToken | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `5cb2f7554940a51506633770921f2106709f8187`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler ends with a comment asserting that every id in the response is read off the stored record the delete reached and is not an echo of the request path. Two of the three members honour that — `serviceAccountId` is cloned off the resolved `ServiceAccount` and `workspaceId` off the resolved `Workspace` — but `tokenId` is `input.token_id`, the raw `@httpLabel` the caller sent. The record is available: `ServiceAccount::remove_token` is documented as "handing back the record that was removed" and returns `Option<ServiceAccountToken>`, and this handler discards it with `.is_none()` instead of reading `token.id` off it.

The sibling delete in the same crate, `DeleteWorkspaceServiceAccount`, carries the identical comment and does follow it: it binds the removed record (`let Some(account) = workspace.remove_service_account(...)`) and reports `service_account_id: account.id`. So one of the two paired deletes keeps the rule its comment states and the other does not.

Today the two spellings coincide, because `remove_token` matches on exact string equality, so there is no observable difference in the response — hence LOW. The defect is that the output member is not computed from persisted state at all: it is the caller's own string handed back, so the response no longer proves which stored record was released, and any later change to how a token id is resolved (normalisation, trimming, case folding) would silently report the caller's spelling rather than the record's.

## Evidence

The rule the handler states, and the member that breaks it — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/delete_workspace_service_account_token.rs:240-255:
```
        if account.remove_token(&input.token_id).is_none() {
            return Err(
                DeleteWorkspaceServiceAccountTokenErrorModeled::ResourceNotFoundException(
                    crate::state::service_account_token_not_found(&input.token_id),
                )
                .into(),
            );
        }

        // The ids reported are the ones read off the records the delete reached, not
        // echoes of the request path.
        Ok(DeleteWorkspaceServiceAccountTokenOutput {
            token_id: input.token_id,
            service_account_id,
            workspace_id,
        })
```

The record it discards is the one it needed — src/state.rs:977-987:
```
    /// Release the token `id` names, handing back the record that was removed,
    /// or `None` when this account holds no such token.
...
    pub fn remove_token(&mut self, id: &str) -> Option<ServiceAccountToken> {
        let at = self.tokens.iter().position(|token| token.id == id)?;
        Some(self.tokens.remove(at))
    }
```

The sibling delete in this same crate, same comment, rule honoured — src/ops/delete_workspace_service_account.rs:221-235:
```
        let Some(account) = workspace.remove_service_account(&input.service_account_id) else {
...
        // The ids reported are the ones read off the records the delete reached, not
        // echoes of the request path.
        Ok(DeleteWorkspaceServiceAccountOutput {
            service_account_id: account.id,
            workspace_id,
        })
```

Test coverage: tests/all/delete_service_account_token.rs:315-330 asserts `deleted.string("tokenId") == target` ("the answer must report the record it removed"), which the removed record's own `id` satisfies identically — so reading it off the record leaves this and every other existing assertion unchanged.

## Steps to Reproduce

1. Read services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/delete_workspace_service_account_token.rs:249-255: the comment states the reported ids are read off the records the delete reached and are not echoes of the request path, while `token_id: input.token_id` is exactly the request's `@httpLabel`.
2. Read src/ops/delete_workspace_service_account.rs:221-235: the paired delete carries the same comment and reports `service_account_id: account.id`, read off the record `remove_service_account` handed back.
3. Read src/state.rs:977-987: `ServiceAccount::remove_token` already returns the removed `ServiceAccountToken`, and the token handler drops it with `.is_none()` rather than reading `token.id` off it.
4. Run DELETE /workspaces/{workspaceId}/serviceaccounts/{serviceAccountId}/tokens/{tokenId} for a stored token: the 200 body's `tokenId` is produced from the request path, not from the released record, though `serviceAccountId` and `workspaceId` in the same body are produced from state.
