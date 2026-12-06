Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 41cecf02ef489c15430889ae70f7e7e71682c4c1

# A NextToken this service never minted decodes into a usable position, contradicting the cursor's own stated rule

_Filed: 2026-12-03T18:39:09Z_
_Operation: ListConnectors | Class: pagination_

> _Note: this issue was identified against the code base at commit `41cecf02ef489c15430889ae70f7e7e71682c4c1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both paginated listings guard their cursor with `crate::state::decode_cursor`, whose whole authenticity test is a FIXED, PUBLIC plaintext marker that the encoder hex-encodes together with the scope and the resume key. Nothing about a minted token is secret or unforgeable, so a caller can assemble a `NextToken` the service never issued — hex of `pca-connector-scep-after:<scope>\n<key>`, right-padded with `==` so it matches `NextToken`'s `@pattern` — and have it decode to `Ok(Some(key))`. The listing then resumes from that arbitrary key and answers 200 with a page, where both handlers state the answer must be the modelled `ValidationException`.

The defect is the contradiction between the rule the crate writes down and the code under it: the comment on `CURSOR_PREFIX` claims the prefix is what makes an unminted token undecodable, but a fixed public string in the plaintext proves nothing about who wrote it. The same forged token is honoured by `ListChallengeMetadata` (same helper, scope `challenges/<connector-arn>`), so the effect is on both paginated operations; the scope check only confirms the caller named the region/connector it already addressed in the request, so it rules nothing out.

The crate's own dependency `service-common` already carries the authenticated form of exactly this helper (`service_common::page_tokens`), and the crate already uses five other `service_common` modules (`front_door`, `data_plane_addressing`, `validation_message`, `iam_authorization`, `query_parameter`).

## Evidence

The rule the crate states, and the code that cannot hold it:

`services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs:1645-1647`
```
/// Prefix the cursor plaintext carries, so a token this service never minted cannot decode
/// into a usable position.
const CURSOR_PREFIX: &str = "pca-connector-scep-after:";
```

But the token is nothing but hex of that public prefix plus the scope and key — `services/.../src/state.rs:1688-1695`:
```
pub fn encode_cursor(scope: &str, key: &str) -> String {
    let encoded = ::hex::encode(format!("{CURSOR_PREFIX}{scope}{CURSOR_SEPARATOR}{key}"));
    if encoded.len() % 4 == 0 {
        encoded
    } else {
        format!("{encoded}{CURSOR_PADDING}")
    }
}
```

and the decoder accepts anything of that shape — `services/.../src/state.rs:1699-1716`:
```
let bytes = ::hex::decode(body).map_err(|_| MalformedCursor)?;
let text = String::from_utf8(bytes).map_err(|_| MalformedCursor)?;
let body = text.strip_prefix(CURSOR_PREFIX).ok_or(MalformedCursor)?;
let (token_scope, key) = body.split_once(CURSOR_SEPARATOR).ok_or(MalformedCursor)?;
if token_scope != scope {
    return Err(MalformedCursor);
}
Ok(Some(key.to_string()))
```

The handlers that state the opposite outcome — `services/.../src/ops/list_connectors.rs:166-179`:
```
// A `NextToken` this service never minted names no position to resume from. The
// operation models no pagination-specific error, and `ValidationException`'s own
// doc names "an invalid pagination token" as one of its cases.
...
message: "Invalid pagination token: it was not issued by this service".to_string(),
```
and `services/.../src/ops/list_challenge_metadata.rs:178-190` (same sentence, same helper, scope `cursor_scope_challenges(&input.connector_arn)`).

The authenticated helper already available to this crate — `services/common/src/page_tokens.rs:5-17`:
```
//! The position the token names travels INSIDE it — there is no page kept on the
//! side to look up — so a read that only checks the token's SHAPE honours any value of
//! that shape, and a caller can name a position the service never offered...
//! So a token carries an AUTHENTICATOR over its own cursor, computed under a secret the
//! issuing store draws from the system's randomness and never reveals ([`PageTokenKey`])
```
and it is reachable: `services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/Cargo.toml:37` — `service-common = { path = "../common" }`; `services/common/src/lib.rs:911` — `pub mod page_tokens;`.

Test coverage leaves the case open: `tests/all/connector_lifecycle.rs:1240-1244` is the only unminted-token suite, and all three rows are base64 text that is not valid hex, so none of them reaches the prefix/scope path:
```
("base64url of unrelated text", "bm90LWEtY3Vyc29yLWF0LWFsbA=="),
("base64url of the text \"foo\"", "Zm9v"),
("padded four-character group", "YWJjZA=="),
```

## Steps to Reproduce

1. Create three connectors in us-east-1 and let the clock settle them to ACTIVE, noting their ARNs in sorted order (A < B < C).
2. Build a forged cursor plaintext for the connector listing: `pca-connector-scep-after:connectors/us-east-1\n<ARN A>` (the scope is `cursor_scope_connectors(region)`, state.rs:1664-1666).
3. Hex-encode that plaintext; if the hex length is not a multiple of 4, append `==` so the value matches NextToken's `@pattern`.
4. Call `GET /connectors?NextToken=<that value>` signed for us-east-1.
5. Observed: HTTP 200 with a page resuming after ARN A (connectors B and C). Expected per list_connectors.rs:166-179: HTTP 400 ValidationException "Invalid pagination token: it was not issued by this service", because this service never minted that token.
6. Repeat with scope `challenges/<connector-arn>` against `GET /challengeMetadata?ConnectorArn=<arn>&NextToken=<forged>`; the same forged token is honoured there.
