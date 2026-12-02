Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors
Issue-Step: teardown#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|DeletePublicKey|2xx->4xx|status
Issue-Commit: 8e45a83099244f89486c9022853d7ce0ebe864f3

# CloudFront REOPENS: DeletePublicKey refuses a current-ETag delete with 412 PreconditionFailed

> _Note: this issue was identified against the code base at commit `8e45a83099244f89486c9022853d7ce0ebe864f3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeletePublicKey

## Description
One net-new wire divergence on CloudFront's public-key resource. This REOPENS 20261118T213617Z-cloudfront-public-key-lifecycle-refuses-creates-and-deletes.md, which is in the RESOLVED folder and therefore covers nothing: the replay no longer reports any owning open issue for this step, and the delete is still refused. The sibling open issue 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md carries the same 412 fault for DeleteFieldLevelEncryptionProfile (#teardown#7 of the SAME fixture) and explicitly excludes this DeletePublicKey step, so it does not cover it either; 20261201T143349Z-cloudfront-create-response-location-uris-listed-tenant-etags.md covers only the GetPublicKey not-found refusal sentence, not the delete path.

Cause 1 of 1: DeletePublicKey answers 412 PreconditionFailed for a delete whose If-Match is the public key's current ETag, so the key is never removed.
AWS: Smithy: DeletePublicKey http DELETE /2020-05-31/public-key/{Id}, success code 204 with an empty body; input member Id is an @required @httpLabel and IfMatch is bound to the If-Match header; modeled errors are AccessDenied (403), InvalidIfMatchVersion (400, "The If-Match version is missing or not valid"), NoSuchPublicKey (404), PreconditionFailed (412, documented "The precondition in one or more of the request fields evaluated to false") and PublicKeyInUse (409, "The specified public key is in use"). PreconditionFailed is therefore reachable ONLY when the supplied If-Match differs from the public key's current version; when a caller supplies the ETag the service itself just issued for that key, and the key is referenced by nothing, AWS deletes it and answers 204 with no body. The recording shows exactly that: a public key created and read in the same fixture is deleted with its freshly-issued ETag and receives 204.
Emulator: the same DELETE is answered 412 PreconditionFailed, and the public key survives. The requirement being violated is the status and the error class, not any message text: the recorded success has no body, and the emulator's 412 is an error class AWS does not select for a matching If-Match. Where a 412 IS correct (a genuinely stale If-Match), the PreconditionFailed message is wholly fixed text, "The precondition in one or more of the request fields evaluated to false", with no request- or state-derived variable parts; InvalidIfMatchVersion's "The If-Match version is missing or not valid" is likewise fixed text, and neither may stand in for a successful 204.
Why: a public key can never be torn down. The caller holds the only version identifier the service ever handed out, is told its precondition failed, and re-reading the key yields no value the emulator will accept, so there is no recovery path. Public keys (and the key groups and field-level-encryption profiles that reference them) accumulate for the lifetime of the emulator, every scripted create/use/delete lifecycle fails at teardown, and a client's retry logic misreads an unconditional refusal as a concurrent-modification conflict and loops. Because DeleteFieldLevelEncryptionProfile in the same teardown fails identically, the whole FLE/public-key teardown sequence is unrunnable.
Hypothesis: the emulator does not keep a stored per-resource version for public keys and instead recomputes the ETag from mutable response content (or compares the request's If-Match against a different resource's version), so the value a client has just read is already stale by the time it is sent back.
Fix: the public-key state record and the If-Match comparison in DeletePublicKey's handler — the ETag must be a stored version identifier that changes only on a write to that key, and an If-Match equal to it must produce 204 with an empty body; 412 PreconditionFailed must be reserved for a genuine mismatch, 400 InvalidIfMatchVersion for a missing/malformed If-Match, 404 NoSuchPublicKey for an absent id and 409 PublicKeyInUse for a referenced key.
Traces: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#teardown#8.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, 1442 steps total, 1368 passed, 74 mismatched, 60 diverged steps, 31 divergence clusters (all cloudfront), score 94.9%. 30 of the 31 clusters are already owned by open issues or blocked by a filed stub; this is the only cluster the replay reports with no owner.

Cause 1 — fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors, step teardown#8, operation DeletePublicKey:
  expected status 204 (empty body, recorded against AWS)
  actual   status 412 PreconditionFailed
  divergence detail: "status: expected 204, got 412"
  divergence_key: service=cloudfront|DeletePublicKey|status=204->412|keys=status
  affected_count: 1 (cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#teardown#8)
  owned_by: [] — no open issue carries this replay key.

The If-Match the step sends is the ETag the emulator itself issued for that public key earlier in the same fixture, so no modeled precondition is violated and PreconditionFailed is not a status AWS can select here. Smithy (com.amazonaws.cloudfront#Cloudfront2020_05_31) pins the success contract: DeletePublicKey http {method: DELETE, uri: /2020-05-31/public-key/{Id}, code: 204}, output Unit; PreconditionFailed httpError 412 documented "The precondition in one or more of the request fields evaluated to false".

Prior-art note: issue 20261118T213617Z-cloudfront-public-key-lifecycle-refuses-creates-and-deletes.md is marked FIXED yet this step still diverges, so the defect is a regression or an incomplete fix, not a duplicate filing.

## Steps to Reproduce
1. git clone the project repo and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus) and look for the cluster keyed service=cloudfront|DeletePublicKey|status=204->412|keys=status.
3. Replay fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors up to teardown#8.
4. By hand: CreatePublicKey a key, then GET /2020-05-31/public-key/{Id} and capture the ETag response header.
5. Send DELETE /2020-05-31/public-key/{Id} with If-Match set to exactly that captured ETag.
6. Expected (AWS): HTTP 204 with an empty body, and a subsequent GetPublicKey answers 404 NoSuchPublicKey. Observed: HTTP 412 with a PreconditionFailed ErrorResponse and the key still present.
7. Also confirm the negative paths still hold after the fix: a wrong/stale If-Match must still give 412 PreconditionFailed ("The precondition in one or more of the request fields evaluated to false"), a missing or malformed If-Match 400 InvalidIfMatchVersion, an unknown id 404 NoSuchPublicKey, and a key referenced by a key group or FLE profile 409 PublicKeyInUse.
8. The cluster must disappear from the replay before closing.
