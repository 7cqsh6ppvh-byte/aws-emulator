Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 4ef1b4a119ec09ef605bd927c8bb38922148e7d7

# A nextToken whose hex digits are upper-case — a spelling page_token can never mint — is honoured as a cursor instead of refused

_Filed: 2026-12-04T03:05:53Z_
_Operation: ListCodegenJobs | Class: pagination_

> _Note: this issue was identified against the code base at commit `4ef1b4a119ec09ef605bd927c8bb38922148e7d7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paginated operation of this crate (ListComponents, ListForms, ListThemes, ListCodegenJobs and the three exports) reads its `nextToken` through the single validator `crate::state::parse_page_token`, whose contract — stated in its own doc and restated in each handler — is that a token is honoured ONLY when it is one this service issued. The minter `crate::state::page_token` renders both halves of the token with Rust's `{:x}` formatter, which emits lower-case hex only, so no token this service has ever issued contains `A`-`F`.

The validator, however, admits any ASCII hex digit (`is_ascii_hexdigit()` accepts `A`-`F`) and then parses both halves with `from_str_radix(.., 16)`, which is case-insensitive. So `c-1a2b3c4d0000000000000003` and `c-1A2B3C4D0000000000000003` both resolve to the same scope digest and the same cursor, and the upper/mixed-case form — a token the service cannot have minted — is served as a page with HTTP 200 instead of being refused with the modelled `InvalidParameterException` (400) the handlers say a token "this service never issued" gets. The defect is in the one shared walk, so it affects all seven paginated operations at once.

## Evidence

The minter is lower-case only — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:1840-1847:
```
pub fn page_token(key: &EnvironmentKey, collection: PagedCollection, cursor: u64) -> String {
    format!(
        "{PAGE_TOKEN_PREFIX}{scope:0scope_width$x}{cursor:0cursor_width$x}",
```
(`{:x}` is Rust's lower-case hex formatter.)

The validator's own stated rule — state.rs:1849-1851:
```
/// The cursor `token` resumes `collection` in `key` at, or `None` when it is not
/// a token this service issued over that collection of that app environment.
```
…and state.rs:1854-1856: "a well-formed token carrying anything outside that span … names no page, exactly as a token of the wrong shape, the wrong app environment or another collection does."

But the code accepts upper-case — state.rs:1868-1878:
```
    if digits.len() != PAGE_TOKEN_SCOPE_WIDTH + PAGE_TOKEN_HEX_WIDTH
        || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let (scope, cursor) = digits.split_at(PAGE_TOKEN_SCOPE_WIDTH);
    if u32::from_str_radix(scope, 16).ok()? != token_scope(key, collection) {
        return None;
    }
    let cursor = u64::from_str_radix(cursor, 16).ok()?;
```
`is_ascii_hexdigit` returns true for `A`-`F`, and `from_str_radix(.., 16)` parses them, so a token with upper-case digits passes both gates.

The handler restating the broken rule — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/ops/list_codegen_jobs.rs:188-196:
```
        // A token this service never issued over this app environment's codegen
        // jobs — a malformed one, one issued while listing another app
        // environment, one issued over another collection of this app
        // environment, or one whose cursor is not among those handed out,
        // whether above the highest or below the first — names no page, so it is
        // refused rather than silently served as a page of this list.
```
The same sentence appears verbatim in list_components.rs:170-179, list_forms.rs:166-175, list_themes.rs:173-183 and in the three export handlers (e.g. export_components.rs:165-173).

No test pins this. The shared cursor-bound suite forges tokens with the lower-case formatter only — tests/all/page_token_cursor_bounds.rs:260-263:
```
fn forge(issued: &str, cursor: u64) -> String {
    let scope = &issued[TOKEN_PREFIX.len()..TOKEN_PREFIX.len() + SCOPE_HEX_WIDTH];
    format!("{TOKEN_PREFIX}{scope}{cursor:0width$x}", width = CURSOR_HEX_WIDTH)
```
and the "never issued" rows in tests/all/export_components.rs:599-607 are `"not-a-token"`, `"c-"`, `"c-00000000000000zz"`, `"0"`, a token of another app environment, and two lower-case cursor forgeries — no upper/mixed-case row. So no existing test states a reason for accepting the spelling.

## Steps to Reproduce

1. Start the emulator with this service mounted and POST /app/d1234abcd/environment/staging/codegen-jobs twice to start two codegen jobs.
2. GET /app/d1234abcd/environment/staging/codegen-jobs?maxResults=1 and read the `nextToken` out of the body — it is `c-` followed by 24 lower-case hex digits.
3. Re-send the same GET with that token upper-cased after the `c-` prefix (e.g. `c-1A2B3C4D0000000000000002`).
4. Observe HTTP 200 with a page of entities. Expected, per parse_page_token's doc and the handler comment, the modelled InvalidParameterException (400) naming the token, because `page_token` can never mint a token containing `A`-`F`.
5. The same holds for ListComponents, ListForms, ListThemes, ExportComponents, ExportForms and ExportThemes, which share `crate::state::page_of`.
