Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 7fd1b966b96296a07bbd8df4cf16594381f116e5

# PutOutboundRequestBatch's double-encoded refusal envelope is keyed on the `outboundRequests` member, so a refusal of its `id` path label arrives bare

_Filed: 2026-11-29T10:38:09Z_
_Operation: PutOutboundRequestBatch | Class: error-response_

> _Note: this issue was identified against the code base at commit `7fd1b966b96296a07bbd8df4cf16594381f116e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service/validation.rs` states ONE rule about this operation's refusal body: every validation failure of `PutOutboundRequestBatch` carries the clause nested in a `{ "message": … }` JSON document, and a client "reading its refusal decodes `Error.Message` to reach the clause". The implementation does not key on the operation at all — it keys on whether SOME violation's first path segment is the literal member name `outboundRequests` (`belongs_to_outbound_batch`). The member name is used as a proxy for operation identity, and the proxy misses every refusal of this operation that does not name that member.

`PutOutboundRequestBatch`'s OTHER input member is `id`, an `@httpLabel` of `CampaignId` (len 1..256, pattern `^[-:/a-zA-Z0-9]+$`). A request to `PUT /v2/campaigns/<id outside that shape>/outbound-requests` with a well-formed body produces exactly one violation, at path `id`. `belongs_to_outbound_batch` is then false, `refusal()` falls through to `Some(stated)` without the nesting, and the same operation answers the same `400 ValidationException` with a BARE clause instead of the JSON document the module says it carries. A client that follows the documented contract and JSON-decodes `Error.Message` fails on that refusal while succeeding on the sibling refusal of the same call.

That the `id` violation really is reachable and really is answered as a reworded `ValidationException` is pinned by the crate's own suite for a sibling operation on the same path family (`DescribeCampaign`'s `id` path label, `GET /v2/campaigns/not!an!id` -> 400 `ValidationException` quoting `CampaignId`'s pattern). Nothing in the crate states a reason for the batch's `id` refusal to be enveloped differently from its body refusals: both the unit test and the wire suite drive only `outboundRequests.*` paths, and the wire suite's own doc even claims the opposite of what it tests ("so the envelope is not an artefact of one member" — while both of its rows are that one member).

## Evidence

The rule the module states, twice.

services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/service/validation.rs:40-41:

```
//! and one operation's refusal body is double-encoded: `PutOutboundRequestBatch` carries the
//! whole envelope nested in a `{ "message": … }` JSON document ([`in_json_document`]).
```

src/service/validation.rs:176-177 (the `in_json_document` doc):

```
/// `PutOutboundRequestBatch` is the one operation whose validation failures carry this
/// envelope, so a client reading its refusal decodes `Error.Message` to reach the clause.
```

The implementation keys on a MEMBER NAME instead, and says so — src/service/validation.rs:72-81:

```
/// `PutOutboundRequestBatch`' own list member, the one member no other operation of this
/// model declares (`smithy_query(query="operation", operation="PutOutboundRequestBatch")`).
///
/// It is how a refusal of THAT operation is told from every other one's: the boundary seam
/// is handed the violations and not the operation they came from, and this operation is the
/// one whose refusal body AWS double-encodes. Keying the choice on the operation itself
/// would take the refusal seam in the agent-immutable `smithy-server-runtime` carrying that
/// identity, which a service crate cannot change; until it does, the member this model
/// declares exactly once is what names the operation.
const OUTBOUND_REQUESTS_MEMBER: &str = "outboundRequests";
```

src/service/validation.rs:167-171:

```
fn belongs_to_outbound_batch(violations: &[Violation]) -> bool {
    violations
        .iter()
        .any(|violation| violation.path.split('.').next() == Some(OUTBOUND_REQUESTS_MEMBER))
}
```

src/service/validation.rs:269-275 — the nesting is applied only on that branch, and the bare envelope is returned otherwise:

```
    if belongs_to_outbound_batch(violations) {
        return Some(Refused {
            message: in_json_document(&stated.message),
            ..stated
        });
    }
    Some(stated)
```

The other member of this operation's input, which produces a violation at path `id` — `smithy_query(query="operation", operation="PutOutboundRequestBatch")`:

```
"input": {"id": {"target": "CampaignId", "httpLabel": true, "required": true,
  "length": {"min": 1, "max": 256}, "pattern": "^[-:/a-zA-Z0-9]+$"}, …}
```

That an `id` path label outside that shape IS answered as a reworded `ValidationException` is pinned for the same path family — tests/all/validation_refusal_wording.rs:150-156:

```
        (
            "DescribeCampaign's id path label",
            "GET",
            "/v2/campaigns/not!an!id".to_string(),
            Value::Null,
            CAMPAIGN_ID_PATTERN_BODY,
        ),
```

Test coverage of the envelope rule reaches only the `outboundRequests` member, while claiming otherwise — tests/all/validation_refusal_wording.rs:335-341:

```
/// `PutOutboundRequestBatch`'s refusal body is double-encoded: the clause arrives
/// nested in a `{ "message": … }` JSON document. Its sibling batch operation's does
/// not, so the envelope belongs to that one operation and not to every batch.
///
/// The rows differ along which constraint of the batch failed, so the envelope is not
/// an artefact of one member.
#[tokio::test]
async fn the_outbound_batch_states_its_refusal_in_a_json_document() {
```

yet both of its rows are that one member — tests/all/validation_refusal_wording.rs:360 and :380:

```
                "outboundRequests.1.member.clientToken",
...
                "outboundRequests.2.member.clientToken",
```

and the unit test beside the code does the same — src/service/validation.rs:390-394:

```
        let batch = stated(&[violation(
            "outboundRequests.1.member.clientToken",
            ViolationKind::Pattern(r"^[a-zA-Z0-9_\-.]*$".to_string()),
            Some("bad token!"),
        )])
```

So no test, comment or doc in the crate states a reason for the `id`-only refusal of this operation to skip the envelope the module declares for it.

## Steps to Reproduce

1. Onboard a Connect instance (`PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}`) and wait out `ONBOARDING_JOB_DURATION`, then `PUT /v2/campaigns` to create a campaign with a telephony `channelSubtypeConfig`; note the campaign id.
2. Drive the body-member refusal: `PUT /v2/campaigns/{id}/outbound-requests` with `{"outboundRequests": [{"clientToken": "bad token! not allowed", "expirationTime": "<far future>", "channelSubtypeParameters": {"telephony": {"destinationPhoneNumber": "+15555550100", "attributes": {}}}}]}`. Response: 400 `ValidationException`, `message` = `{ "message": "1 validation error detected: …" }` — the documented double-encoded envelope.
3. Drive the path-label refusal of the SAME operation: `PUT /v2/campaigns/not!an!id/outbound-requests` with a well-formed body (a `clientToken` inside `ClientToken`'s pattern, a future `expirationTime`, a telephony `channelSubtypeParameters`).
4. Response: 400 `ValidationException`, but `message` = `1 validation error detected: Value 'not!an!id' at 'id' failed to satisfy constraint: Member must satisfy regular expression pattern: [-:/a-zA-Z0-9]+` — the BARE clause, not nested in a `{ "message": … }` document.
5. JSON-decode `Error.Message` as src/service/validation.rs:176-177 says a client of this operation does: step 2's refusal decodes, step 4's does not. The same operation answers two different envelope shapes.
6. The same divergence follows for an `id` past `CampaignId`'s 256-character maximum, and for any other refusal of this operation whose only violation is the `id` path label.
