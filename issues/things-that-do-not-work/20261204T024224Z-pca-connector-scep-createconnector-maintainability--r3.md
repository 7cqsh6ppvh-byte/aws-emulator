Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 5eb320739aea068dc817b6827c9005376a3542d9

# state.rs documents an invariant on ResourceType that reference_not_found breaks, and states the opposite rule 25 lines later

_Filed: 2026-12-04T02:42:24Z_
_Operation: CreateConnector | Class: maintainability_

> _Note: this issue was identified against the code base at commit `5eb320739aea068dc817b6827c9005376a3542d9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` is the single place this service builds its `ResourceNotFoundException`, and it documents a type-safety invariant for the `ResourceType` member twice (on `RESOURCE_TYPE_CONNECTOR` and on the `ResourceKind` enum): the member can only ever carry one of the two resource kinds, specifically BECAUSE every builder that fills it takes a `ResourceKind` rather than a `&str`, and `reference_not_found` is named as one of those builders.

`reference_not_found` does not take a `ResourceKind`. It takes `member: &str` and writes that string straight into `resource_type`, so the values actually observable in that member include `"CertificateAuthorityArn"` (from `CreateConnector`) and `"ConnectorArn"` (from `CreateChallenge`) — i.e. exactly "the name of the input member a reference arrived in", the one case the invariant doc says cannot happen. Its own doc comment, 25 lines further down the same file, states the opposite rule ("this case reports the request MEMBER, not a resource kind"), so one file carries two mutually exclusive statements of the same rule and the code can only satisfy one.

The defect is the false invariant, not the wire value: the member-name behaviour is deliberate, grounded in a recording, and pinned by `tests/all/resource_not_found_message.rs`. A maintainer reading state.rs:86-94 is told `ResourceType` is closed over `ResourceKind` by construction and that the `&str`-taking builder enforces it, which is not true of the code underneath. Correcting the stale statements (or making `reference_not_found` carry the kind alongside the member, as `not_found` already does for `resource_not_found`) leaves every response byte and every existing test unchanged.

## Evidence

Side 1 — the invariant, `services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs:74-78`:
```
/// `Challenge`"). Those two words are the ONLY values any error of this service puts in that
/// member, whichever operation answers it: a read reports the kind of the resource it was
/// asked about and a create the kind of the reference it could not resolve (see
/// [`resource_not_found`] and [`reference_not_found`]); so do a conflict over a connector and
/// a quota counted in connectors.
```
and `state.rs:89-94`:
```
/// The domain is a type rather than a `&str` parameter because that member is where a value
/// outside it would be observable: every builder that fills `ResourceType` takes one of these
/// ([`resource_not_found`], [`reference_not_found`]), so no caller can put a string the model
/// does not admit — the name of the input member a reference arrived in included — into that
/// member.
```

Side 2 — the code under it, `state.rs:986-992`:
```
pub fn reference_not_found(member: &str, resource_arn: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("{member} was not found: {resource_arn}."),
        resource_id: resource_arn.to_string(),
        resource_type: member.to_string(),
    }
}
```
It takes a `&str`, not a `ResourceKind`, and writes it into `resource_type`.

Side 3 — the contradicting doc on that same function, `state.rs:980-981`:
```
/// RECORDED behaviour for `ResourceType`: this case reports the request MEMBER, not a resource
/// kind.
```

The strings that reach the member: `src/ops/create_connector.rs:520-526`
```
fn certificate_authority_not_found(certificate_authority_arn: &str) -> CreateConnectorError {
    CreateConnectorErrorModeled::ResourceNotFoundException(crate::state::reference_not_found(
        crate::state::MEMBER_CERTIFICATE_AUTHORITY_ARN,
```
with `state.rs:123`: `pub const MEMBER_CERTIFICATE_AUTHORITY_ARN: &str = "CertificateAuthorityArn";`, and `src/ops/create_challenge.rs:377-381` passing `crate::state::MEMBER_CONNECTOR_ARN` (`state.rs:126`: `"ConnectorArn"`).

A related stale sentence in the same helper family, `state.rs:938-941`, says the kind is "read off the ARN that resolved to nothing ([`resource_type_of`])" — but `resource_not_found` (state.rs:962-967) takes the kind as a caller parameter, and `resource_type_of` is called from exactly one place in the crate, `tags_cannot_be_changed_message` (state.rs:1068).

Test coverage that must stay green: `tests/all/resource_not_found_message.rs:702-760` (`resource_type_names_what_the_call_could_not_resolve_whichever_operation_answers`) and `:773-873` (`a_create_words_its_sentence_from_the_member_the_reference_arrived_in`), which assert `answer.body["ResourceType"] == CONNECTOR_REFERENCE_MEMBER` for `CreateChallenge` and the resource kind for the reads — i.e. they pin side 2/3 and contradict side 1.

## Steps to Reproduce

1. Read `services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs:86-94` and note the stated reason `ResourceKind` is a type: "every builder that fills `ResourceType` takes one of these ([`resource_not_found`], [`reference_not_found`]), so no caller can put a string the model does not admit — the name of the input member a reference arrived in included — into that member."
2. Read `reference_not_found` at `state.rs:986-992`: its signature is `(member: &str, resource_arn: &str)` and it assigns `resource_type: member.to_string()`.
3. Read `state.rs:980-981` on that same function: "this case reports the request MEMBER, not a resource kind" — the opposite rule, in the same file.
4. Confirm the observable value: `CreateChallenge` with a well-formed `ConnectorArn` that names no connector answers 404 with `ResourceType: "ConnectorArn"` (pinned by `tests/all/resource_not_found_message.rs:825-832`), a string that is neither `Connector` nor `Challenge`.
5. Conclude that the invariant doc at state.rs:74-78 / 86-94 describes a rule this crate's own code and its own tests do not hold, and that exactly one of the two in-file statements can be kept.
