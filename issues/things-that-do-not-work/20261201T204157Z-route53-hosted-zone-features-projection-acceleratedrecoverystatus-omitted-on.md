Issue-Source: trace-sweep-divergence
Issue-Trace: route53-hosted-zone-comment-tags-and-not-found
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: route53-hosted-zone-comment-tags-and-not-found route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53|CreateHostedZone|2xx->2xx|$.CreateHostedZoneResponse.HostedZone.Features.AcceleratedRecoveryStatus
Issue-Key: route53|GetHostedZone|2xx->2xx|$.GetHostedZoneResponse.HostedZone.Features.AcceleratedRecoveryStatus
Issue-Key: route53|UpdateHostedZoneComment|2xx->2xx|$.UpdateHostedZoneCommentResponse.HostedZone.Features.AcceleratedRecoveryStatus
Issue-Related: 20261130T132528Z-route53-gethostedzone-response-projection-diverges-deletion-protection-member.md
Issue-Commit: 098be5e72d282cf7157f17d78b4e1cb8ac2453d9

# route53 hosted-zone Features projection: AcceleratedRecoveryStatus omitted on every single-zone read, and guardrail enablement lost

> _Note: this issue was identified against the code base at commit `098be5e72d282cf7157f17d78b4e1cb8ac2453d9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateHostedZone

## Description
FOUR net-new causes, one shared fault: the HostedZone.Features container the route53 crate projects for a single zone does not report the feature posture AWS reports. On every path that serializes a single HostedZone (CreateHostedZone, GetHostedZone, UpdateHostedZoneComment) the AcceleratedRecoveryStatus member is omitted where AWS reports DISABLED, and for a zone whose change guardrails were turned on the per-guardrail statuses are reported off. All four reach the wire through the same shared projection (StoredZone::to_hosted_zone_features and the helpers beside it in the route53 crate's state module), which is why they are bundled; each has its own fixture step and each must be closed on its own step.

Cause 1 of 4: CreateHostedZone's response omits HostedZone.Features.AcceleratedRecoveryStatus. Fixture route53-hosted-zone-comment-tags-and-not-found, step task#1.
AWS: POST /2013-04-01/hostedzone answers 201 and the CreateHostedZoneResponse's HostedZone carries a Features container whose AcceleratedRecoveryStatus is DISABLED for a brand-new PUBLIC zone — i.e. the OFF posture is reported for a zone nothing has configured accelerated recovery on, not omitted. Smithy (services/service-com-amazonaws-route53-awsdnsv20130401/smithy-model/com-amazonaws-route53-awsdnsv20130401.json; smithy_query query="shape" shape="CreateHostedZoneResponse,HostedZone,HostedZoneFeatures,AcceleratedRecoveryStatus"): CreateHostedZoneResponse{HostedZone @required, ChangeInfo @required, DelegationSet @required, VPC, Location}; HostedZone.Features -> HostedZoneFeatures{AcceleratedRecoveryStatus, PublicDNSFallbackStatus, ChangeHistory, FailureReasons, ChangeGuardrails}, all optional; AcceleratedRecoveryStatus enum = ENABLING|ENABLE_FAILED|ENABLING_HOSTED_ZONE_LOCKED|ENABLED|DISABLING|DISABLE_FAILED|DISABLED|DISABLING_HOSTED_ZONE_LOCKED, documented as 'The current status of accelerated recovery for the hosted zone.' The model does not state a default, so 'a public zone with no accelerated-recovery setting reports DISABLED' is recorded behavior only.
Emulator: answers 201 with the Features container present but no AcceleratedRecoveryStatus element at all (read back as None).
Why: a client that reads the accelerated-recovery posture straight off the create response gets a null instead of DISABLED, so it takes an 'unknown' branch or throws on dereference; a poller that waits for the status to leave DISABLED/ENABLING never sees a starting value.
Fix: the shared single-zone Features projection and the status helper behind it (StoredZone::to_hosted_zone_features / StoredZone::accelerated_recovery_status in the route53 crate's state module) — a public zone with no setting must report the OFF status rather than nothing; see Traces for the lines.

Cause 2 of 4: GetHostedZone's response omits the same member. Fixture route53-hosted-zone-comment-tags-and-not-found, step task#3 (cluster also covers #task#13 of that fixture — the read after the comment update).
AWS: GET /2013-04-01/hostedzone/{Id} answers 200 and HostedZone.Features.AcceleratedRecoveryStatus is DISABLED, on both reads of the same public zone, so the posture is stable across reads. Smithy: as Cause 1 (GetHostedZoneResponse.HostedZone -> HostedZone.Features -> HostedZoneFeatures.AcceleratedRecoveryStatus); the DISABLED default is recorded behavior only.
Emulator: answers 200 with AcceleratedRecoveryStatus absent on both reads.
Why: the posture a client reads back for a zone never matches what AWS reports, so feature-posture auditing and any create-then-read verification of accelerated recovery reads null for every zone in the account.
Fix: same shared projection as Cause 1, exercised through the GetHostedZone handler's output serializer.

Cause 3 of 4: UpdateHostedZoneComment's response omits the same member. Fixture route53-hosted-zone-comment-tags-and-not-found, step task#12.
AWS: POST /2013-04-01/hostedzone/{Id} answers 200 and the UpdateHostedZoneCommentResponse's HostedZone carries Features.AcceleratedRecoveryStatus DISABLED — the update returns the SAME single-zone projection a read returns, comment aside. Smithy: UpdateHostedZoneCommentResponse{HostedZone @required} targeting the same HostedZone shape, so the two responses cannot legitimately disagree about the member.
Emulator: answers 200 with AcceleratedRecoveryStatus absent.
Why: a client that keeps the zone it got back from the comment update as its cached view loses the accelerated-recovery posture, and a round-trip comparison of the update's zone against a subsequent read cannot confirm the update left the zone otherwise untouched.
Fix: same shared projection, reached through the UpdateHostedZoneComment handler's output.

Cause 4 of 4: for a zone whose change guardrails are turned on, GetHostedZone reports every guardrail DISABLED (and again omits AcceleratedRecoveryStatus). Fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone, step task#5 (cluster also covers #task#9 and #task#10 — every read of that zone).
AWS: the recorded 200 body for that public zone lists the six guardrails Route 53 defines, in its published order, with NS_DELEGATION_AUTHORITY_CHECK and NS_FORMAT_CHECK Status ENABLED and NS_OCCLUSION_CHECK, ALIAS_TARGET_CHECK, ACTIVE_RECORD_CHECK and ACTIVE_DELEGATION_CHECK DISABLED, and reports that same posture on all three reads — so a guardrail's status is per-zone state that persists. Smithy: ChangeGuardrail{Name @required, Status @required}, ChangeGuardrailStatus = ENABLED|DISABLED; CreateHostedZone accepts a ChangeGuardrails list as input (see services/service-com-amazonaws-route53-awsdnsv20130401/src/ops/create_hosted_zone.rs lines 445-457) and UpdateHostedZoneFeatures accepts one too, so the status a read reports must be whatever the accepted request left on the zone. The model states no defaults, so the posture is recorded behavior only.
Emulator: every read of that zone reports all six guardrails DISABLED, and the same reads omit AcceleratedRecoveryStatus. The status is derived from the zone's enabled_change_guardrails set, so the enablement the fixture establishes is simply not in the zone record. Hypothesis: the ChangeGuardrails the fixture's earlier step supplies (its CreateHostedZone input, or a features update) is dropped or not applied on the way into the stored zone, so the zone starts and stays with every guardrail off; a fixer should re-run that fixture's earlier steps to see which request's list is lost.
Why: a client that turns the NS-delegation and NS-format guardrails on and reads the zone back sees them off, so it concludes the enable failed and either retries indefinitely or treats the zone as unprotected; any change-guardrail-aware flow (which guardrails will evaluate a ChangeResourceRecordSets batch) takes the wrong branch for the life of the zone.
Context, not coverage: the open issue 20261130T132528Z-route53-gethostedzone-response-projection-diverges-deletion-protection-member.md describes a guardrail-status cause on this same fixture, but the replay reports this cluster as UNOWNED (its key now also carries the missing AcceleratedRecoveryStatus member), so it is filed here; closing it must satisfy both members on these steps.
Fix: the route53 state module's guardrail state on the zone and the path that accepts a ChangeGuardrails list into it (change_guardrails::apply, StoredZone::enabled_change_guardrails, StoredZone::change_guardrail_status / to_change_guardrails), plus the AcceleratedRecoveryStatus helper from Cause 1.

General behavior, not one recording's values: the requirement is that a public zone's single-zone projection always reports AcceleratedRecoveryStatus (the OFF status until an accepted update moves it) and reports each guardrail's status as the posture an accepted request left. Zone ids, zone names, caller references and name-server hostnames in the recordings are per-run values and are not part of any requirement.

Traces: route53-hosted-zone-comment-tags-and-not-found#task#1 (Cause 1), route53-hosted-zone-comment-tags-and-not-found#task#3 and #task#13 (Cause 2), route53-hosted-zone-comment-tags-and-not-found#task#12 (Cause 3), route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone#task#5, #task#9 and #task#10 (Cause 4). Code citations: services/service-com-amazonaws-route53-awsdnsv20130401/src/state.rs lines 1246-1261 (to_hosted_zone_features), 1263-1287 (accelerated_recovery_status returns None while the zone holds no setting), 1289-1320 (to_change_guardrails / change_guardrail_status derived from enabled_change_guardrails); services/service-com-amazonaws-route53-awsdnsv20130401/src/ops/create_hosted_zone.rs lines 445-457 (the create's ChangeGuardrails application path).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (54 fixtures, 384 steps, 372 passed, 12 mismatched, score 96.9%). All four clusters matched on status — only the body diverged.

Cluster 1 — CreateHostedZone, fixture route53-hosted-zone-comment-tags-and-not-found#task#1, expected 201 / actual 201:
  $.CreateHostedZoneResponse.HostedZone.Features.AcceleratedRecoveryStatus: missing (expected 'DISABLED', got None)

Cluster 2 — GetHostedZone, fixture route53-hosted-zone-comment-tags-and-not-found#task#3, expected 200 / actual 200, 2 affected steps (#task#3, #task#13):
  $.GetHostedZoneResponse.HostedZone.Features.AcceleratedRecoveryStatus: missing (expected 'DISABLED', got None)

Cluster 3 — UpdateHostedZoneComment, fixture route53-hosted-zone-comment-tags-and-not-found#task#12, expected 200 / actual 200:
  $.UpdateHostedZoneCommentResponse.HostedZone.Features.AcceleratedRecoveryStatus: missing (expected 'DISABLED', got None)

Cluster 4 — GetHostedZone, fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone#task#5, expected 200 / actual 200, 3 affected steps (#task#5, #task#9, #task#10):
  $.GetHostedZoneResponse.HostedZone.Features.AcceleratedRecoveryStatus: missing (expected 'DISABLED', got None)
  $.GetHostedZoneResponse.HostedZone.Features.ChangeGuardrails.ChangeGuardrail[1].Status: value_mismatch (expected 'ENABLED', got 'DISABLED')   [entry 1 = NS_DELEGATION_AUTHORITY_CHECK]
  $.GetHostedZoneResponse.HostedZone.Features.ChangeGuardrails.ChangeGuardrail[2].Status: value_mismatch (expected 'ENABLED', got 'DISABLED')   [entry 2 = NS_FORMAT_CHECK]
The recorded 200 body for that zone (seen in full on the same fixture's #task#8 expectation) carries Features{AcceleratedRecoveryStatus 'DISABLED', ChangeHistory{Status 'DISABLED'}, ChangeGuardrails{NS_OCCLUSION_CHECK DISABLED, NS_DELEGATION_AUTHORITY_CHECK ENABLED, NS_FORMAT_CHECK ENABLED, ALIAS_TARGET_CHECK DISABLED, ACTIVE_RECORD_CHECK DISABLED, ACTIVE_DELEGATION_CHECK DISABLED}}.

Model evidence: smithy_query(query="shape", shape="HostedZone,HostedZoneFeatures,ChangeGuardrail,CreateHostedZoneResponse,UpdateHostedZoneCommentResponse,AcceleratedRecoveryStatus,ChangeGuardrailStatus") on services/service-com-amazonaws-route53-awsdnsv20130401/smithy-model/com-amazonaws-route53-awsdnsv20130401.json — HostedZone.Features optional, HostedZoneFeatures.AcceleratedRecoveryStatus an 8-value enum including DISABLED, ChangeGuardrail{Name,Status} both @required with Status in {ENABLED,DISABLED}; CreateHostedZoneResponse and UpdateHostedZoneCommentResponse both carry the same HostedZone shape.

Code evidence: services/service-com-amazonaws-route53-awsdnsv20130401/src/state.rs lines 1246-1261, 1263-1287 and 1289-1320; services/service-com-amazonaws-route53-awsdnsv20130401/src/ops/create_hosted_zone.rs lines 445-457.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture route53-hosted-zone-comment-tags-and-not-found step task#1 (POST /2013-04-01/hostedzone, public zone) and read HostedZone.Features.AcceleratedRecoveryStatus in the 201 CreateHostedZoneResponse — AWS: 'DISABLED'; emulator: element absent.
3. Cause 2: replay the same fixture's steps task#3 and task#13 (GET /2013-04-01/hostedzone/{Id}) and read the same member — AWS: 'DISABLED' on both reads; emulator: absent.
4. Cause 3: replay the same fixture's step task#12 (UpdateHostedZoneComment) and read HostedZone.Features.AcceleratedRecoveryStatus in the 200 UpdateHostedZoneCommentResponse — AWS: 'DISABLED'; emulator: absent.
5. Cause 4: replay fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone steps task#5, task#9 and task#10 and read Features — AcceleratedRecoveryStatus must be present ('DISABLED') and ChangeGuardrails must report NS_DELEGATION_AUTHORITY_CHECK and NS_FORMAT_CHECK ENABLED with the other four DISABLED; the emulator reports no AcceleratedRecoveryStatus and all six guardrails DISABLED. Inspect that fixture's earlier steps to find which request establishes the enabled posture (CreateHostedZone's ChangeGuardrails member or an UpdateHostedZoneFeatures call) and why the zone record does not keep it.
6. All four steps must match the recorded AWS bodies before this issue is closed.
