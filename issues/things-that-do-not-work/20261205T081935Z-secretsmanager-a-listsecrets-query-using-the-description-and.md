Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: secretsmanager.list-secrets-description-and-all-filters-match-words-case-insensitively
Issue-Shape-Id: com.amazonaws.secretsmanager#secretsmanager
Issue-Key: secretsmanager.list-secrets-description-and-all-filters-match-words-case-insensitively|_poll#14|Timeout|time.sleep(interval_s)
Issue-Commit: 75b6afd9934763439d039c4767dc476965e7ea50

# secretsmanager: a ListSecrets query using the `description` and `all` filter keys never completes — the check burns its whole 60 s budget without the filtered answer

> _Note: this issue was identified against the code base at commit `75b6afd9934763439d039c4767dc476965e7ea50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSecrets

## Description
Cause 1 of 1: ListSecrets served with the text-searching filter keys (`description`, `all`) never produces AWS's answer within a client's budget — the only surviving (not already-filed, not already-owned) failing behavioral check in this sweep, `secretsmanager.list-secrets-description-and-all-filters-match-words-case-insensitively`, ends with `Check timed out after 60.0s`.

AWS: Smithy — `Filter$Key` (com.amazonaws.secretsmanager#Filter, member `Key`) documents exactly these matching rules: `description`: "Prefix match, not case-sensitive"; `name`, `tag-key`, `tag-value`, `primary-region`, `owning-service`: "Prefix match, case-sensitive"; `all`: "Breaks the filter value string into words and then searches all attributes for matches. Not case-sensitive." ListSecrets models `Filters` (FiltersListType, len 0..10), `MaxResults` (1..100) and `NextToken` (len 1..4096), and real Secrets Manager answers each such filtered ListSecrets page with HTTP 200 promptly (it is a read; eventual consistency is bounded, and in the recording every one of these queries settles). Concretely, for three secrets created in one account — A named `<base>-app-1` with Description `Payment gateway credentials` and tag `<base>-tier=web`, B named `<base>-app-2` with Description `reporting Database login`, C named `<base>-db-1` with tag `<base>-tier=data` and no description — AWS selects: `description=Payment|payment|gateway|cred` -> A, `description=DATABASE` -> B, `all=gateway|GATEWAY|web` -> A, `all=<base>-tier` -> A and C, `all=data` -> B and C, `all=db` -> C, `all='payment login'` -> none (the words of one value are ANDed), and `name=<BASE UPPER-CASED>` -> none (name stays case-sensitive). Every one of those answers arrives as a completed 200 response.

Emulator: the check creates the three secrets, then issues these filtered ListSecrets queries (each inside a bounded 150 s poll) and never reaches its last assertion — the harness kills it at its 60 s cap. So either one ListSecrets call with a `description`/`all` filter does not return a response at all within the client's socket budget, or one of these filtered queries keeps answering a set that is not AWS's for the whole remaining budget, so the poll never converges. No error code and no HTTP status is produced: the call simply does not complete. (Note the 60.0 s cap coincides with a botocore default read timeout, which is consistent with a single request that never answers.)

Why: a client that lists its secrets with `Filters=[{Key: description|all, ...}]` — the documented way to search secrets by description, tag key, tag value or any attribute — gets no response at all instead of a 200 page. Every console-style search, every inventory/reconciliation job and every paginator over a filtered listing hangs until the SDK's read timeout and then fails, rather than receiving the filtered `SecretList`. A hang is strictly worse than a wrong page: retries stack up and the caller cannot distinguish it from a dead endpoint.

Fix: the ListSecrets handler's filter/selection path and whatever it holds while it builds the page — `ops/list_secrets.rs`'s `handle` (the per-secret projection it performs while the single state lock is held) together with the shared filter matcher in `state.rs` (`matches_filter` / `matches_filter_value` / `matches_text` / `searchable_attributes`) and the `NextToken`/page-size computation that a paginator walks. The same matcher backs the batched read, so both the responsiveness of the call and the selected set have to be fixed in that one place.

Traces: behavioral check `secretsmanager.list-secrets-description-and-all-filters-match-words-case-insensitively` (verdict mismatch, detail `Check timed out after 60.0s`).

## Evidence
Suite report, ### secretsmanager:
  #### [mismatch] secretsmanager.list-secrets-description-and-all-filters-match-words-case-insensitively
  Error: Check timed out after 60.0s

Expected (AWS): each ListSecrets call with Filters=[{Key:'name',Values:[<base>]}, {Key:'description'|'all',Values:[<word>]}] returns HTTP 200 with the selected SecretList, and the selections are those Filter$Key documents — description/all not case-sensitive and matching a prefix of a word, `all` ANDing the words of one value, `name` case-sensitive. The check's own expectations: description=Payment/payment/gateway/cred -> {<base>-app-1}; description=DATABASE -> {<base>-app-2}; all=gateway/GATEWAY/web -> {<base>-app-1}; all=<base>-tier -> {<base>-app-1, <base>-db-1}; all=data -> {<base>-app-2, <base>-db-1}; all=db -> {<base>-db-1}; all='payment login' -> {}; name=<base>.upper() -> {}.

Actual (emulator): the check never reaches its final assertions and is killed at the 60 s cap — no status, no error code, no error message is ever produced for the filtered ListSecrets query. Names, the unique `<base>` prefix, tag keys and ARNs above are per-run values filling the template; the requirement is the completed 200 response and the documented selection, not those literals.

## Steps to Reproduce
1. Boot the emulator and point a Secrets Manager client at it.
2. base = a unique prefix; create three secrets:
   - CreateSecret(Name=f"{base}-app-1", SecretString=..., Description="Payment gateway credentials", Tags=[{Key: f"{base}-tier", Value: "web"}])
   - CreateSecret(Name=f"{base}-app-2", SecretString=..., Description="reporting Database login")
   - CreateSecret(Name=f"{base}-db-1", SecretString=..., Tags=[{Key: f"{base}-tier", Value: "data"}])
3. Page ListSecrets with Filters=[{Key:"name",Values:[base]}] and confirm the three secrets.
4. Page ListSecrets with Filters=[{Key:"name",Values:[base]}, {Key:"description",Values:["Payment"]}], then repeat for description values "payment", "gateway", "DATABASE", "cred" and for {Key:"all"} values "gateway", "GATEWAY", "web", f"{base}-tier", "data", "db", "payment login".
5. Observe that the sequence does not complete: at least one of these filtered ListSecrets calls never yields the documented page (it does not return, or keeps answering a non-AWS set), and the client exhausts its budget — against AWS each call returns 200 with the selection Filter$Key documents.
6. Equivalently: replay the behavioral check secretsmanager.list-secrets-description-and-all-filters-match-words-case-insensitively.
