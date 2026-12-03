Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 49e4340013e34612b95ec993d779eeeec2b22ce6

# override_refusal claims this service models no error restating an authentication failure, while the crate's own gate answers that exact failure with the modelled AuthException

_Filed: 2026-12-03T15:57:09Z_
_Operation: SendSerialConsoleSSHPublicKey | Class: error-response_

> _Note: this issue was identified against the code base at commit `49e4340013e34612b95ec993d779eeeec2b22ce6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`service.rs::override_refusal` rewords only `Refusal::Invalid` and lets every other framework-level refusal fall through to the framework's own code and wording, justified by an inline comment asserting that "Authentication is the framework's own refusal, and this service models no error that restates it". That assertion is false inside this same crate: `state/authorization.rs` states that the model declares an error "for exactly that case" — `AuthException` — and both handlers return it (through the identical `refused()` helper) whenever the identity store does not hold the request's credential as valid.

The result is that one logical failure ("your AWS credentials are not valid") is answered with two different, client-visible error codes depending on which layer caught it: a credential the framework refuses before any handler runs gets the framework's generic code, while a credential that reaches the handler and is then found invalid (an expired STS session, an IAM key the store holds as not usable) gets the modelled `AuthException`. That is precisely the outcome the sibling branch in the same `match` exists to prevent — its comment says the rewording is there "so WHICH layer caught the violation cannot change the code a client branches on" — so the two arms of one `match` apply opposite rules to the two refusal classes this service models an error for.

Both operations are affected identically: `SendSSHPublicKey` and `SendSerialConsoleSSHPublicKey` each own a copy of `refused()` that maps `Refusal::InvalidCredential` to `AuthException`. It is filed against `SendSerialConsoleSSHPublicKey` because the open `SendSSHPublicKey`/error-response slot already holds an unrelated finding; the defect is in the shared `service.rs` seam and the fix covers both. The fix is the `override_refusal` arm (word an authentication refusal as the modelled `AuthException` the crate already constructs for it, or correct the comment's factual claim about what the model declares); no handler response on the success or policy-refusal paths changes, and no existing test asserts the framework's authentication wording — the integration harness switches request authentication off entirely.

## Evidence

The false claim and the fall-through it justifies — `src/service.rs:116-118`:
```
            // Authentication is the framework's own refusal, and this service models no
            // error that restates it: keep the framework's wording and its 403.
            _ => None,
```

The same crate, refuting it — `src/state/authorization.rs:65-71`:
```
//! A request whose credential the identity store does not hold as VALID is a different
//! failure, and gets a different answer: it speaks for no principal, so there is nothing to
//! read policies for and no policy is consulted, and the model declares an error for exactly
//! that case — `AuthException`, "Either your AWS credentials are not valid or you do not have
//! access to the EC2 instance" (`smithy_query(query="shape",shape="AuthException")`). It is
//! answered with that modelled shape, carrying the sentence the model documents for it, and
//! never with the policy refusal, whose message would blame a document that was never read.
```

The handler path that does answer with it — `src/ops/send_serial_console_ssh_public_key.rs:218-223`:
```
        crate::state::authorization::Refusal::InvalidCredential(message) => {
            SendSerialConsoleSSHPublicKeyErrorModeled::AuthException(AuthException {
                message: Some(message),
            })
            .into()
        }
```
(the identical copy for the other operation is `src/ops/send_ssh_public_key.rs:204-209`).

The rule the sibling arm of the same `match` states, which the `_ => None` arm breaks — `src/service.rs:103-110`:
```
            // EC2 Instance Connect states a request whose values break the model's own
            // rules as its modelled `InvalidArgsException` ("One of the parameters is not
            // valid.", HTTP 400) — the same error its handlers raise for a constraint they
            // enforce themselves — so WHICH layer caught the violation cannot change the
            // code a client branches on.
```

The model does declare the shape, so the comment's premise is checkable: `smithy_query(query="doc",shape="AuthException")` → "Either your AWS credentials are not valid or you do not have access to the EC2 instance.", and it is a declared error of both operations (`OPERATIONS.md:31` and `:37`: "`AuthException (HTTP 403)`").

Test coverage: no test pins the framework's authentication wording — the integration harness disables that path, `tests/all/instance_connect_key_push.rs:78`: `router.set_request_authentication(false);` (with the stated reason at `:37-38`, "The harness switches request authentication off, so the signature itself is never verified"). The handler-side `AuthException` answer IS pinned, by `tests/all/credential_validity_auth_exception.rs`, which must stay green.

## Steps to Reproduce

1. Read `services/service-com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice/src/service.rs:116-118`: every refusal that is not `Refusal::Invalid` is returned as `None`, i.e. kept in the framework's own wording and code, on the stated ground that "this service models no error that restates it".
2. Read `src/state/authorization.rs:65-71` in the same crate: it says the model declares an error "for exactly that case" — `AuthException` — and that an invalid credential "is answered with that modelled shape".
3. Read `src/ops/send_serial_console_ssh_public_key.rs:218-223` (and `src/ops/send_ssh_public_key.rs:204-209`): the handlers do answer `Refusal::InvalidCredential` with `AuthException`, so the comment's premise is false.
4. Mount the service in a router with request authentication ON (the harness at `tests/all/instance_connect_key_push.rs:78` turns it off) and send `POST /` with `X-Amz-Target: AWSEC2InstanceConnectService.SendSerialConsoleSSHPublicKey` and a credential the framework cannot verify: the answer carries the framework's generic error code, not `AuthException`.
5. Send the same operation with a credential that passes the framework but which the identity store does not hold as valid (an expired STS session): the answer carries `__type: AuthException`. One failure class, two client-visible codes — the outcome `src/service.rs:103-110` says the rewording seam exists to prevent.
