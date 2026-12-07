Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 1d351246a999e665c00cb495539dd8aef57971ab

# cannotParse refusal of a gzip-encoded request names no member, because unreadable_members re-reads the body without the protocol's gzip inflation

_Filed: 2026-12-07T04:22:24Z_
_Operation: ListRecommendedActions | Class: error-response_

> _Note: this issue was identified against the code base at commit `1d351246a999e665c00cb495539dd8aef57971ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListRecommendedActions` is served through the `ModelledValidation` seam in `src/service.rs`. That seam reads the request body TWICE, and the two reads disagree about transport encoding:

1. `ModelledValidation::refusal` reads it through `protocol.deserialize_input(req, schema)` (src/service.rs:154). For the awsJson protocol this service declares, that function INFLATES a `content-encoding: gzip` body before handing it to the codec (vendor/smithy-schema-server/src/rpc.rs:330-356).
2. When that read fails, `ModelledValidation::unreadable_members` re-reads the SAME request with `req.body().bytes()` and `serde_json::from_slice` directly (src/service.rs:224-231) — no inflation at all.

Consequence: for a request sent with `content-encoding: gzip` whose inflated JSON carries a member the codec cannot read (e.g. `{"maxResults":"ten"}`), step 1 fails as a `ProtocolError::Serde`, step 2 tries to `serde_json::from_slice` the still-compressed bytes, that parse fails, and `unreadable_members` returns an EMPTY vector. `cannot_parse_input(&[])` then builds a `ValidationException` whose `message` is only `"The request could not be read."` and whose `fieldList` is `None` — the caller is never told WHICH member could not be read.

The same body sent uncompressed is refused with a `fieldList` entry naming `maxResults` and the class/type facts. So the detail of the refusal silently depends on the transport encoding, which the crate's own docs say it must not: the member-naming is described as unconditional, and the empty answer is documented as reserved for a body that genuinely has "no member to name".

Note this is not a "gzip is unsupported" gap: a gzip-encoded request that is VALID is served normally, because `refusal` returns `None` and the generated walk re-reads the body through the same gzip-aware `deserialize_input`. Only the refusal path degrades.

## Evidence

Crate side 1 — the gzip-aware read the seam uses first:
`services/.../src/service.rs:154`: `let error = match protocol.deserialize_input(req, schema) {`
and what that call does, in the protocol this model declares, `vendor/smithy-schema-server/src/rpc.rs:330-336`:
```
        let is_gzip = request
            .headers()
            .get("content-encoding")
            .map(|v| v.contains("gzip"))
            .unwrap_or(false);

        if is_gzip {
```
(rpc.rs:340 `let mut decoder = flate2::read::GzDecoder::new(body).take(limit);`)

Crate side 2 — the re-read that skips it, `services/.../src/service.rs:224-231`:
```
        let Some(body) = req.body().bytes() else {
            return Vec::new();
        };
        let Ok(serde_json::Value::Object(members)) =
            serde_json::from_slice::<serde_json::Value>(body)
        else {
            return Vec::new();
        };
```

The rule the crate states and this breaks — `services/.../src/service.rs:202-205`:
```
    /// Found by reading each member of the body ON ITS OWN through the SAME codec
    /// that failed on the whole body: a member that reads in isolation is not one the
    /// codec choked on, and one that does not read is reported.
```
and `services/.../src/service.rs:216-218`, which scopes the empty answer to a body that has no member:
```
    /// An empty answer is the honest one for a body with no member to name — one that
    /// is not an object, or does not parse as JSON at all — and the model allows it:
    /// `fieldList` is optional where `reason` is not.
```

The handler's own contract for this refusal — `services/.../src/ops/list_recommended_actions.rs:477-479`:
```
/// that could not be read at all. `members` names each input member whose value
/// could not be read, so a client is told WHERE the request could not be read and
/// not merely that it could not.
```
(`pub fn cannot_parse_input` is at `src/ops/list_recommended_actions.rs:492`; it emits `field_list: (!field_list.is_empty()).then_some(field_list)` at line 508, so an empty vector means NO `fieldList` member at all.)

Test coverage: none. `grep -n 'gzip|content-encoding'` over the whole crate (src and tests) returns no matches, so no test pins the current behaviour and no comment states a reason for it. The uncompressed case IS pinned, by `tests/all/unreadable_input.rs` (module doc, lines 18-23: "It also pins what a refusal of an unreadable input may SAY: the class of JSON value that arrived and the modelled type it could not be read into").

## Steps to Reproduce

1. POST / to the bcm-recommended-actions service with `X-Amz-Target: AWSBillingAndCostManagementRecommendedActions.ListRecommendedActions`, `content-type: application/x-amz-json-1.0` and the plain body `{"maxResults":"ten"}`.
2. Observe the 400 `ValidationException`: `reason` is `cannotParse` and `fieldList` carries one entry whose `name` is `maxResults`, naming the JSON class that arrived and the modelled type it could not be read into.
3. Gzip-compress the identical body and resend the same request with the extra header `content-encoding: gzip`.
4. Observe the 400 `ValidationException` again, but now `message` is exactly `"The request could not be read."` and `fieldList` is absent — the member that could not be read is no longer named, even though `vendor/smithy-schema-server/src/rpc.rs:330-356` inflated the very same body for the first read at `src/service.rs:154`.
5. For contrast, gzip-compress a VALID body such as `{}` and resend with `content-encoding: gzip`: it is served 200 normally, showing the encoding is otherwise supported end to end and only the refusal path loses the member names.
