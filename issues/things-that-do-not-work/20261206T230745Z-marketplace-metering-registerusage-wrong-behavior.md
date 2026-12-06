Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9db89d896ab3eb5d04ba28b92bbcc166a939db47

# RegisterUsage throws PlatformNotSupportedException on a subsequent call for an already-stored registration

_Filed: 2026-12-06T23:07:45Z_
_Operation: RegisterUsage | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9db89d896ab3eb5d04ba28b92bbcc166a939db47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model puts `CustomerNotSubscribedException` and `PlatformNotSupportedException` in ONE clause: both are thrown only on the INITIAL call for a registration, because the container is only required to guard against unauthorized use at startup. The handler implements that rule for one of the pair and not the other.

The entitlement half is implemented exactly as the model states: when `state.registrations` already holds the (ProductCode, PublicKeyVersion, Nonce) key, the handler replays the stored registration and performs NO fresh entitlement check (`// A subsequent call for the same registration: the stored signature, and no fresh entitlement check`), so a later call never answers `CustomerNotEntitledException`.

The platform half is judged unconditionally, at the very top of `handle`, before the stored registration is ever looked up. So the second and every later call for a registration this store already holds is answered `PlatformNotSupportedException` — the exception the model says is thrown only on the initial call — instead of replaying the stored signature. The state that decides "initial vs subsequent" already exists and is already consulted a few lines below for the sibling exception; only the platform branch ignores it.

This matters because the registration key carries the `Nonce`, which is precisely how this crate models "the same running software instance": a software instance that registered successfully, and whose later call presents a credential this emulator does not read as a platform role, is refused the signature it is entitled to replay.

## Evidence

The model states the rule for BOTH exceptions, as one clause:

- `smithy_query(query="doc", shape="com.amazonaws.marketplacemetering#RegisterUsage")`: "Your container image that integrates with `RegisterUsage` is only required to guard against unauthorized use at container startup, as such a `CustomerNotSubscribedException` or `PlatformNotSupportedException` will only be thrown on the initial call to `RegisterUsage`. Subsequent calls from the same Amazon ECS task instance (e.g. task-id) or Amazon EKS pod will not throw a `CustomerNotSubscribedException`, even if the customer unsubscribes while the Amazon ECS task or Amazon EKS pod is still running."

The handler judges the platform gate unconditionally, before any state is read:

- `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/ops/register_usage.rs:204-221`:
  "// WHERE the caller is metering from, before anything the request carries is read: `PlatformNotSupportedException` is this operation's modelled refusal for a platform the service does not meter from"
  `if !crate::service::caller_platform::signed_by_a_platform_role(ctx) {` → `return Err(RegisterUsageErrorModeled::PlatformNotSupportedException(...))`

The SAME handler applies the "initial call only" rule to the paired exception, using the stored registration it never consults for the gate:

- `.../src/ops/register_usage.rs:272-288`:
  `let stored = state.registrations.get(&key).cloned();`
  `let registration = match stored {`
  `    // A subsequent call for the same registration: the stored signature, and no`
  `    // fresh entitlement check.`
  `    Some(existing) => existing,`
  `    None => { if !entitled { return Err(... CustomerNotEntitledException ...)` 

And the state module states that this store is what makes a later call stable:

- `.../src/state.rs:20-21`: "`registrations` makes `RegisterUsage` stable: the signature is minted once per (product, public-key version, nonce) and read back on every later call."

Test coverage: nothing pins the subsequent-call case. The only platform-gate rows for this operation are first calls against a freshly seeded engine with no stored registration — `tests/all/metering_loop.rs:2591-2616` ("RegisterUsage from a caller presenting no platform credential", "RegisterUsage for a product nobody published, from the same caller", "RegisterUsage naming no product at all: the platform decides first"), all run before the suite's only successful RegisterUsage row at `:2624-2627`. A key with no stored registration still has to take the gate, so those rows describe the initial call only.

## Steps to Reproduce

1. Seed the engine as `tests/all/metering_loop.rs::seeded` does (a published PRODUCT with `public_key_versions[1]` and the caller account in `entitled_customers`).
2. POST `/` with `X-Amz-Target: AWSMPMeteringService.RegisterUsage`, body `{"ProductCode": "<PRODUCT>", "PublicKeyVersion": 1, "Nonce": "task/4b9f1e2d"}`, presenting the platform security token (`x-amz-security-token`). Observe HTTP 200 and a `Signature`; `state.registrations` now holds the key (`<PRODUCT>`, 1, "task/4b9f1e2d").
3. Repeat the identical request WITHOUT the security token (as `call_presenting(..., None)` does at `tests/all/metering_loop.rs:2648`).
4. Observe HTTP 400 `PlatformNotSupportedException` — an exception the model says "will only be thrown on the initial call to RegisterUsage" — instead of the stored signature being replayed.
5. Compare the sibling exception: after `state.products` is edited to drop the caller from `entitled_customers`, the same second call presenting the token replays the stored signature and does NOT answer `CustomerNotEntitledException` (`src/ops/register_usage.rs:273-276`), so the two halves of one modelled clause behave oppositely.
