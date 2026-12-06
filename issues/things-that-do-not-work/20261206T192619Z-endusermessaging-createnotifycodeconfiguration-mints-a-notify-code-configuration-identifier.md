Issue-Source: trace-sweep-divergence
Issue-Trace: endusermessaging-notify-code-configuration-channels-and-tags
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: endusermessaging-notify-code-configuration-channels-and-tags endusermessaging-notify-code-configuration-validation-and-idempotency endusermessaging-notify-code-configuration-lifecycle
Issue-Shape-Id: com.amazonaws.endusermessaging#EndUserMessaging
Issue-Key: endusermessaging|CreateNotifyCodeConfiguration|2xx->2xx|$.notifyCodeConfiguration.notifyCodeConfigurationArn
Issue-Key: endusermessaging|CreateNotifyCodeConfiguration|2xx->2xx|$.notifyCodeConfiguration.notifyCodeConfigurationId
Issue-Commit: b992aad2e117a67388d2a99ca98a1a7bf61a0b62

# endusermessaging CreateNotifyCodeConfiguration mints a notify code configuration identifier whose shape diverges from the recorded response

> _Note: this issue was identified against the code base at commit `b992aad2e117a67388d2a99ca98a1a7bf61a0b62`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateNotifyCodeConfiguration

## Description
This bundle has 2 causes, both in the identity members `CreateNotifyCodeConfiguration` reports for a freshly minted notify code configuration. Both are HTTP 200 on each side: only the shape of the generated identity values diverges. The literal id is a per-run value and is NOT the requirement — its SHAPE is, and the corpus asserts exactly that (the recorded id/arn are carried as `<shaped-not-asserted>`: value not asserted, shape asserted).

Cause 1 of 2 — `$.notifyCodeConfiguration.notifyCodeConfigurationId` AND `$.notifyCodeConfiguration.notifyCodeConfigurationArn` both diverge on a create that carries channelParameters and tags (fixture `endusermessaging-notify-code-configuration-channels-and-tags`, step `task#1`; the same cluster also covers `endusermessaging-notify-code-configuration-validation-and-idempotency#task#2`, the idempotent repeat).
  AWS: Smithy: `CreateNotifyCodeConfiguration` output -> `NotifyCodeConfiguration$notifyCodeConfigurationId` targets `NotifyCodeConfigurationId` (@length 1..64, @pattern ^[A-Za-z0-9_-]+$, documented as "Bare system-generated NotifyCodeConfiguration identifier (output-only) ... opaque tokens"); `NotifyCodeConfiguration$notifyCodeConfigurationArn` targets `AmazonResourceName` (@length 20..256, @pattern ^arn:[A-Za-z0-9_:/-]+$), and `aws.api#service` gives arnNamespace `end-user-messaging`. The operation's own `smithy.api#examples` writes the pair as `notifyCodeConfigurationId: "ncc-abc12345678901234"` and `notifyCodeConfigurationArn: "arn:aws:end-user-messaging:<region>:<account>:notify-code-configuration/<id>"`. Beyond those constraints the required shape is recorded behavior only: the recorded 200 response for this step carries an id and an ARN whose shape the replay harness asserts, and the emulator's values do not satisfy it for EITHER member.
  Emulator: answers 200 with `notifyCodeConfigurationId` = resource prefix `ncc`, a hyphen, and a 17-character body drawn only from the lowercase hexadecimal alphabet (observed `ncc-e187215a6b3ec0419`), and `notifyCodeConfigurationArn` = `arn:aws:end-user-messaging:<region>:<account>:notify-code-configuration/<that id>` with the emulator's own region/account segments (observed `arn:aws:end-user-messaging:us-west-2:000000000000:notify-code-configuration/ncc-e187215a6b3ec0419`). Replay verdict: `$.notifyCodeConfiguration.notifyCodeConfigurationId: value_mismatch` and `$.notifyCodeConfiguration.notifyCodeConfigurationArn: value_mismatch`, both against the recorded shape.
  Why: a client that validates the identifier it is handed, or that parses the ARN it stores (partition/region/account/resource segments) and re-presents either value to `GetNotifyCodeConfiguration`, `UpdateNotifyCodeConfiguration`, `DeleteNotifyCodeConfiguration`, `SendNotifyCodeVerification` or the tagging operations, sees identity values shaped unlike the ones AWS mints. Code and test fixtures written against AWS's id/ARN shape (a regex check, a parsed ARN, a fixed-width column) reject or mis-parse the emulator's, even though the resource itself resolves inside the emulator.
  Fix: the operation's state/minting layer — the identifier minted for this resource and the ARN built from it, i.e. the notify-code-configuration id mint and the ARN builder the create handler calls, not the serializer (the member names and the 200 status are already correct). Hypothesis: the minting width/alphabet was derived from the model's documentation example rather than from the recorded wire, and the ARN inherits the divergence because it embeds the id; the ARN's own region/account segments are the other candidate for its independent half of this cluster.
  Traces: `endusermessaging-notify-code-configuration-channels-and-tags#task#1` (representative), `endusermessaging-notify-code-configuration-validation-and-idempotency#task#2`. Code: services/service-com-amazonaws-endusermessaging-endusermessaging/src/state.rs lines 73-101 (`MINTED_ID_DIGITS`, `MINTED_ID_BODY_LENGTH`, `minted_id`) and lines 268-284 (`mint_notify_code_configuration_id`); services/service-com-amazonaws-endusermessaging-endusermessaging/src/ops/create_notify_code_configuration.rs lines 251-254.

