Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: de3f3c9f85425252bd36a94180417d5115884104

# decode_page_token accepts NextToken hex spellings encode_page_token never mints (uppercase/mixed-case hex), so a cursor this service never handed out resumes a walk instead of being refused

_Filed: 2026-11-29T00:42:56Z_
_Operation: ListLinuxSubscriptionInstances | Class: pagination_

> _Note: this issue was identified against the code base at commit `de3f3c9f85425252bd36a94180417d5115884104`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paged list of this crate (ListLinuxSubscriptionInstances, ListLinuxSubscriptions, ListRegisteredSubscriptionProviders) takes its page through `crate::state::paginate`, which mints a continuation cursor with `encode_page_token` and reads one back with `decode_page_token`.

`encode_page_token` renders the authenticated cursor with `::hex::encode`, which emits lowercase hex digits only — so no value this service ever hands out carries an uppercase hex digit. `decode_page_token` parses the value it is given with `::hex::decode`, which accepts `A`-`F` exactly as readily as `a`-`f`. Re-spell any real `NextToken` in upper case (or mixed case) and it decodes to the same bytes, the HMAC over the payload verifies, the bound list identity matches, and the next page is served — although `paginate`'s own doc says a cursor is "minted by the previous page of the SAME list … and rejected otherwise" and `decode_page_token`'s doc says it decodes "a cursor THIS store minted".

The asymmetry sits in the one shared pager, so it reaches all three paged lists; it is filed against ListLinuxSubscriptionInstances as the first paged operation on the checklist. The crate's own suite enumerates the forged-cursor families it refuses and a re-cased spelling is not among them, so nothing pins the current acceptance.

## Evidence

THE MINTER (lowercase hex only) — services/service-com-amazonaws-licensemanagerlinuxsubscriptions-licensemanagerlinuxsubscriptions/src/state.rs:1183-1193:
```
fn encode_page_token(token_key: &PageTokenKey, kind: &str, key: &[String]) -> String {
    let payload = ::serde_json::to_string(&(list_identity(token_key, kind), key))
        .expect("a list identity and a cursor key serialize");
    let token = ::hex::encode(token_key.mint(&payload));
```

THE READER THAT WIDENS IT — state.rs:1202-1216, under the doc at state.rs:1195-1201 ("Decode a cursor THIS store minted for the same list, into the key of the element the minting page reported last. /// Every other value is the one refusal: a token that is not hex, one too short to carry an authenticator, one whose authenticator this store's secret does not verify (a caller-assembled one included, however exactly it has a minted token's shape) …"):
```
fn decode_page_token(
    token_key: &PageTokenKey,
    kind: &str,
    token: &str,
) -> Result<Vec<String>, StateError> {
    let invalid = || StateError::Validation("NextToken is not a valid pagination token".to_string());
    let authenticated = ::hex::decode(token).map_err(|_| invalid())?;
    let payload = token_key.cursor_of(&authenticated).ok_or_else(invalid)?;
```
`::hex::decode` accepts `0-9`, `a-f` AND `A-F`, so the lowercase-only spelling the minter implies is never checked; the bytes, the authenticator and the list identity are all identical, so `cursor_of` verifies and the walk resumes.

THE RULE THE PAGER STATES — state.rs:1108-1113:
```
/// `MaxResults` is the page size; a `NextToken` is this service's opaque cursor, minted
/// by the previous page of the SAME list (`kind` names that list: the operation and
/// whatever selected it) under `token_key`, the secret the store that minted it holds, and
/// rejected otherwise — a token is not a client-chosen value, so an unparseable, foreign
/// or caller-assembled one is a `ValidationException` rather than a silent restart from
/// the beginning.
```

THE CALLER — src/ops/list_linux_subscription_instances.rs:195-212 hands `input.next_token.as_deref()` straight to `crate::state::paginate(...)` and maps a refusal onto `ValidationException` (`.map_err(into_error)?`).

TEST COVERAGE: tests/all/page_cursors_are_only_what_the_listing_minted.rs:297-342 enumerates every cursor family the suite asserts a 400 `ValidationException` for — "not this service's spelling of a cursor", "hex too short to carry an authenticator", "a cursor's shape behind an all-zero authenticator", "… all-ones …", "minted under another store's secret", four single-bit flips, "a minted cursor with the position inside it replaced", "a cursor another list of this store minted" — and NO row re-cases a minted token. The same file calls the lowercase rendering the service's own spelling, at page_cursors_are_only_what_the_listing_minted.rs:188: `let mut bytes = ::hex::decode(token).expect("a minted cursor is this service's hex spelling");`

## Steps to Reproduce

1. Enable discovery: POST /subscription/UpdateServiceSettings with {"LinuxSubscriptionsDiscovery":"Enabled","LinuxSubscriptionsDiscoverySettings":{"SourceRegions":["us-east-1"],"OrganizationIntegration":"Disabled"}}.
2. Launch at least two running EC2 instances in us-east-1 from an AMI whose PlatformDetails names a Linux subscription (e.g. 'Red Hat Enterprise Linux'), so the discovery pass records two instances.
3. POST /subscription/ListLinuxSubscriptionInstances with {"MaxResults":1} -> 200 with one Instance and a lowercase-hex NextToken.
4. Upper-case every hex digit of that NextToken (token.to_uppercase()).
5. POST /subscription/ListLinuxSubscriptionInstances with {"MaxResults":1,"NextToken":"<the upper-cased token>"}. Expected: 400 ValidationException "NextToken is not a valid pagination token" — `encode_page_token` mints only lowercase hex, so this is not a cursor the listing handed out, and `paginate`'s doc says a cursor not minted by the previous page of the same list is "rejected otherwise". Actual: 200, the second page is served.
6. Repeat against /subscription/ListLinuxSubscriptions and /subscription/ListRegisteredSubscriptionProviders: the same shared pager accepts the same re-spelled cursor.
