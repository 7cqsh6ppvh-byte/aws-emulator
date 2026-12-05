Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: e1d0c13c442dbd5c8dee72ee2a6d371e52365423

# An upper/mixed-case hex NextToken that encode_page_token can never mint is honoured as a cursor instead of refused

_Filed: 2026-12-05T19:08:51Z_
_Operation: DescribeReportDefinitions | Class: pagination_

> _Note: this issue was identified against the code base at commit `e1d0c13c442dbd5c8dee72ee2a6d371e52365423`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DescribeReportDefinitions` states one rule for its continuation token: a `NextToken` is honoured ONLY when this store minted it, and every other value — including one that is "not hex" — is refused with the 400 `ValidationException` the handler builds in `invalid_page_token`.

The mint is `hex::encode`, which emits lower-case hex digits only, so no token this operation has ever issued contains `A`-`F`. The read is `hex::decode`, which is case-insensitive (`hex::decode("6C") == hex::decode("6c")`). So an issued token with its hex digits upper-cased — a string `encode_page_token` can never produce, and therefore by the handler's own rule a token "not one this operation issued" — decodes to exactly the same bytes, passes the HMAC check in `PageTokenKey::cursor_of`, resolves to the same position, and is served HTTP 200 with a page instead of the 400 `ValidationException` the stated rule requires.

The gap is in the one place the operation reads a cursor (`resolve_page_token`), so every resumed page of this service's only paginated read accepts the unmintable spelling.

## Evidence

The rule the handler states — services/service-com-amazonaws-costandusagereportservice-awsorigamiservicegatewayservice/src/ops/describe_report_definitions.rs:154-159:
```
    /// A `NextToken` is honoured only when THIS store minted it ([`encode_page_token`]):
    /// the position it names travels inside it behind an authenticator, so a value a
    /// caller wrote itself names no position and is refused. Only the member's ABSENCE
    /// names the beginning of the list — a value no mint can produce is refused even when
    /// it carries nothing at all, because what starts a walk is asking for a page without a
    /// token, not passing a token that happens to say nothing.
```

The mint, lower-case hex only — describe_report_definitions.rs:245-247:
```
fn encode_page_token(key: crate::state::PageTokenKey, resume_at: usize) -> String {
    hex::encode(key.mint(&resume_at.to_string()))
}
```

The read, case-insensitive — describe_report_definitions.rs:249-258 (the restated rule) and :273-277 (the code):
```
/// Refused with [`invalid_page_token`] when the token is not one this operation issued —
/// one that is not hex, one too short to carry an authenticator (the empty string, which
/// the modelled length of 0..256 admits, among them), one whose authenticator does not
/// match the position it travels with (so one minted under another store's key as well),
```
```
    let resume_at: usize = hex::decode(token)
        .ok()
        .and_then(|bytes| key.cursor_of(&bytes))
        .and_then(|cursor| cursor.parse().ok())
        .ok_or_else(invalid)?;
```
`hex::decode` accepts `A`-`F` as well as `a`-`f`, so the upper-cased spelling of an issued token yields the identical byte string and `PageTokenKey::cursor_of` verifies it (services/common/src/page_tokens.rs:81-88 verifies the bytes, not the rendering).

No test states a reason for accepting the spelling. The forged-token table enumerates every other family — tests/all/page_token_issuance.rs:86-139 lists "the hex of the first report's name", "another store's token for the same position", "a bare ordinal", "not hex at all", "an odd number of hex digits", "hex that is too short to carry an authenticator", "an issued token with byte N changed", "... with its last byte dropped", "... with a byte appended" — and tests/all/report_definition_lifecycle.rs:1053-1060 lists "not an encoded name at all", "an odd number of hex digits", "a well-formed token naming a report the account does not hold". An upper-cased issued token appears in neither table (confirmed by grep for `upper|to_uppercase` across tests/all, which matches nothing).

## Steps to Reproduce

1. Mount this service on an emulator and create (or seed) 7 report definitions so the account holds more than one page's worth.
2. POST / with `X-Amz-Target: AWSOrigamiServiceGatewayService.DescribeReportDefinitions` and body `{"MaxResults": 5}`; read the `NextToken` out of the response — it is lower-case hex, as `hex::encode` renders it.
3. Upper-case every hex digit of that token (e.g. `6c61…` -> `6C61…`), a string `encode_page_token` can never produce.
4. POST the same target with `{"NextToken": "<upper-cased token>"}`: the service answers HTTP 200 with the second page.
5. Expected, per describe_report_definitions.rs:154-159 and :249-258: HTTP 400 `ValidationException` with the message "The NextToken in the request is not valid. Pass the NextToken a previous DescribeReportDefinitions response returned.", because the value is not a token this operation issued.