Cause 2 of 2 — `$.notifyCodeConfiguration.notifyCodeConfigurationId` diverges on the lifecycle create (fixture `endusermessaging-notify-code-configuration-lifecycle`, step `task#1`), while that step's `notifyCodeConfigurationArn` matched the recording. This is a separate replay cluster: the id member alone is asserted-and-diverging there, so closing Cause 1's ARN half does not close it.
  AWS: Smithy: same members and constraints as Cause 1 (`NotifyCodeConfigurationId` @length 1..64, @pattern ^[A-Za-z0-9_-]+$; operation @examples id `ncc-abc12345678901234`). The exact required shape of the bare identifier is recorded behavior only: the recorded 200 response for this step carries an id whose shape the harness asserts.
  Emulator: answers 200 with the same minted form as Cause 1 — `ncc` + `-` + 17 lowercase hex characters (observed `ncc-bb49cfbeec6b18620`) — reported `value_mismatch` against the recorded shape, with the step's ARN accepted.
  Why: every notify code configuration created through the lifecycle path is handed back under an identifier shaped unlike AWS's, so a client that stores, logs, validates or asserts on the bare id (rather than on the ARN) diverges from AWS on the very first call of the resource's lifecycle, even though the subsequent get/update/delete steps resolve it inside the emulator.
  Fix: the same minting seam as Cause 1 — the bare `notifyCodeConfigurationId` minted for this resource. Confirm the fix on THIS fixture step as well: the ARN assertion passes here, so a fix validated only on Cause 1's step leaves this cluster unexercised.
  Traces: `endusermessaging-notify-code-configuration-lifecycle#task#1`. Code: services/service-com-amazonaws-endusermessaging-endusermessaging/src/state.rs lines 268-284.

Neither cause is covered by the two open endusermessaging issues (`20261117T042000Z-endusermessaging-createbrandprofile-attributescreated-undercounts-the-service-default-attribute.md` and `20261129T162012Z-endusermessaging-listbrandprofileattributes-pages-back-only-part-of-the.md`): both of those are about the brand-profile default attribute template, and neither carries a replay key for any `CreateNotifyCodeConfiguration` step.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200; 113 steps, 102 passed, 11 mismatched, score 90.3%).

