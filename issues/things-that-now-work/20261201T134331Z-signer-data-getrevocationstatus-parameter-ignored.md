Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 018e003d652017986d0cb289c60a0ab4e5ad2628

# GetRevocationStatus never reads platformId, so the two endpoints of /revocations judge one request differently

_Filed: 2026-12-01T13:43:31Z_
_Operation: GetRevocationStatus | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `018e003d652017986d0cb289c60a0ab4e5ad2628`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The data-plane handler drops the `platformId` query member entirely: `input.platform_id` is never read anywhere in `handle`. The handler judges `signature_timestamp`, `certificate_hashes`, `profile_version_arn` and `job_arn` through the control plane's shared rule module (imported as `signer_input_rules`) and then computes the answer from `revoked_entities(&region, &input.signature_timestamp, &input.profile_version_arn, &input.job_arn)` — `platformId` enters neither a rule nor the lookup.

That contradicts the stated reason this handler borrows its value rules from the control plane in the first place. The doc on the `signer_input_rules` import says the rules of a `GET /revocations` request are owned by the control plane precisely because "the two endpoints publish ONE contract for this route", and the doc of `invalid_member_message` — the very helper this handler calls for its two ARN members — names three values of the revocation read, `platformId` among them. The control plane's own `GetRevocationStatus` applies that third rule (`signing_platform(&input.platform_id).is_none()` → 400 `ValidationException` worded by `invalid_member_message("platformId", …)`), and this handler applies neither it nor any other rule on the member. The result is one request answered two ways: a pattern-valid but unpublished `platformId` (e.g. `384`) is served 200 with a `revokedEntities` list at `data-signer`, and refused 400 at `signer`, which is exactly what the crate's own test helper `assert_answers_alike` says must not happen ("one request gets one list wherever it is sent").

Disclosure for the fixer: two rows of `a_value_outside_a_modelled_constraint_is_refused` currently assert 200 for `platformId=Notation_OCI_2` and `platformId=384` under the comment "Pattern-valid, including the underscore and digits the pattern admits" — i.e. they pin only that the MODEL pattern does not refuse those characters, but they do assert the status, so whichever way this divergence is resolved those rows have to be revisited together with the rule.

## Evidence

This crate, `services/service-com-amazonaws-signerdata-signerdataplane/src/ops/get_revocation_status.rs:104-108` (doc on the import the handler takes its value rules from):
```
/// The rules the VALUES of a `GET /revocations` request are held to, and the one wording
/// of each refusal of one, owned by that same control plane for the same reason: the two
/// endpoints publish ONE contract for this route, so a rule stated twice could come to
/// refuse — or admit — different requests at the two of them.
use ::service_com_amazonaws_signer_wallabyservice::state as signer_input_rules;
```
and the body of `handle`, which never mentions `input.platform_id`: `signer_input_rules::future_signature_timestamp_refusal(&input.signature_timestamp, …)` (line 243), `input.certificate_hashes.is_empty()` (line 257), `signer_input_rules::profile_version_in_arn(&input.profile_version_arn)` (line 276), `signer_input_rules::job_region_and_id_in_arn(&input.job_arn)` (line 282), `signer_input_rules::certificate_hashes_refusal(&input.certificate_hashes)` (line 295), `state.lock().revoked_entities(&region, &input.signature_timestamp, &input.profile_version_arn, &input.job_arn)` (lines 318-323). The handler's own ordering comment at lines 236-238 claims "Every value this read is held to is judged before any record is read, in the order the model declares the members — with one exception, noted where it is taken below", and the only noted exception is `certificateHashes`.

The rule module it imports, `services/service-com-amazonaws-signer-wallabyservice/src/state.rs:1313-1315` (doc of `invalid_member_message`, which this handler calls at lines 277-280 and 283-286):
```
/// ONE template for every such value of the revocation read: a `platformId` that
/// names no published signing platform, and a `profileVersionArn` or `jobArn`
/// that is not a well-formed ARN of the kind of resource its own member names.
```
The other endpoint of the same route applies that rule, `services/service-com-amazonaws-signer-wallabyservice/src/ops/get_revocation_status.rs:270-275`:
```
if crate::state::signing_platform(&input.platform_id).is_none() {
    return Err(validation(crate::state::invalid_member_message(
        PLATFORM_ID_QUERY,
        &input.platform_id,
    )));
}
```

Test coverage in this crate: `tests/all/revocation_status.rs:804-806` — "Every answer is asked of BOTH endpoints of the one route … so one request gets one list wherever it is sent" (helper `assert_answers_alike`, lines 881-900), which only ever sends the published `PLATFORM`/`JOB_PLATFORM` ids, so the divergence is untested; and `tests/all/revocation_status.rs:1019-1021`:
```
// Pattern-valid, including the underscore and digits the pattern admits and the
// issue did not cite.
("platformId with an underscore", "platformId", "Notation_OCI_2".to_string(), 200),
("platformId all digits", "platformId", "384".to_string(), 200),
```

## Steps to Reproduce

1. Mount both AWS Signer views on one engine, as `tests/all/revocation_status.rs` `Emulator::new()` does: `router.register_service(SignerControlPlane::new(Arc::clone(&engine)))` and `router.register_service(EmulatedService::new(engine))`.
2. Seed a signing profile and a signing job at the control plane and revoke the signature (`put_profile`, `start_job`, `revoke_signature`), so the store holds a revocation the read reports.
3. Send `GET /revocations?signatureTimestamp=<past>&platformId=384&profileVersionArn=<the seeded version ARN>&jobArn=<the seeded job ARN>&certificateHashes=<128 hex chars>` to the data-plane endpoint (`data-signer.<region>.amazonaws.com`, credential scope `data-signer`): the request is served 200 with `revokedEntities`, i.e. `platformId` had no effect at all.
4. Send the identical query to the control-plane endpoint (`signer.<region>.amazonaws.com`, credential scope `signer`) via `get_at_control_plane`: it answers 400 `ValidationException` with `Invalid platformId: 384` from `signing_platform(...).is_none()`.
5. Compare the two answers against the crate's own `assert_answers_alike` contract ("one request gets one list wherever it is sent"): one request, two different outcomes, because this handler never reads `input.platform_id`.
