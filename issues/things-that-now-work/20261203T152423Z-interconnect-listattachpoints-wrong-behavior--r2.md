Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: a258c8a07b820c5fe33b23fe1f39aafdc538887e

# Gateway attach-point descriptors are published verbatim, without the two guarantees the crate documents its ARN sibling as making

_Filed: 2026-12-03T15:24:23Z_
_Operation: ListAttachPoints | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `a258c8a07b820c5fe33b23fe1f39aafdc538887e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListAttachPoints` publishes one page over two descriptor readers: `crate::state::arn_attach_point_descriptors` (the Connections this service owns) and `crate::state::direct_connect::attach_points` (the account's Direct Connect gateways). The crate states twice that the listing and the two attach-point WRITERS cannot disagree — "what a Connection may be attached to is exactly what the listing offers" — and the ARN reader is explicitly engineered so that the `identifier` it publishes satisfies `AttachPoint$arn`'s own modelled `@length`/`@pattern` and so that the required `name` is never empty.

`descriptor_of`, the gateway reader, makes neither guarantee: it copies `directConnectGatewayId` straight into `AttachPointDescriptor$identifier` without holding it to `AttachPoint$directConnectGateway`'s modelled `@length(36, 36)` / `^[0-9a-fA-F]{8}-...$` — the very constraint `crate::state::is_gateway_identifier_text` exists to state and that both writers refuse a value for as INVALID INPUT (`attach_point_violation` -> `invalid_attach_point`, HTTP 400 `InterconnectValidationException`). So a gateway whose id is not spelled that way is OFFERED by the listing and then refused as a malformed request by the very writers the crate says cannot drift from it — the opposite class of answer from the "this account holds no such attach point" the crate reserves for an identifier it did not offer.

The `name` fallback has the same shape of hole: `unwrap_or(identifier)` covers only an ABSENT name, so a gateway reporting `Some("")` is published with an empty `name` — exactly the "reported unnamed" outcome the comment above that line says the fallback exists to prevent, and exactly the property the ARN sibling's doc claims "the gateway form" also makes.

The fix is local to `descriptor_of`: hold the published identifier to the rule the crate already owns (`is_gateway_identifier_text`) the way the ARN form is held to `is_connection_arn_text`'s invariants, and treat an empty name the same way an absent one is treated. This does not reverse the already-fixed "ListAttachPoints offers only gateways, while the two attach-point writers also accept connection ARNs the listing never reports" gap — the ARN half stays listed; this is about the gateway half's own values.

## Evidence

The invariant the crate states for the whole listing — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:25-27:
```
//! ([`arn_attach_point_descriptors`]). `ListAttachPoints` reports BOTH, and both writers
//! of a connection's attach point resolve what they are given from those same two readers,
//! so what a Connection may be attached to is exactly what the listing offers.
```

and again for the gateway reader itself — src/state/direct_connect.rs:128-130:
```
/// Answered from the same reader [`attach_points`] reports, so what a Connection may be
/// attached to is exactly what `ListAttachPoints` offers for that Environment — the two
/// cannot drift apart.
```

What the ARN sibling is documented to guarantee — src/state.rs:925-932:
```
/// `AttachPointDescriptor$type` is "the type of this AttachPoint, which will dictate the
/// syntax of the identifier", so the ARN form ([`ATTACH_POINT_TYPE_ARN`]) carries the
/// connection's FULL ARN as its `identifier` — the value the member's own pattern spells
/// out, so what the listing publishes is exactly what a create may send back. `name` is
/// "the descriptive name of the identifier attach point", which for a Connection is its
/// own `description`: a create that carried none leaves the record describing the
/// connection by its id, so the required member is never empty — the same fallback the
/// gateway form makes ([`direct_connect`]).
```
(and src/state.rs:1406-1412, where `connection_arn` is documented as minting a value inside `AmazonResourceName`'s own `@length`/`@pattern` precisely so the published value stays addressable.)

What the gateway reader actually publishes — src/state/direct_connect.rs:89-110:
```
fn descriptor_of(
    gateway: &::aws_sdk_directconnect::types::DirectConnectGateway,
) -> Option<AttachPointDescriptor> {
    let identifier = gateway.direct_connect_gateway_id()?;
    if gateway
        .direct_connect_gateway_state()
        .is_none_or(|state| state.as_str() != GATEWAY_READY_STATE)
    {
        return None;
    }
    Some(AttachPointDescriptor {
        r#type: crate::state::ATTACH_POINT_TYPE_DIRECT_CONNECT_GATEWAY.to_string(),
        // `AttachPointDescriptor$name` is required and is "the descriptive name of the
        // identifier attach point": a gateway carries its own name, and one that reports
        // none is named by its identifier rather than reported unnamed.
        name: gateway
            .direct_connect_gateway_name()
            .unwrap_or(identifier)
            .to_string(),
        identifier: identifier.to_string(),
    })
}
```
No call to `is_gateway_identifier_text`, and `unwrap_or` does not cover `Some("")`.

The rule the crate already owns, and that the writers apply to the same value — src/state.rs:855-865:
```
pub fn is_gateway_identifier_text(identifier: &str) -> bool {
    const GROUP_WIDTHS: [usize; 5] = [8, 4, 4, 4, 12];
    ...
}
```
reached from src/state.rs:891-899 (`attach_point_violation`) and applied by the writers at src/state/direct_connect.rs:260-262:
```
    if let Some(message) = crate::state::attach_point_violation(attach_point) {
        return Err(E::invalid_attach_point(message));
    }
```
and src/state.rs:1014 (`judge_attach_point_in_store` -> `judge_attach_point_value`), reached by both writers at src/ops/create_connection.rs:232 and src/ops/accept_connection_proposal.rs:224.

The member constraints the published identifier is never checked against (Smithy model, `AttachPoint`):
`directConnectGateway` -> `DirectConnectGatewayAttachPoint`, `@length(min: 36, max: 36)`, `@pattern ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$`.

Test coverage of both sides, which a fix must leave passing:
* tests/all/attach_point_member_constraints.rs:50-61 — "The `@length` the model gives `AttachPoint$directConnectGateway` — one value, because the member is modelled `@length(36, 36)`", the writer side of the rule;
* tests/all/attach_point_judgement_is_shared.rs:6-13 — "an `attachPoint` naming a Direct Connect gateway is judged against the attach points of the account by one rule, whichever operation writes it";
* tests/all/attach_points_are_scoped_to_the_environment.rs:43-46 and :129 (`a_create_accepts_exactly_what_the_environments_listing_offers`) — the listing-equals-writer claim, exercised only with peer gateways whose ids already happen to be well-formed UUIDs and whose names are non-empty, which is why the hole is latent rather than caught.

## Steps to Reproduce

1. Read services/service-com-amazonaws-interconnect-interconnect/src/state.rs:925-932: the ARN descriptor's doc states that what the listing publishes "is exactly what a create may send back" and that the required `name` is "never empty — the same fallback the gateway form makes".
2. Read src/state/direct_connect.rs:89-110 (`descriptor_of`): the identifier is `gateway.direct_connect_gateway_id()?` copied verbatim — `crate::state::is_gateway_identifier_text` (state.rs:855) is never called — and `name` is `direct_connect_gateway_name().unwrap_or(identifier)`, which covers an absent name but not `Some("")`.
3. Read src/state/direct_connect.rs:260-262 and src/state.rs:1014: both writers of a connection's attach point put the SAME value through `attach_point_violation` first and answer `invalid_attach_point` (400 `InterconnectValidationException`) for a `directConnectGateway` outside the member's modelled 36-character hex-group spelling.
4. Conclude: for any gateway the peer reports whose id is not spelled as the member's pattern spells one, ListAttachPoints publishes it (src/ops/list_attach_points.rs:262-304 chains `gateway_descriptors` into the page unfiltered) while CreateConnection / AcceptConnectionProposal refuse the same identifier as a malformed REQUEST — contradicting src/state.rs:25-27 and src/state/direct_connect.rs:128-130, which both state the listing and the writers "cannot drift apart".
5. Likewise, a gateway reporting an empty name is published with `name: ""`, the "reported unnamed" outcome the comment at src/state/direct_connect.rs:101-103 says the fallback exists to prevent and that src/state.rs:930-932 claims the gateway form prevents.