Cause 1 — fixture `endusermessaging-notify-code-configuration-channels-and-tags`, step `task#1`, operation CreateNotifyCodeConfiguration, verdict mismatch, expected_status 200 / actual_status 200, affected_count 2:
  $.notifyCodeConfiguration.notifyCodeConfigurationId: value_mismatch (expected '<shaped-not-asserted>', got 'ncc-e187215a6b3ec0419')
  $.notifyCodeConfiguration.notifyCodeConfigurationArn: value_mismatch (expected '<shaped-not-asserted>', got 'arn:aws:end-user-messaging:us-west-2:000000000000:notify-code-configuration/ncc-e187215a6b3ec0419')
  divergence_key: service=endusermessaging|CreateNotifyCodeConfiguration|status=200->200|keys=$.notifyCodeConfiguration.notifyCodeConfigurationArn,$.notifyCodeConfiguration.notifyCodeConfigurationId
  affected: endusermessaging-notify-code-configuration-channels-and-tags#task#1, endusermessaging-notify-code-configuration-validation-and-idempotency#task#2

Cause 2 — fixture `endusermessaging-notify-code-configuration-lifecycle`, step `task#1`, operation CreateNotifyCodeConfiguration, verdict mismatch, expected_status 200 / actual_status 200, affected_count 1:
  $.notifyCodeConfiguration.notifyCodeConfigurationId: value_mismatch (expected '<shaped-not-asserted>', got 'ncc-bb49cfbeec6b18620')
  divergence_key: service=endusermessaging|CreateNotifyCodeConfiguration|status=200->200|keys=$.notifyCodeConfiguration.notifyCodeConfigurationId
  affected: endusermessaging-notify-code-configuration-lifecycle#task#1

Note on what is and is not asserted: `<shaped-not-asserted>` is how this corpus carries a value whose literal is per-run (the same placeholder appears for `createdAt`/`updatedAt` in other endusermessaging clusters, which pass). The verdict is therefore about the SHAPE of the minted identifier and of the ARN built from it, not about the particular hex string a single run produced. Expected vs actual, stated as shapes: the recorded response's asserted shape for `notifyCodeConfigurationId` (and, in Cause 1, for `notifyCodeConfigurationArn`) vs the emulator's `ncc` + '-' + 17 characters restricted to [0-9a-f], with the ARN as `arn:aws:end-user-messaging:<region>:<account>:notify-code-configuration/<id>`. Neither cause carries a stub_path (the operation is implemented) and neither carries an owned_by (no open issue holds their replay keys).

Model grounding used: smithy_query(query="operation", operation="CreateNotifyCodeConfiguration"), smithy_query(query="shape", shape="NotifyCodeConfiguration,NotifyCodeConfigurationId"), smithy_query(query="doc", shape="NotifyCodeConfigurationIdOrArn"), smithy_query(query="service_info") on services/service-com-amazonaws-endusermessaging-endusermessaging/smithy-model/com-amazonaws-endusermessaging-endusermessaging.json, plus the operation's `smithy.api#examples` entry in that model.

## Steps to Reproduce
1. Build and boot the emulator from this checkout (`cargo run -p aws-emulator-router`).
2. Replay the `simparity-wire-aws-v1` wire corpus against it.
3. Cause 1: replay fixture `endusermessaging-notify-code-configuration-channels-and-tags` step `task#1` — a POST /v1/notify-code-configurations create carrying notifyCodeConfigurationName, codeConfigurationParameters, channelParameters and tags. The response is 200, but `$.notifyCodeConfiguration.notifyCodeConfigurationId` and `$.notifyCodeConfiguration.notifyCodeConfigurationArn` are both reported value_mismatch against the recorded shape. The same cluster reproduces on `endusermessaging-notify-code-configuration-validation-and-idempotency#task#2`.
4. Cause 2: replay fixture `endusermessaging-notify-code-configuration-lifecycle` step `task#1` — the lifecycle create. The response is 200 and the ARN matches, but `$.notifyCodeConfiguration.notifyCodeConfigurationId` is reported value_mismatch against the recorded shape.
5. Equivalently, by hand: POST /v1/notify-code-configurations with a valid notifyCodeConfigurationName and inspect the minted identity members — every create returns `ncc-` followed by 17 characters drawn only from [0-9a-f], and an ARN embedding that identifier.
6. Re-replay BOTH fixture steps above after a fix: the two clusters are distinct (Cause 2's step asserts only the id), so a fix confirmed on one of them leaves the other unrun.
