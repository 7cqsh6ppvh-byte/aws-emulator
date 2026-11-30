Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connecthealth.delete-domain-not-found
Issue-Shape-Id: com.amazonaws.connecthealth#ConnectHealth
Issue-Key: connecthealth.delete-domain-not-found|run#4|AssertionError|assert code == "AuthorizerConfigurationException", f"expected AuthorizerConfigurationException, got {code!r}"
Issue-Commit: 01fac2ba01941daa85c43971fdd2de46d0ed7fc6

# connecthealth DeleteDomain: a never-allocated domainId is refused the modelled 404 ResourceNotFoundException instead of AuthorizerConfigurationException with a null message

> _Note: this issue was identified against the code base at commit `01fac2ba01941daa85c43971fdd2de46d0ed7fc6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteDomain

## Description
REOPENS 20261125T034254Z-connecthealth-deletedomain-regressed-a-never-allocated-domainid-is.md: its fix left the call refused.

One net-new behavioral cause in connecthealth DeleteDomain.

Cause 1 of 1: DeleteDomain addressed at a well-formed domainId that was NEVER allocated to any account by this service is refused with the modelled ResourceNotFoundException (HTTP 404, message "Domain not found: <domainId>"), where the recorded service answers the unmodelled authorization-layer refusal AuthorizerConfigurationException carrying NO error detail member (a null Message). Failing check: connecthealth.delete-domain-not-found.

AWS: recorded behavior only for the refusal CODE. Smithy (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json) models DeleteDomain as DELETE /domain/{domainId}, success 200 (codeDefaulted), @idempotent; input member domainId -> DomainId (@required, @httpLabel, @length 20..25, pattern ^(hai-|dom-)[a-z0-9]+$); output domainId/arn/status all @required; errors: exactly [ResourceNotFoundException (errorKind client, httpError 404)], shape { message: String }, documented "This error is thrown when the requested resource is not found." AuthorizerConfigurationException is declared on NO shape of this service's model and is in no common-error set for it, so the model says nothing about it — the requirement here comes from the recording the behavioral check encodes: for a domainId that satisfies the modelled constraints but was never allocated to ANY account, the service refuses BEFORE resource resolution with error code "AuthorizerConfigurationException" and an error detail whose message member is absent/null (the check asserts `message is None`), i.e. no sentence at all. The prior filings for this same request class record that refusal at HTTP 403. Hypothesis: the real service resolves the account that owns the id space first, and an id belonging to no account cannot be authorized, so the authorizer rejects the call before the resource lookup that would produce a 404.

Emulator: the same request is refused with error code ResourceNotFoundException and message "Domain not found: <domainId>" (replay: `AssertionError: expected AuthorizerConfigurationException, got 'ResourceNotFoundException'`). The handler's not-found arm is now unconditional: services/service-com-amazonaws-connecthealth-connecthealth/src/ops/delete_domain.rs, the `let Some(domain) = store.held_domain_mut(&region, &input.domain_id) else { ... }` branch, returns DeleteDomainErrorModeled::ResourceNotFoundException with message = crate::service::error_detail::domain_not_found_message(&input.domain_id) for EVERY id the Region does not currently hold, with no remaining distinction for an id this service never minted. The allocation ledger (src/state.rs allocated_domain_ids / has_allocated_domain) that previously split the never-allocated id space onto the AuthorizerConfigurationException arm is no longer consulted by this handler.

Why: a client cannot distinguish "this id belongs to nobody / my principal cannot be authorized for it" from "a domain I own is already gone". Teardown and delete-if-exists code keys on ResourceNotFoundException to conclude the resource was once its own and is now deleted; against this emulator a completely foreign or fabricated domainId produces that same conclusion, so probing code treats never-owned ids as successfully-deleted resources and cross-account/authorization faults become invisible. A client reading the error detail also gets a sentence where AWS sends no message member, so parsers that branch on the presence of `message` take the wrong path.

OSCILLATION WARNING — reconcile, do not simply flip. Open issue 20261125T195918Z-connecthealth-deletedomain-an-absent-domainid-is-refused-403.md requires the MODELLED 404 ResourceNotFoundException with message "Domain not found: <domainId>" for the wire fixture connecthealth-domain-lifecycle#task#5, and the current unconditional 404 arm is what that issue's direction installed. That issue does not carry this check's replay key, so it does not cover this failure, and this issue does not cover its fixture step. The two request classes are NOT the same: this check establishes an id never allocated to any account, while that fixture step deletes an id inside its own lifecycle. The fix must make BOTH pass in the SAME build — narrow the refusal arms to the condition each corpus actually establishes (e.g. re-derive or seed the allocation ledger so a fixture-owned id reaches the modelled 404 while an id no account ever held reaches AuthorizerConfigurationException) rather than widening either arm to every unresolvable id. A build where only one corpus passes is the oscillation, not a fix.

Fix: the id-resolution path of the DeleteDomain handler (services/service-com-amazonaws-connecthealth-connecthealth/src/ops/delete_domain.rs) and the allocation ledger in src/state.rs it must consult, plus the unmodelled-error channel in crate::scaffolded used to emit a code the model does not declare. The positive control must stay green: DeleteDomain on a domain that DOES exist still answers 200 with domainId/arn/status in (DELETING, DELETED), and a subsequent GetDomain of that purged id answers ResourceNotFoundException with message "Domain not found: " + the requested domainId — fixed text "Domain not found: " plus the domainId value from the request's URI label.

Traces: behavioral check connecthealth.delete-domain-not-found (group error-semantics, axis:rejection, plane:control).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 25/35 passed (71.4%), mismatched 4, errored 6, skipped 0, unloadable 0, bootstrap_signal false. Per-service: connecthealth 25/33 (76%), 8 failed; cloudformation__connecthealth 0/2, 2 failed. Every other failing check is marked OWNED by an already-open issue (20261109T181259Z-cloudformation-connecthealth-aws-healthagent-domain-is-not-a.md, 20261127T230030Z-connecthealth-3-net-new-causes-the-scribe-streaming.md, 20261127T230030Z-connecthealth-a-deleted-domain-s-patient-insights-calls.md) and is excluded. The cluster below is the one surviving failure.

Check connecthealth.delete-domain-not-found, service connecthealth, operation DeleteDomain, verdict mismatch:

  File "check_connecthealth_delete_domain_not_found.py", line 47, in run
    assert code == "AuthorizerConfigurationException", f"expected AuthorizerConfigurationException, got {code!r}"
  AssertionError: expected AuthorizerConfigurationException, got 'ResourceNotFoundException'

What the check establishes and asserts (verbatim from the replayed source):
  fake_domain_id = "dom-" + "2" * 20   # matches ^(hai-|dom-)[a-z0-9]+$, 20-25 chars, never allocated
  code, message = _client_error(lambda: ch.delete_domain(domainId=fake_domain_id))
  assert code == "AuthorizerConfigurationException"
  assert message is None, f"expected AuthorizerConfigurationException with a null message, got {message!r}"
The check's own docstring states the requirement: "DeleteDomain on a domainId never allocated to any account returns AuthorizerConfigurationException with an empty Message, not the modelled ResourceNotFoundException, while DeleteDomain on a real Domain succeeds."

Requirement vs per-run values: the error CODE ("AuthorizerConfigurationException") and the ABSENCE of an error detail message are the requirements for the never-allocated id class; prior filings for this same class record the status as HTTP 403. The literal id "dom-22222222222222222222" is that run's fabricated input filling the template (any id matching @length 20..25 / pattern ^(hai-|dom-)[a-z0-9]+$ that no account holds), not part of the contract. On the positive-control path the requirement is 200 with status in (DELETING, DELETED) and then ResourceNotFoundException whose message is the fixed text "Domain not found: " plus the domainId from the request — the generated sim2real domain id in any one run is a per-run value.

Model citations (smithy_query, model_path services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json):
  - operation DeleteDomain -> http {method DELETE, uri /domain/{domainId}, code 200, codeDefaulted}, idempotent true; input domainId -> DomainId @required @httpLabel @length(20,25) pattern ^(hai-|dom-)[a-z0-9]+$; output domainId/arn/status @required; errors [{shape ResourceNotFoundException, errorKind client, httpError 404}].
  - operation GetDomain -> http {method GET, uri /domain/{domainId}, code 200}, readonly; errors [{shape ResourceNotFoundException, errorKind client, httpError 404}].
  - AuthorizerConfigurationException resolves to no shape in this model, so the code is recorded behavior only.

Code in this checkout: services/service-com-amazonaws-connecthealth-connecthealth/src/ops/delete_domain.rs lines 213-235 — the `else` arm of `store.held_domain_mut(&region, &input.domain_id)` returns DeleteDomainErrorModeled::ResourceNotFoundException { message: Some(domain_not_found_message(&input.domain_id)) } unconditionally, and the module doc (lines 6-11) states that "one this service never allocated" is deliberately folded into the modelled 404. No call to has_allocated_domain remains in the handler.

Bootstrap gate: get_bootstrap_status() lists service-com-amazonaws-connecthealth-connecthealth as bootstrapped (pending contains only cloudextensions, credentialbroker and credentialbrokercontrol), so this fidelity finding is filed rather than deferred.

## Steps to Reproduce
Boot the emulator from this checkout and point a connecthealth (health-agent, sigv4Name health-agent) client at its data listener.

1. Call DeleteDomain with a domainId that satisfies the modelled constraints (@length 20..25, pattern ^(hai-|dom-)[a-z0-9]+$) but was never allocated to any account by this service — e.g. DELETE /domain/dom-22222222222222222222.
   Expect: the authorization-layer refusal, error code "AuthorizerConfigurationException" (recorded at HTTP 403), with NO error detail message member (the SDK surfaces Message as absent/null).
   Observe: error code "ResourceNotFoundException" with message "Domain not found: dom-22222222222222222222".

2. Positive control (must keep passing): CreateDomain(name=<unique>), then DeleteDomain on the returned domainId -> HTTP 200 echoing domainId, arn and status in (DELETING, DELETED).

3. Independent read-back control (must keep passing): poll GetDomain on that domainId until it is refused; expect ResourceNotFoundException with message "Domain not found: " + that domainId.

4. Replay behavioral check connecthealth.delete-domain-not-found — it must pass.

5. Regression guard against the known oscillation: in the SAME build, also replay wire fixture connecthealth-domain-lifecycle step task#5 (the subject of open issue 20261125T195918Z-connecthealth-deletedomain-an-absent-domainid-is-refused-403.md), which requires HTTP 404 ResourceNotFoundException with message "Domain not found: <domainId>" for ITS id. Both must pass together; a build where only one passes has re-flipped the two arms rather than separated them.
