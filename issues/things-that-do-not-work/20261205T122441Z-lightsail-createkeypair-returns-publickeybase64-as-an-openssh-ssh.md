Issue-Source: trace-sweep-divergence
Issue-Trace: lightsail-catalog-and-operations-lifecycle
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lightsail-catalog-and-operations-lifecycle
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail|CreateKeyPair|2xx->2xx|$.publicKeyBase64
Issue-Commit: 0afab37b3305ac228de7541d98ec2d8d06084f33

# Lightsail CreateKeyPair returns publicKeyBase64 as an OpenSSH ssh-rsa line instead of a base64 key value

> _Note: this issue was identified against the code base at commit `0afab37b3305ac228de7541d98ec2d8d06084f33`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateKeyPair

## Description
Cause 1 of 1: CreateKeyPair's `publicKeyBase64` is serialized in the wrong encoding.

AWS: Smithy: `CreateKeyPair` (POST /ls/api/2016-11-28/CreateKeyPair, success 200) -> `CreateKeyPairResult`, member `publicKeyBase64` targets `com.amazonaws.lightsail#Base64`, documented as "A base64-encoded public key of the ssh-rsa type." The `Base64` shape is a plain string with no `@pattern`, so the model does not spell the rendering out beyond the member name and that sentence; for the exact rendering this is RECORDED BEHAVIOR ONLY. In the recording the step succeeds with HTTP 200 and the harness captured `$.publicKeyBase64` as a shape-asserted value (`<shaped-not-asserted>`) whose shape class is a single base64 token — base64 alphabet only, no embedded space and no algorithm label. The key bytes themselves are per-run material and are not a requirement; the ENCODING of the member is.

Emulator: for the same 200 response the emulator puts a whole OpenSSH public-key LINE in that member — an algorithm label, one space, then the base64 body, e.g. `ssh-rsa AAAAB3NzaC1yc2EAAAADAQAB...`. The replay reports `$.publicKeyBase64: value_mismatch (expected '<shaped-not-asserted>', got 'ssh-rsa AAAAB3NzaC1yc2E...')`: the value carries a text label and a space, so it does not satisfy the recorded base64 shape of that member. The emulator builds that value deliberately: `services/service-com-amazonaws-lightsail-lightsail-20161128/src/state/key_pairs.rs` `ssh_rsa_public_key()` composes `format!("{SSH_RSA_ALGORITHM} {body}")` and `MintedKeyPairMaterial::public_key` documents the prefix as intended, and `create_key_pair.rs` hands that string straight out as `public_key_base64`. The same material feeds `DownloadDefaultKeyPairResult$publicKeyBase64` and is read back by `imported_public_key_fingerprint()`, so the mis-encoding is consistent across the key-pair surface, but only CreateKeyPair is exercised by this fixture step.

Why: a client that treats the member as what its name and the model say it is — base64 — decodes it to get the key blob. Against the emulator the decode fails or yields garbage, because the value is a labelled OpenSSH line rather than base64. Conversely a client that stores the emulator's value verbatim and later compares or re-imports it against real AWS sees a different string for the same key. Any SDK-level or tooling round-trip (decode, re-encode, fingerprint from the decoded blob) that works against AWS breaks against the emulator on an otherwise successful 200.

Fix: the CreateKeyPair response serialization of `publicKeyBase64` — i.e. the key-material rendering this operation's handler reports, in the state module that mints it, not the handler's control flow. The member must carry the base64 of the key's `ssh-rsa` encoding alone, with no algorithm label and no separating space; the algorithm is already implied by the documented type. The import reader should keep accepting both renderings so a previously-reported value still imports, but the value REPORTED must be the bare base64 token. Note the open issue `20261022T050650Z-lightsail-createkeypair-stub.md` ("Implement lightsail CreateKeyPair: unimplemented scaffold stub") is stale and does NOT cover this: the operation is implemented now and answers 200, and that issue only covers the 501 scaffold refusal. No open issue carries this replay key (the divergence reports `owned_by: []`).

Traces: lightsail-catalog-and-operations-lifecycle#setup#1 (CreateKeyPair, expected 200 / actual 200, key `$.publicKeyBase64`).

## Evidence
Replay of fixture `lightsail-catalog-and-operations-lifecycle`, step `setup#1` (operation CreateKeyPair, service lightsail), verdict `mismatch`, expected_status 200, actual_status 200, divergence_key `service=lightsail|CreateKeyPair|status=200->200|keys=$.publicKeyBase64`, affected_count 1, stub_path empty, owned_by empty.

Expected (from the recording): `$.publicKeyBase64` = a shape-asserted base64 token (`<shaped-not-asserted>`), base64 alphabet only, no label and no whitespace.

Actual (emulator): `$.publicKeyBase64` = `ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQCiDGWrl3GMLIeyhfQAHW748dS0KTOe+uxdn3DBUpp09geHcQO8j5mhJaWKvI5upvqL1AlSNjHumVihMtijET61ezm1akJXUF+dMJDZwfRjMKxmoAUyFjdQsvt0iVNiRr+gUorcZw5m6yNT7DFVSjlwjpidKgF1hLbfzGDEu5ZcnkossDrt/qCHlgFtK0V+s2RJk7GZX6KTvcoxG8GKoyB2jlLCzKT4hMQahfXHycFBxRWylNLpRxYr7DeIbP9G+bRClUbK4FAvl2/LUxkGuekTbVUGjJFfugsE9PhijMCdl2Hq+qjV6lqeIVDZy1BnTy54iLF9cweKjQvqJyd/lPZF` — the fixed divergence is the `ssh-rsa ` label and separating space the emulator prepends; the base64 body itself is per-run key material and is not part of the requirement.

Source of the emulator value: `services/service-com-amazonaws-lightsail-lightsail-20161128/src/state/key_pairs.rs` — `ssh_rsa_public_key()` returns `format!("{SSH_RSA_ALGORITHM} {body}")` (SSH_RSA_ALGORITHM = "ssh-rsa"); `services/service-com-amazonaws-lightsail-lightsail-20161128/src/ops/create_key_pair.rs` assigns it to `public_key_base64` unchanged.

Model: `smithy_query(query="doc", shape="CreateKeyPairResult", member="publicKeyBase64")` -> "A base64-encoded public key of the ssh-rsa type."; `smithy_query(query="shape", shape="Base64")` -> plain string, no pattern.

## Steps to Reproduce
1. Boot the emulator built from this checkout (lightsail is serving: /__admin/health 200 and the data listener accepts).
2. Replay fixture `lightsail-catalog-and-operations-lifecycle`, step `setup#1`: POST /ls/api/2016-11-28/CreateKeyPair with a fresh `keyPairName` matching ^\w[\w\-]*\w$.
3. Observe HTTP 200 and read `$.publicKeyBase64` in the response body.
4. The value begins with `ssh-rsa ` (algorithm label plus a space) instead of being a bare base64 token; base64-decoding the member fails. Expected: the base64 of the key's ssh-rsa encoding alone.
