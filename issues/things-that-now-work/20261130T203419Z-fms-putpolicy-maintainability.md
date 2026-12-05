Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 8a5b7165277527b672d96996e3f1339e41bae480

# The stale-update-token refusal is hand-copied into PutPolicy, PutAppsList and PutProtocolsList instead of living in crate::state

_Filed: 2026-11-30T20:34:19Z_
_Operation: PutPolicy | Class: maintainability_

> _Note: this issue was identified against the code base at commit `8a5b7165277527b672d96996e3f1339e41bae480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Three of this crate's four document writers implement the same rule independently: on an UPDATE, the token the request carried must EQUAL the stored `update_token`, an absent token counts as a mismatch, and the refusal is the modelled `InvalidOperationException` whose message names the token member and the resource version. The branch, the `!= Some(..)` comparison and the message template are written out once per handler, so the three copies can drift — one could start accepting an absent token, or stop treating the comparison as strict equality, without the other two moving.

Every other rule these writers share has already been single-homed in `crate::state` for exactly this reason: `archive_superseded_list_version` (the version-archival rule), `duplicate_tag_key_message` (the TagList rule), `namespaced_list_page` (the page rule), `page_size`, `refresh_tag_index`. The stale-token rule is the remaining hand-copy. Note `PutResourceSet` deliberately implements a DIFFERENT rule (its `UpdateToken` is optional, so an absent token is an unconditional update) and must stay as it is.

A fix is a single helper in `crate::state` taking the token member's name and the resource-version wording and answering `Option<String>` (or an `InvalidOperationException`), so all three messages and all three responses are byte-identical to today's.

## Evidence

Copy 1 — services/service-com-amazonaws-fms-awsfms-20180101/src/ops/put_policy.rs:580-591:
```
                if requested_token.as_deref() != Some(existing.update_token.as_str()) {
                    return Err(PutPolicyErrorModeled::InvalidOperationException(
                        InvalidOperationException {
                            message: Some(
                                "the PolicyUpdateToken in the request does not match the \
                                 PolicyUpdateToken of the current policy version"
                                    .to_string(),
                            ),
                        },
                    )
                    .into());
                }
```
Copy 2 — src/ops/put_apps_list.rs:244-255:
```
                if requested_token.as_deref() != Some(existing.update_token.as_str()) {
                    return Err(PutAppsListErrorModeled::InvalidOperationException(
                        InvalidOperationException {
                            message: Some(
                                "the ListUpdateToken in the request does not match the \
                                 ListUpdateToken of the current applications list version"
                                    .to_string(),
                            ),
                        },
                    )
                    .into());
                }
```
Copy 3 — src/ops/put_protocols_list.rs:246-257:
```
                if requested_token.as_deref() != Some(existing.update_token.as_str()) {
                    return Err(PutProtocolsListErrorModeled::InvalidOperationException(
                        InvalidOperationException {
                            message: Some(
                                "the ListUpdateToken in the request does not match the \
                                 ListUpdateToken of the current protocols list version"
                                    .to_string(),
                            ),
                        },
                    )
                    .into());
                }
```
The crate's own stated discipline for shared rules — src/ops/put_apps_list.rs:260-263: "how far the map can name one, is the ONE archival rule both list writers follow, so it is applied from the store's single copy of it ([`crate::state::archive_superseded_list_version`]) rather than restated here" — and src/state.rs:8-11: "the helpers below are the bits of derivation several handlers share ... kept in one place so two handlers cannot disagree."

Deliberately different and out of scope — src/ops/put_resource_set.rs:273-292, whose comment states "A token that IS sent makes the update conditional ..." and whose check is `requested_token.as_deref().is_some_and(|token| token != existing.update_token)`.

Existing tests that pin all three responses (and must stay green and unchanged): tests/all/policy_lifecycle.rs:417-431 ("No token at all is as stale as a wrong one."), tests/all/apps_list_lifecycle.rs:427-452 ("an update without the current ListUpdateToken must ..."), tests/all/protocols_list_lifecycle.rs:400-426 (same assertion for protocols lists), plus tests/all/policy_administrator_gate.rs:368-376 ("a stale update token" -> InvalidOperationException).

## Steps to Reproduce

1. Open src/ops/put_policy.rs:580, src/ops/put_apps_list.rs:244 and src/ops/put_protocols_list.rs:246 side by side: the same `requested_token.as_deref() != Some(existing.update_token.as_str())` branch and the same InvalidOperationException message template appear three times.
2. Change one of the three to tolerate an absent token (e.g. `requested_token.is_some_and(|t| t != existing.update_token)`): only that handler's lifecycle test fails, the other two keep passing — the copies are independent.
3. Confirm the intended single home already exists for every sibling rule: grep `crate::state::archive_superseded_list_version`, `crate::state::duplicate_tag_key_message`, `crate::state::namespaced_list_page`, `crate::state::page_size` — each is called from the same handlers rather than restated in them.
