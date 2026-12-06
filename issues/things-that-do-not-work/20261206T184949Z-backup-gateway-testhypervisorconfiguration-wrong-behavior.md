Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 7e8e16486cd9f7334370cd7ea51af0a4574fcb2b

# MissingResource::Hypervisor's doc says the arm is only ever reached for a hypervisor ARN, while TestHypervisorConfiguration reaches it from its Host member — a request that carries no hypervisor ARN at all

_Filed: 2026-12-06T18:49:49Z_
_Operation: TestHypervisorConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `7e8e16486cd9f7334370cd7ea51af0a4574fcb2b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::MissingResource` is the one place this service chooses how it refuses a resource it holds no record for, and each arm's doc states WHICH requests reach it. The `Hypervisor` arm's doc states exactly one route: a hypervisor ARN that resolves to no record ("this arm is reached for a hypervisor ARN the store has no record under").

`TestHypervisorConfiguration` reaches that very arm from a different member entirely. Its input carries no hypervisor ARN — the modelled `TestHypervisorConfigurationInput` has `GatewayArn`, `Host`, `Username`, `Password` and nothing else — and the handler refuses a `Host` this endpoint holds no hypervisor configuration for with `MissingResource::Hypervisor`. So one of the arm's five callers reaches it with no hypervisor ARN in the request, which the arm's doc says is not a route to it.

The code is the half this crate pins: `tests/all/hypervisor_configuration_test.rs` drives the host case over the wire and asserts 400 `ResourceNotFoundException` with `ErrorCode` `HypervisorNotFound`, and the suite's own doc states the rule as "refuses a host no record carries the way this service refuses a missing hypervisor". The handler's comment states it too ("whichever member named the hypervisor that is missing"). So the stale half is the arm's doc.

That this is an oversight rather than a deliberate narrowing is visible in the SIBLING arm: `MissingResource::Gateway`'s doc enumerates both of its routes AND carves out the case where a gateway ARN is one parameter of something the service was asked to judge (it then answers `invalid_request_parameters` instead) — precisely the distinction `TestHypervisorConfiguration` draws between its two members. The `Hypervisor` arm was left describing the ARN route alone. A maintainer who trusts it will conclude the host route cannot reach this arm (or will "fix" the handler to answer something else, breaking the pinned rows above); the sentence should name the host route the way the `Gateway` arm names its own.

## Evidence

