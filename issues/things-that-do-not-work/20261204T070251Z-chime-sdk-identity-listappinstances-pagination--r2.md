Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: 4fbf2fbdb1239707424f29c81a78cfc4a41ed81a

# An upper/mixed-case hex NextToken that encode_page_token can never mint is honoured as a cursor

_Filed: 2026-12-04T07:02:51Z_
_Operation: ListAppInstances | Class: pagination_

> _Note: this issue was identified against the code base at commit `4fbf2fbdb1239707424f29c81a78cfc4a41ed81a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::decode_page_token` is the one reader of every `NextToken` this service hands out (`ListAppInstances`, `ListAppInstanceUsers`, `ListAppInstanceBots`, `ListAppInstanceAdmins`, `ListAppInstanceUserEndpoints` all call it), and it states the rule it enforces: a value "changed on the way back" names no position and is refused. It renders the authenticated bytes with `::hex::encode`, which emits LOWER-CASE hex exclusively, but reads them back with `::hex::decode`, whose contract is that upper- and lower-case hex digits are both valid and may even be mixed. So a caller that upper-cases (or mixed-cases) the hex digits of a token it received hands over a string this store can never have minted, and it decodes to the very same authenticated cursor and resumes the page with 200 — the handler's `BadRequestException` / "NextToken is not a token this listing issued" arm is unreachable for this whole family of never-issued spellings.

The same crate already treats an upper-case hex rendering as a DIFFERENT value where it matters to it: `names_pinpoint_application_id` admits only `0-9a-f`, and the register suite pins "an application id in upper case" as a value that names no Pinpoint application. The page-token reader is the one place in the crate where a case-changed hex string is silently taken as the original.

No state is at risk (the cursor is HMAC-authenticated, so only a spelling of a token this store really issued decodes), which is why this is filed LOW: the defect is that a request the crate's own stated rule refuses is served.

## Evidence

The one minter emits lower-case hex — `services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/state.rs:1261-1268`:

    pub fn encode_page_token(token_key: &PageTokenKey, scope: &str, position: usize) -> String {
        // `\n` separates the fields: the version marker and the scope digest are ASCII
        // without one, and a position is decimal digits.
        ::hex::encode(token_key.mint(&format!(
            "{TOKEN_VERSION}\n{}\n{position}",
            ::service_common::page_tokens::scope_digest(scope)
        )))
    }

The reader's own statement of the rule, and the case-INSENSITIVE decode under it — `src/state.rs:1270-1277`:

    /// Decode a `NextToken` issued for `scope` back into the position in the listing it
    /// resumes after; `None` when the token is not one this listing issued — a value that is
    /// not hex, one whose authenticator this store's key does not verify (a value a caller
    /// assembled, one another store minted, one changed on the way back), and one this store
    /// minted for a DIFFERENT listing.
    pub fn decode_page_token(token_key: &PageTokenKey, scope: &str, token: &str) -> Option<usize> {
        let raw = ::hex::decode(token).ok()?;
        let decoded = token_key.cursor_of(&raw)?;

`::hex::encode` renders lower-case hex only, while `::hex::decode`'s contract is that "both upper and lower case characters are valid in the input string and can even be mixed" — so `::hex::decode` admits spellings `encode_page_token` cannot produce, and both spellings yield the identical byte string that `cursor_of` then verifies.

The refusal that is therefore unreachable — `src/ops/list_app_instances.rs:154-170`:

    // `NextToken` is opaque, authenticated under this store's own key and scoped to
    // the listing that issued it, so one this listing never issued is a bad request
    // rather than an empty page or a page position nobody was offered.
    let token_key = state.page_token_key();
    let after = match input.next_token.as_deref() {
        Some(token) => Some(
            crate::state::decode_page_token(&token_key, Self::NAME, token).ok_or_else(|| {
                ListAppInstancesErrorModeled::BadRequestException(BadRequestException {
                    code: Some("BadRequest".to_string()),
                    message: Some(
                        "NextToken is not a token this listing issued".to_string(),
                    ),

(the identical comment and refusal appear in `src/ops/list_app_instance_users.rs:187-201`, `src/ops/list_app_instance_bots.rs:188-203`, `src/ops/list_app_instance_admins.rs:213-230` and `src/ops/list_app_instance_user_endpoints.rs:191-210`.)

The crate's own rule, which this case escapes — `tests/all/app_instance_lifecycle.rs:1579-1582`:

    /// RULE: a continuation token is one the serving listing ISSUED or it names no position
    /// at all — a value a caller assembled from the fields it knows, one another store
    /// minted, one another listing minted, or one changed on the way back is refused as bad
    /// input rather than served as a page.

and the enumerated spellings the suite actually walks — `tests/all/app_instance_lifecycle.rs:1655-1661`:

    // Rows span the ways a value that is not a token this listing issued can reach
    // it: the plaintext rendering of the fields a caller knows (the version marker,
    // the scope it just addressed and a cursor off its own page), that rendering at
    // positions nobody was offered, a value with a minted token's shape and a
    // made-up authenticator, a minted token with a byte changed, truncated or
    // extended, a token minted for another listing or by another store, and values
    // that are no token at all.

asserted at `tests/all/app_instance_lifecycle.rs:1716-1723` as `(400, Some("BadRequest"), Some(UNISSUED_TOKEN_MESSAGE))`. There is no case-changed row, which is why the hole is unpinned.

The same crate's contrasting treatment of an upper-cased hex string — `src/state.rs:1130-1137`:

    /// Whether `application_id` is an id Pinpoint mints for an application: exactly
    /// [`PINPOINT_APPLICATION_ID_LENGTH`] hexadecimal characters.
    fn names_pinpoint_application_id(application_id: &str) -> bool {
        application_id.len() == PINPOINT_APPLICATION_ID_LENGTH
            && application_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

pinned by `tests/all/user_endpoint_registration.rs:418-422`:

    (
        "an application id in upper case".to_string(),
        pinpoint_arn("aws", "us-east-1", &hex32.to_uppercase()),
        Resolution::Inactive,
    ),

Test coverage: a repo grep for `to_uppercase`/`to_ascii_uppercase` in this crate matches only `tests/all/user_endpoint_registration.rs:420` (the Pinpoint id row above) — no test and no comment anywhere in the crate justifies accepting a token spelling `encode_page_token` never minted.

## Steps to Reproduce

1. Start the emulator with this service mounted and create two AppInstances (POST /app-instances twice with different ClientRequestTokens).
2. GET /app-instances?max-results=1 and copy the NextToken from the 200 response — it is lower-case hex, as `::hex::encode` mints it.
3. Upper-case every hex digit of that token (e.g. `a1b2…` -> `A1B2…`), a string `encode_page_token` can never produce.
4. GET /app-instances?max-results=1&next-token=<the upper-cased token>. The call answers 200 and resumes at the same position, although `decode_page_token` (src/state.rs:1270-1274) says a token "changed on the way back" names no position, and the handler (src/ops/list_app_instances.rs:161-166) would otherwise answer 400 BadRequest "NextToken is not a token this listing issued" — compare the same token with one hex BYTE changed, which IS refused 400.
5. Repeat against /app-instance-users?app-instance-arn=…, /app-instance-bots?app-instance-arn=…, /app-instances/{AppInstanceArn}/admins and /app-instance-users/{AppInstanceUserArn}/endpoints, which all call the same crate::state::decode_page_token.
