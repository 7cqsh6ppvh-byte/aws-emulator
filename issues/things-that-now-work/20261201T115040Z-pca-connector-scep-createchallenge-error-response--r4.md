Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: e2e41f18b14b4aea0fe6d3f54933be2b853c7e46

# state.rs states an invariant for ResourceNotFoundException$ResourceType that reference_not_found breaks

_Filed: 2026-12-01T11:50:40Z_
_Operation: CreateChallenge | Class: error-response_

> _Note: this issue was identified against the code base at commit `e2e41f18b14b4aea0fe6d3f54933be2b853c7e46`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state.rs` documents, in three places at the top of the file, that the `ResourceType` member of this service's errors can only ever carry one of the two resource KINDS — including for a create whose reference could not be resolved — and that this is ENFORCED by the builders taking a `ResourceKind` rather than a `&str`. The builder that actually words a create's unresolvable reference, `reference_not_found`, takes a bare `&str` and copies it straight into `resource_type`, so `CreateChallenge` answers `ResourceType: "ConnectorArn"` and `CreateConnector` answers `ResourceType: "CertificateAuthorityArn"` — exactly the value the doc above claims no caller can put there ("the name of the input member a reference arrived in included").

The crate therefore answers one question about one response field two ways in one file: the constants' and `ResourceKind`'s docs (lines 72-103) say a kind, `reference_not_found`'s own doc and body (lines 980-991) say the request member. The second is what the code does and what the test suite pins with a stated reason, so the defect to resolve is the invariant the earlier docs assert and the code does not hold — a maintainer reading `ResourceKind`'s rationale would believe a value outside the two-word domain is unreachable, and would also believe `resource_type_of`'s documented rule ("an ARN that merely REFERENCES the resource a connector is built around … belongs to the connector kind") is applied on this path, when that function is never reached from it. No response and no existing test needs to change to make the file consistent with itself.

## Evidence

Model (kind-A text the docs quote): smithy_query shape ResourceNotFoundException, member ResourceType — "The resource type, which can be either <code>Connector</code> or <code>Challenge</code>."

Claim side, services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs:74-78:
```
/// `Challenge`"). Those two words are the ONLY values any error of this service puts in that
/// member, whichever operation answers it: a read reports the kind of the resource it was
/// asked about and a create the kind of the reference it could not resolve (see
/// [`resource_not_found`] and [`reference_not_found`]);
```
state.rs:89-93:
```
/// The domain is a type rather than a `&str` parameter because that member is where a value
/// outside it would be observable: every builder that fills `ResourceType` takes one of these
/// ([`resource_not_found`], [`reference_not_found`]), so no caller can put a string the model
/// does not admit — the name of the input member a reference arrived in included — into that
/// member.
```
state.rs:97-99 (`ResourceKind::Connector`): "A connector: the resource this service's connector ARNs name, and the kind an ARN that merely REFERENCES the resource a connector is built around is reported as."

Code side, state.rs:986-991:
```
pub fn reference_not_found(member: &str, resource_arn: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("{member} was not found: {resource_arn}."),
        resource_id: resource_arn.to_string(),
        resource_type: member.to_string(),
```
and its own doc, state.rs:980-981: "RECORDED behaviour for `ResourceType`: this case reports the request MEMBER, not a resource kind."

Callers that reach it: src/ops/create_challenge.rs:377-383 (`reference_not_found(crate::state::MEMBER_CONNECTOR_ARN, connector_arn)`, with `MEMBER_CONNECTOR_ARN = "ConnectorArn"` at state.rs:126) and src/ops/create_connector.rs:520-525 (`MEMBER_CERTIFICATE_AUTHORITY_ARN = "CertificateAuthorityArn"`, state.rs:123).

Test coverage that pins the CODE side (so the fix is to the stale invariant docs, not to the wire): tests/all/resource_not_found_message.rs:724-732 ("let expected_type = if *op == Op::CreateChallenge { CONNECTOR_REFERENCE_MEMBER } else { addressed_kind };") and tests/all/resource_not_found_message.rs:825-832 (`assert_not_found(..., CONNECTOR_REFERENCE_MEMBER, CONNECTOR_REFERENCE_MEMBER)`).

## Steps to Reproduce

1. Read services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs lines 72-103: the `RESOURCE_TYPE_CONNECTOR` and `ResourceKind` docs state that `Connector`/`Challenge` are the ONLY values any error of this service puts in `ResourceType`, name `reference_not_found` as one of the builders that enforces it, and say a referencing ARN is reported as the connector kind.
2. Read state.rs:986-991: `reference_not_found(member: &str, resource_arn: &str)` sets `resource_type: member.to_string()`.
3. POST /challenges with a well-formed `ConnectorArn` that names no stored connector (src/ops/create_challenge.rs:270-273 -> `not_found` at 377) and observe `ResourceType: "ConnectorArn"` in the 404 body — a value outside the domain the docs at lines 74-78/89-93 claim is unreachable.
4. POST /connectors with a `CertificateAuthorityArn` Private CA holds nothing under (src/ops/create_connector.rs:269-272 -> `certificate_authority_not_found` at 520) and observe `ResourceType: "CertificateAuthorityArn"`.
5. Note that `resource_type_of` (state.rs:915-920), whose doc explains how a referencing ARN maps onto the connector kind, is never called on this path — its only caller is `tags_cannot_be_changed_message` (state.rs:1068).