The arm doc that states the single route — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:3494-3499`:
```
pub enum MissingResource {
    /// A `hypervisor/<id>` ARN with no hypervisor behind it.
    ///
    /// The store holds hypervisors ([`StoredHypervisor`]), so this arm is reached for a
    /// hypervisor ARN the store has no record under — never for one it does.
    Hypervisor,
```

The handler that reaches it from `Host`, with no hypervisor ARN anywhere in the request — `src/ops/test_hypervisor_configuration.rs:238-256`:
```
        // The hypervisor this test is to reach is named by its HOST and not by an ARN, so
        // it is resolved through the host lookup — a host may name several records, and any
        // one of them THIS REGION holds is a configuration this endpoint has for that host.
        // A host with none is a resource the action requires and this service does not have.
        if !store
            .hypervisors_for_host(&input.host)
            .iter()
            .any(|record| crate::state::arn_is_in_region(&record.arn, &region))
        {
            ...
            return Err(crate::state::MissingResource::Hypervisor.refusal(
                TestHypervisorConfigurationErrorModeled::ResourceNotFoundException,
            ));
        }
```
and the input really carries no hypervisor ARN — `smithy_query(query="shape",shape="TestHypervisorConfigurationInput")` lists `GatewayArn` (required), `Host` (required), `Username`, `Password` only, as the handler's own copy of the contract restates at `src/ops/test_hypervisor_configuration.rs:84-93`:
```
//! ## Input
//!
//! * `GatewayArn` (GatewayArn, len 50..180, pattern ...) **required** — ...
//! * `Host` (Host, len 3..128, pattern ^.+$) **required** — The server host of the
//!   hypervisor. ...
//! * `Password` (Password, len 1..100, pattern ^[ -~]+$) — The password for the hypervisor.
//! * `Username` (Username, ...) — The username for the hypervisor.
```

The same handler's module doc saying the host case IS this arm — `src/ops/test_hypervisor_configuration.rs:32-37`:
```
//! The two lookups are refused in two different ways, because they are two different
//! conditions: a `GatewayArn` naming no gateway makes the configuration under test an
//! invalid REQUEST (`ValidationException` with [`crate::state::INVALID_PARAMETER`],
//! composed by [`crate::state::invalid_request_parameters`]), while a `Host` no record of
//! this service names is the missing HYPERVISOR this service
//! refuses one way everywhere ([`crate::state::MissingResource::Hypervisor`]).
```

The sibling arm that DOES enumerate its routes and carve out the parameter case, showing the convention this one departs from — `src/state.rs:3508-3517`:
```
    /// A `gateway/<id>` ARN with no gateway behind it.
    ///
    /// Named directly by every operation that resolves a gateway in order to read, write or
    /// act on it; the tagging operations, which take any of this service's resources in one
    /// member, reach it through the kind their `ResourceARN` named
    /// ([`MintedResource::missing`]). An operation whose `GatewayArn` is one parameter of
    /// something it was asked to judge instead refuses the whole request
    /// ([`invalid_request_parameters`]), so it never reaches this arm — the reason is
    /// written out at [`INVALID_PARAMETER`].
    Gateway,
```

Test coverage pinning the code side (so the doc, not the handler, is what must change) — `tests/all/hypervisor_configuration_test.rs:405-408`:
```
/// RULE (its refusal half, for the HOST): a `Host` no record of this service carries is a
/// ... 400 with `ErrorCode` `HypervisorNotFound` — and nothing is written.
```
asserted over a table of host rows at `tests/all/hypervisor_configuration_test.rs:479-500` ("a host this service holds no configuration for must be refused with 400 ResourceNotFoundException / ErrorCode {HYPERVISOR_NOT_FOUND}"), with the suite's module doc at `:15` stating "refuses a host no record carries the way this service refuses a missing hypervisor".

## Steps to Reproduce

1. Open `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:3494-3499` and read the `MissingResource::Hypervisor` arm doc: the only route it names is "a hypervisor ARN the store has no record under".
2. Run `grep -rn "MissingResource::Hypervisor" services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/ops/` and note `test_hypervisor_configuration.rs` among the callers.
3. Open `src/ops/test_hypervisor_configuration.rs:238-256`: the arm is returned when `hypervisors_for_host(&input.host)` holds no record of this endpoint's region — the decision is made on the `Host` member.
4. Confirm the request carries no hypervisor ARN at all: `smithy_query(query="shape",shape="TestHypervisorConfigurationInput")` lists only `GatewayArn`, `Host`, `Username`, `Password` (restated at `src/ops/test_hypervisor_configuration.rs:84-93`). So no hypervisor ARN exists for the arm's stated route to apply to.
5. Read `src/ops/test_hypervisor_configuration.rs:32-37` and `tests/all/hypervisor_configuration_test.rs:15, 405-408, 479-500`: both state and pin that the host case is answered by `MissingResource::Hypervisor` at 400 with `ErrorCode` `HypervisorNotFound`.
6. Compare the sibling `MissingResource::Gateway` arm at `src/state.rs:3508-3517`, which enumerates every route to itself and explicitly carves out the "one parameter of something it was asked to judge" case — the convention the `Hypervisor` arm's one-route sentence departs from.
7. Conclude the arm doc is the stale half: it should name the host route (`TestHypervisorConfiguration`, resolved through `hypervisors_for_host`) beside the ARN route, so no maintainer concludes the host case cannot reach this arm.
