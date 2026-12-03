Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: b76b67546a3d116baa1889472957226e301e7bed

# state.rs says GATEWAY_NOT_FOUND/MissingResource::Gateway answers "every operation that resolves a gateway", while TestHypervisorConfiguration resolves one and answers ValidationException/InvalidParameter

_Filed: 2026-12-03T18:58:15Z_
_Operation: TestHypervisorConfiguration | Class: error-response_

> _Note: this issue was identified against the code base at commit `b76b67546a3d116baa1889472957226e301e7bed`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states, twice and as a service-wide rule, that a gateway ARN which names no gateway is answered by `ResourceNotFoundException` carrying `GatewayNotFound` for EVERY operation of this service that resolves such an ARN, and that `MissingResource::Gateway` is "named directly by every operation that resolves a gateway".

`TestHypervisorConfiguration` is a counter-example inside the same crate: it resolves the gateway out of the store (`store.gateway(&input.gateway_arn).is_none()`) and answers the common `ValidationException` with `ErrorCode` `InvalidParameter` instead — it never reaches `MissingResource::Gateway`. The code half is deliberate and PINNED by two suites, and a third doc in the very same file (the `INVALID_PARAMETER` doc) endorses it, so the two universal sentences are the stale half.

The consequence is concrete for a maintainer: a reader who trusts the `GATEWAY_NOT_FOUND` / `MissingResource::Gateway` docs would route this handler's missing-gateway branch through `MissingResource::Gateway.refusal(...)` — which is exactly what every other gateway operation does — and that flips the pinned rows in `tests/all/refusals_name_the_condition.rs` and `tests/all/hypervisor_configuration_test.rs` from `ValidationException`/`InvalidParameter` to `ResourceNotFoundException`/`GatewayNotFound`. One of the two contradictory rules should stop being written down as the service-wide one: the "every operation" claims need to exclude the operation whose whole request is the configuration under test, the way the `INVALID_PARAMETER` doc already describes it.

## Evidence

The universal claim, first copy — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:280-287`:
```
/// `ErrorCode` for a well-formed gateway ARN that names no gateway, and the sentence that
/// states it. See [`MissingResource::Gateway`].
///
/// Read like [`HYPERVISOR_NOT_FOUND`]: it is `ResourceNotFoundException$ErrorCode` — "a
/// description of which resource wasn't found" — for every operation of this service that
/// resolves an ARN, the one whose model declares that shape nowhere included, so one
/// condition is named one way and answered in one shape.
pub const GATEWAY_NOT_FOUND: &str = "GatewayNotFound";
```

Second copy — `src/state.rs:3469-3474`:
```
    /// A `gateway/<id>` ARN with no gateway behind it.
    ///
    /// Named directly by every operation that resolves a gateway; the tagging operations,
    /// which take any of this service's resources in one member, reach it through the kind
    /// their `ResourceARN` named ([`MintedResource::missing`]).
    Gateway,
```

The handler that resolves a gateway and does NOT name it — `src/ops/test_hypervisor_configuration.rs:230-238`:
```
        if store.gateway(&input.gateway_arn).is_none() {
            return Err(TestHypervisorConfigurationErrorModeled::ValidationException(
                ValidationException {
                    error_code: Some(crate::state::INVALID_PARAMETER.to_string()),
                    message: Some(crate::state::INVALID_PARAMETER_MESSAGE.to_string()),
                },
            )
            .into());
        }
```

The third doc, in the same file, endorsing that break — `src/state.rs:311-319`:
```
/// `TestHypervisorConfiguration` "tests your hypervisor configuration to validate that
/// backup gateway can connect with the hypervisor and its resources"
/// (`smithy_query(query="operation",operation="TestHypervisorConfiguration")`): the whole
/// request is the configuration under test, so a `GatewayArn` that names no gateway makes
/// the REQUEST invalid rather than naming a resource the caller asked to read — AWS
/// answers it with the common `ValidationException` and this code rather than resolving the
/// ARN.
pub const INVALID_PARAMETER: &str = "InvalidParameter";
```

Test coverage pinning the CODE half (so the docs are the stale side) — `tests/all/refusals_name_the_condition.rs:199-216`:
```
        (
            "a connection test whose gateway names nothing".to_string(),
            "TestHypervisorConfiguration",
            json!({ "GatewayArn": never_created_arn(), "Host": HOST }),
            invalid(INVALID_PARAMETER, INVALID_PARAMETER_MESSAGE),
        ),
```
and the same answer asserted in `tests/all/hypervisor_configuration_test.rs:362`:
```
            (INVALID_PARAMETER, INVALID_PARAMETER_MESSAGE)
```
whose module doc states the rule — `tests/all/hypervisor_configuration_test.rs:13`:
```
//! store does not hold as an invalid REQUEST (`ValidationException` / `InvalidParameter`),
```
Note also that the other gateway operations really do go through the one helper, e.g. `src/ops/get_gateway.rs:179-181` and `src/ops/delete_gateway.rs:178-180` both call `crate::state::MissingResource::Gateway.refusal(...)`, which is what makes the "every operation" wording read as exhaustive.

## Steps to Reproduce

1. Read `src/state.rs:280-287`: `GATEWAY_NOT_FOUND` is documented as the `ResourceNotFoundException$ErrorCode` "for every operation of this service that resolves an ARN".
2. Read `src/state.rs:3469-3474`: `MissingResource::Gateway` is documented as "Named directly by every operation that resolves a gateway".
3. Read `src/ops/test_hypervisor_configuration.rs:230-238`: this operation resolves a gateway out of the store and answers `ValidationException` with `INVALID_PARAMETER`, never `MissingResource::Gateway`.
4. Read `src/state.rs:311-319`: the `INVALID_PARAMETER` doc in the same file states the opposite rule for this very operation, so the file contradicts itself.
5. Confirm the code half is pinned: `tests/all/refusals_name_the_condition.rs:199-216` drives `TestHypervisorConfiguration` with a never-created `GatewayArn` and asserts `invalid(INVALID_PARAMETER, INVALID_PARAMETER_MESSAGE)`; `tests/all/hypervisor_configuration_test.rs:362` asserts the same pair.
6. Conclude that routing this handler's missing-gateway branch through `MissingResource::Gateway.refusal(...)` — the ordering the two "every operation" sentences describe — would change those pinned answers, so the two universal sentences must be narrowed to exclude this operation.
