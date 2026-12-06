Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53.update-hosted-zone-features-limits-exceeded-rejected
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53.update-hosted-zone-features-limits-exceeded-rejected|run#5|AssertionError|assert baseline is None, f"expected a fresh zone to report no status yet, got {baseline!r}"
Issue-Commit: c2196be959db7edd9c7bfd656d9c3b737c24e12d

# route53 GetHostedZone reports Features.AcceleratedRecoveryStatus=DISABLED on a brand-new hosted zone, where AWS reports no feature status at all

> _Note: this issue was identified against the code base at commit `c2196be959db7edd9c7bfd656d9c3b737c24e12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetHostedZone

## Description
ONE net-new cause (Cause 1 of 1): the single-zone Features projection synthesises a defaulted feature posture for a hosted zone that has no feature state, so a client cannot tell "never configured" from "explicitly off". Failing check: route53.update-hosted-zone-features-limits-exceeded-rejected.

AWS: GET /2013-04-01/hostedzone/{Id} answers 200 with a HostedZone whose Features container reports only the feature state the zone actually holds. For a zone created moments earlier by CreateHostedZone, with no UpdateHostedZoneFeatures call ever made against it, AWS reports NO accelerated-recovery status: HostedZone.Features is absent, or at least carries no AcceleratedRecoveryStatus member, so a client reading HostedZone.Features.AcceleratedRecoveryStatus gets nothing. Smithy (services/service-com-amazonaws-route53-awsdnsv20130401/smithy-model/com-amazonaws-route53-awsdnsv20130401.json): HostedZone.Features is OPTIONAL and targets HostedZoneFeatures{AcceleratedRecoveryStatus, PublicDNSFallbackStatus, ChangeHistory, FailureReasons, ChangeGuardrails} with EVERY member optional; AcceleratedRecoveryStatus is an enum over {ENABLING, ENABLE_FAILED, ENABLING_HOSTED_ZONE_LOCKED, ENABLED, DISABLING, DISABLE_FAILED, DISABLED, DISABLING_HOSTED_ZONE_LOCKED}. The model states no default and does not say the container or the member is always serialized, so "nothing reported until the feature is configured" is recorded behavior only — the recording is the authority that the member is simply absent on a fresh zone, and the enum value DISABLED is a state a zone reaches by being disabled, not the state of a zone that was never touched.

Emulator: GetHostedZone on a zone created one call earlier answers 200 with HostedZone.Features present and AcceleratedRecoveryStatus = 'DISABLED'. The check reads the member straight off the GetHostedZone response and fails at the first assertion: "AssertionError: expected a fresh zone to report no status yet, got 'DISABLED'". No status-changing call was made between the create and the read.

Why: accelerated recovery is a feature whose absence and whose explicit-DISABLED state are different things to a client. Route 53 refuses a redundant disable (UpdateHostedZoneFeatures with EnableAcceleratedRecovery=false on a zone that has no accelerated recovery) with InvalidInput and the message "Accelerated recovery is already disabled for this hosted zone", and refuses the same call on an unknown zone with NoSuchHostedZone / "No hosted zone found with ID: <HostedZoneId as submitted>" (fixed text plus the id taken from the request). A client that drives that toggle decides what to send from the status it read: seeing a synthesised 'DISABLED' on a never-configured zone it either skips an enable it should have made, or sends a disable AWS rejects, and a feature-posture audit reports every zone in the account as explicitly disabled. Because this assertion aborts the check, the whole downstream contract of UpdateHostedZoneFeatures (the two refusals above and the requirement that neither refusal mutates the zone's feature state) is left unverified by this run.

Fix: the route53 crate's single-zone Features projection and the zone's stored feature state — the status helpers behind StoredZone::to_hosted_zone / to_hosted_zone_features must project the posture the zone HOLDS and emit nothing for a feature nothing has configured, instead of substituting the OFF enum constant; the GetHostedZone output serializer must then omit an empty Features container rather than serialize a defaulted one.

Related, not covering: open wire issue 20261130T132528Z-route53-gethostedzone-response-projection-diverges-deletion-protection-member.md describes the same always-defaulted container as its Cause 2, keyed to wire fixture route53-hosted-zone-accelerated-recovery-toggle#task#4; this behavioral check is not on that issue's replay key, so it is filed here and both must be re-replayed after a fix. Resolved issue 20261126T121225Z-route53-gethostedzone-reports-features-acceleratedrecoverystatus-disabled-on-a.md claimed this exact member, and resolved issue 20261201T204157Z-route53-hosted-zone-features-projection-acceleratedrecoverystatus-omitted-on.md then required the member on single-zone reads; the surviving behavior is the unconditional OFF default, which neither left correct.

Traces: behavioral check route53.update-hosted-zone-features-limits-exceeded-rejected (group error-semantics). Generated zone names and zone ids in the run are per-run values and are not part of the requirement.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the booted emulator: 204/218 passed. Failing check (service heading ### route53):

[mismatch] route53.update-hosted-zone-features-limits-exceeded-rejected
  File "check_route53_update_hosted_zone_features_limits_exceeded_rejected.py", line 32, in run
    assert baseline is None, f"expected a fresh zone to report no status yet, got {baseline!r}"
  AssertionError: expected a fresh zone to report no status yet, got 'DISABLED'

What the check did, in order:
1. route53.create_hosted_zone(Name="<unique>.zone-features-test.com", CallerReference=<uuid>) -> zone id.
2. route53.get_hosted_zone(Id=zone_id) and read HostedZone.Features.AcceleratedRecoveryStatus.
   Expected (AWS): no value — Features absent, or present without AcceleratedRecoveryStatus (the check's _accelerated_recovery_status returns None).
   Actual (emulator): 'DISABLED'.
No UpdateHostedZoneFeatures call was made before this read, so the status is synthesised, not stored.

Not reached because of the abort, and therefore still unverified for UpdateHostedZoneFeatures:
- EnableAcceleratedRecovery=false on that zone must be refused 400 InvalidInput with Message exactly "Accelerated recovery is already disabled for this hosted zone" (all fixed text).
- EnableAcceleratedRecovery=true on HostedZoneId="Z00000000000000000000" must be refused 404 NoSuchHostedZone with Message "No hosted zone found with ID: <id>" — fixed text "No hosted zone found with ID: " plus the HostedZoneId value copied from the request.
- Neither refusal may change the zone's feature state on a subsequent GetHostedZone.

Model evidence: smithy_query(query="operation", operation="GetHostedZone,UpdateHostedZoneFeatures") and smithy_query(query="shape", shape="HostedZone,HostedZoneFeatures,AcceleratedRecoveryStatus") on services/service-com-amazonaws-route53-awsdnsv20130401/smithy-model/com-amazonaws-route53-awsdnsv20130401.json: HostedZone.Features optional -> HostedZoneFeatures, all members optional, no default on AcceleratedRecoveryStatus; UpdateHostedZoneFeatures POST /2013-04-01/hostedzone/{HostedZoneId}/features with errors InvalidInput (400), LimitsExceeded (400), NoSuchHostedZone (404), PriorRequestNotComplete (400).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite simparity-behavioral-aws-v1.
2. Replay check route53.update-hosted-zone-features-limits-exceeded-rejected, or reproduce by hand:
   a. route53 create-hosted-zone --name <unique>.zone-features-test.com --caller-reference <uuid>
   b. route53 get-hosted-zone --id <that zone id>
3. Inspect HostedZone.Features in the 200 body. AWS reports no AcceleratedRecoveryStatus for this never-configured zone (the member, and in the recorded case the whole Features container, is absent); the emulator reports AcceleratedRecoveryStatus 'DISABLED'.
4. After fixing the projection, let the check run past line 32 and confirm the rest of its contract: UpdateHostedZoneFeatures with EnableAcceleratedRecovery=false on that zone is refused InvalidInput / "Accelerated recovery is already disabled for this hosted zone"; with EnableAcceleratedRecovery=true on HostedZoneId Z00000000000000000000 it is refused NoSuchHostedZone / "No hosted zone found with ID: Z00000000000000000000"; and a GetHostedZone after each refusal still reports the unchanged (absent) feature status.
