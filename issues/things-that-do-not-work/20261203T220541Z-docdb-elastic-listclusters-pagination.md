Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# page_start_bound honours an upper/mixed-case hex nextToken that encode_page_token can never mint, contradicting the cursor rule it states

_Filed: 2026-12-03T22:05:41Z_
_Operation: ListClusters | Class: pagination_

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state::page_start_bound` documents one rule for every listing of this service: a `nextToken` that THIS listing issued names the inclusive start key, and "any other token — one a caller made up ... — is a refused request, a `ValidationException` (HTTP 400), rather than an arbitrary start key or a silently empty page".

The cursors a listing issues are minted with `::hex::encode`, which emits lowercase hex only. The decoder uses `::hex::decode`, which accepts upper- and mixed-case hex digits as well. So a token whose hex digits are upper-cased — a byte sequence `encode_page_token` can never produce, and therefore a token this service never issued — decodes successfully, passes the tag check, and is honoured as a start key: the request is answered 200 with a page instead of the 400 the stated rule requires. All three listings read their cursor through this one helper, so all three accept such a token.

## Evidence

The rule — src/state.rs:660-685:
```
/// Every list operation reads its cursor the same way, so the rule lives here once: a
/// `nextToken` THIS listing issued ([`encode_page_token`] under the same `tag`) names
/// the key the page starts at, INCLUSIVE, and any other token — one a caller made up, or
/// one a sibling listing of this service handed out, which names no position in this
/// listing's collection — is a refused request, a `ValidationException` (HTTP 400),
/// rather than an arbitrary start key or a silently empty page.
pub fn page_start_bound(
    tag: &str,
    next_token: Option<&str>,
) -> Result<std::ops::Bound<String>, ValidationException> {
```
The mint, which emits lowercase hex only — src/state.rs:648-650:
```
pub fn encode_page_token(tag: &str, next_key: &str) -> String {
    ::hex::encode(format!("{tag}{next_key}").as_bytes())
}
```
The read, which accepts any case — src/state.rs:655-658:
```
pub fn decode_page_token(tag: &str, token: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    decoded.strip_prefix(tag).map(str::to_string)
}
```
(`hex::decode` accepts `A-F` as well as `a-f`, so `hex::decode("6C") == hex::decode("6c")`.)

All three listings route through it: src/ops/list_clusters.rs:165, src/ops/list_cluster_snapshots.rs:185-189, src/ops/list_pending_maintenance_actions.rs:162-166.

Test coverage: tests/all/pagination_cursor_rule.rs:5-10 restates the same rule ("any other `nextToken` — one this service never issued ... — is a refused request: HTTP 400 `ValidationException`") and tests/all/pagination_cursor_rule.rs:145-158 enumerates the forged forms it pins — "not hex at all", "hex of a payload carrying no cursor tag", "hex of a near-miss tag", "hex that is not UTF-8", "odd-length hex", "an issued cursor with a digit dropped". An upper-cased issued cursor is not among them, so this form is unpinned.

## Steps to Reproduce

1. Boot the emulator and create two clusters so ListClusters issues a cursor.
2. GET /clusters?maxResults=1 and copy the `nextToken` from the response.
3. Upper-case every hex digit of that token (e.g. `6c61...` -> `6C61...`) — a value `encode_page_token` can never produce.
4. GET /clusters?nextToken=<upper-cased token>: the listing answers HTTP 200 with a page, where the rule in src/state.rs:660-669 requires HTTP 400 ValidationException "Invalid Input - '<token>'. NextToken must be a pagination token this service issued."
5. Repeat against /cluster-snapshots and /pending-actions with their own issued cursors upper-cased: the same helper accepts them too.
