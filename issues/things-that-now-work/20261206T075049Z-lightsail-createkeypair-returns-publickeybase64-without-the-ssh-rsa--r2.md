Issue-Source: trace-sweep-divergence
Issue-Trace: lightsail-catalog-and-operations-lifecycle
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lightsail-catalog-and-operations-lifecycle
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail|CreateKeyPair|2xx->2xx|$.publicKeyBase64
Issue-Commit: c55b196fc43ccde0f702a0072063ea340b23ba5a

# Lightsail CreateKeyPair returns publicKeyBase64 without the ssh-rsa key-type prefix

> _Note: this issue was identified against the code base at commit `c55b196fc43ccde0f702a0072063ea340b23ba5a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateKeyPair

## Description
This issue has 1 cause.

Cause 1 of 1: CreateKeyPair's `publicKeyBase64` is not in the encoding AWS reports for that member.
  AWS: 200 with `publicKeyBase64` holding, per the model, "a base64-encoded public key of the ssh-rsa type" (Smithy: CreateKeyPairResult.publicKeyBase64 -> Base64, a string; CreateKeyPairResult also carries keyPair, privateKeyBase64 (sensitive) and operation). The recorded response asserts this member by SHAPE rather than by literal value — the key material itself is freshly generated per call and is not a requirement — and the emulator's value fails that shape assertion, so the recorded encoding is the authority for the member's form: an ssh-rsa public key as a client can hand it to an SSH tool. Hypothesis: the shape the recording asserts is the OpenSSH public-key line, i.e. the key-type token "ssh-rsa " followed by the base64 of the key blob, which is the form AWS's own examples for this member show; the emulator's value is exactly that line with the key-type token stripped.
  Emulator: 200 with `publicKeyBase64` set to the bare base64 of the ssh-rsa key blob with no key-type token in front of it (the value begins directly with the base64 of the blob, 'AAAAB3NzaC1yc2E...'), and the replay reports it as a value_mismatch against the member's shape assertion. Everything else about the response matches.
  Why: a client that writes the returned value straight into an authorized_keys file, feeds it to ssh-keygen/ssh-import, or re-imports it elsewhere gets a key no SSH implementation accepts, because the algorithm token the format requires is missing — and the failure is silent until a connection with that key pair is attempted.
  Fix: the minted-key encoding behind `crate::state::MintedKeyPairMaterial` in the lightsail service crate's state module, as consumed by CreateKeyPair's handler (`public_key_base64: Some(minted.public_key)`); the private half and the fingerprint are unaffected.
  Traces: lightsail-catalog-and-operations-lifecycle#setup#1.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator booted from this checkout — 1 divergence cluster, verdict=mismatch, service=lightsail, operation=CreateKeyPair, expected status 200 / actual status 200:

lightsail-catalog-and-operations-lifecycle#setup#1 — divergence key `service=lightsail|CreateKeyPair|status=200->200|keys=$.publicKeyBase64`; detail `$.publicKeyBase64: value_mismatch (expected '<shaped-not-asserted>', got 'AAAAB3NzaC1yc2EAAAADAQABAAAB...')`. The expectation is a shape assertion (the key bytes differ per run and are not asserted literally), and the emulator's value fails it; the value it returns is the base64 of the ssh-rsa key blob with no 'ssh-rsa ' key-type token preceding it.

Model check (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model/com-amazonaws-lightsail-lightsail-20161128.json): CreateKeyPairResult.publicKeyBase64 -> Base64 (string), documented "A base64-encoded public key of the ssh-rsa type"; privateKeyBase64 -> SensitiveBase64, documented "A base64-encoded RSA private key". Emulator source: services/service-com-amazonaws-lightsail-lightsail-20161128/src/ops/create_key_pair.rs lines 282-287 returns `public_key_base64: Some(minted.public_key)` from `crate::state::MintedKeyPairMaterial::mint`.

Per-run key bytes, the generated key id, arn, support code and timestamps are NOT part of this finding — only the encoding of the member.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus.
2. Replay fixture lightsail-catalog-and-operations-lifecycle step setup#1 (CreateKeyPair with a fresh keyPairName).
3. Inspect `$.publicKeyBase64` in the 200 response: it must be an ssh-rsa public key in the form AWS reports for that member (the 'ssh-rsa ' key-type token followed by the base64 of the key blob), so that the value can be used directly as an SSH public key. The emulator returns the base64 blob alone, which fails the member's shape assertion.
