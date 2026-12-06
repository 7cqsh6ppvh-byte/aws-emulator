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
Issue-Commit: 99d395f707ddc0c8ff2b71c121328a22235ed219

# CreateNotifyCodeConfiguration mints identifiers whose shape diverges from the recorded API

> _Note: this issue was identified against the code base at commit `99d395f707ddc0c8ff2b71c121328a22235ed219`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateNotifyCodeConfiguration

## Description
CreateNotifyCodeConfiguration answers HTTP 200 with a well-formed body, but the system-generated identifier it reports does not have the shape the recorded API's identifier has, and the ARN it builds from that identifier inherits the divergence. Two replay clusters carry this, both on the create step; they share one root cause (the identifier minted for a notify code configuration) and must BOTH be closed.

Cause 1 of 2 - notifyCodeConfigurationId AND notifyCodeConfigurationArn of the created resource (fixture endusermessaging-notify-code-configuration-channels-and-tags, step task#1; same cluster also covers endusermessaging-notify-code-configuration-validation-and-idempotency#task#2).
AWS: recorded behavior only for the identifier's concrete shape - the fixture records both members as non-literal shaped values ('<shaped-not-asserted>') and asserts their SHAPE, not one run's value, and the emulator's value fails that shape assertion. What the model does state: Smithy NotifyCodeConfiguration$notifyCodeConfigurationId is @required with target NotifyCodeConfigurationId (@length min 1 max 64, @pattern ^[A-Za-z0-9_-]+$, documented "Bare system-generated NotifyCodeConfiguration identifier (output-only). Always a bare id, never an ARN"), and NotifyCodeConfiguration$notifyCodeConfigurationArn is @required with target AmazonResourceName (@length min 20 max 256, @pattern ^arn:[A-Za-z0-9_:/-]+$), whose documented form is arn:<partition>:end-user-messaging:<region>:<account>:notify-code-configuration/<id> - i.e. the ARN's last segment IS the bare id, so an id of the wrong shape produces an ARN of the wrong shape. Both sides answer status 200; no modeled error is involved, so no error code or message is in play for this divergence.
Emulator: mints the id as the literal resource prefix "ncc", a hyphen, and 17 characters drawn from lowercase hex, and builds the ARN by appending that token to the notify-code-configuration resource segment. The replayed step reports value_mismatch on $.notifyCodeConfiguration.notifyCodeConfigurationId and on $.notifyCodeConfiguration.notifyCodeConfigurationArn for the same created resource.
Why: a client that validates or parses the identifier the way the recorded API shapes it - a regex or length check on the id, an ARN parser that splits the resource-id segment, a cache or correlation key built from it - accepts every identifier the recorded service returns and rejects or mis-keys the ones the emulator returns, so code that passes against AWS fails against the emulator at create time, before any later operation is reached.
Fix: the identifier minting the create handler uses for this resource, and the ARN builder it feeds - the generated-id source for notify code configurations in the service's state module, not the serializer (the serializer reports the stored record faithfully). The same mint must be used by every operation that reports the resource so one record keeps one identifier.

Cause 2 of 2 - notifyCodeConfigurationId of the created resource (fixture endusermessaging-notify-code-configuration-lifecycle, step task#1).
AWS: recorded behavior only, as in Cause 1: this fixture asserts the shape of $.notifyCodeConfiguration.notifyCodeConfigurationId alone (its ARN member is not shape-asserted at this step), again against a shaped, non-literal recorded value, with status 200.
Emulator: returns the same "ncc"-prefixed 17-character lowercase-hex token form, and the step reports value_mismatch on that single key.
Why: same client-visible consequence as Cause 1 - the identifier a caller carries forward through Get/Update/Delete/tagging calls is not shaped like the one the recorded API issues.
Fix: same component as Cause 1; this cause is listed separately because it is a second recorded step a fixer must re-replay, not a second code path.

Note: the two other divergences this replay reported for endusermessaging are already owned by open issues ("endusermessaging CreateBrandProfile attributesCreated undercounts the service default attribute template" and "endusermessaging ListBrandProfileAttributes pages back only part of the default attribute template") and are not part of this bundle. Do not describe identifier VALUES as the requirement: a particular token from one run is per-run data; the SHAPE the recording asserts is the requirement.

## Evidence
Cause 1 - fixture endusermessaging-notify-code-configuration-channels-and-tags, step task#1, CreateNotifyCodeConfiguration:
  expected status 200, actual status 200 (status matches)
  $.notifyCodeConfiguration.notifyCodeConfigurationId: value_mismatch (expected '<shaped-not-asserted>', got 'ncc-63b5b00cc18f94237')
  $.notifyCodeConfiguration.notifyCodeConfigurationArn: value_mismatch (expected '<shaped-not-asserted>', got 'arn:aws:end-user-messaging:us-west-2:000000000000:notify-code-configuration/ncc-63b5b00cc18f94237')
  cluster key: service=endusermessaging|CreateNotifyCodeConfiguration|status=200->200|keys=$.notifyCodeConfiguration.notifyCodeConfigurationArn,$.notifyCodeConfiguration.notifyCodeConfigurationId
  also affected: endusermessaging-notify-code-configuration-validation-and-idempotency#task#2

Cause 2 - fixture endusermessaging-notify-code-configuration-lifecycle, step task#1, CreateNotifyCodeConfiguration:
  expected status 200, actual status 200 (status matches)
  $.notifyCodeConfiguration.notifyCodeConfigurationId: value_mismatch (expected '<shaped-not-asserted>', got 'ncc-b7722c3151786a9bc')
  cluster key: service=endusermessaging|CreateNotifyCodeConfiguration|status=200->200|keys=$.notifyCodeConfiguration.notifyCodeConfigurationId

The quoted tokens are per-run values produced by the emulator's generator; they are shown only to exhibit the FORM the emulator emits (prefix "ncc", hyphen, 17 lowercase hex characters, and that same token as the ARN's trailing resource-id segment). The shape assertion, not any one token, is what diverges. Both members satisfy their Smithy constraints (@length 1..64 / 20..256 and the id/ARN @pattern), so the divergence is in the minted form, not in validation.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture endusermessaging-notify-code-configuration-channels-and-tags, step task#1: POST /v1/notify-code-configurations (CreateNotifyCodeConfiguration) with a notifyCodeConfigurationName plus channelParameters and tags, as the fixture records it. The response is 200, and the comparator reports value_mismatch on $.notifyCodeConfiguration.notifyCodeConfigurationId and $.notifyCodeConfiguration.notifyCodeConfigurationArn against the recorded shaped values.
3. Replay fixture endusermessaging-notify-code-configuration-lifecycle, step task#1 (same operation): the comparator reports value_mismatch on $.notifyCodeConfiguration.notifyCodeConfigurationId.
4. Re-replay both fixture steps above (and endusermessaging-notify-code-configuration-validation-and-idempotency#task#2, in Cause 1's cluster) to confirm a fix: every one of them must pass, since the minted identifier shape is reported by both the id member and the ARN member.
Relevant code: services/service-com-amazonaws-endusermessaging-endusermessaging/src/ops/create_notify_code_configuration.rs lines 251-254 (mints the id and builds the ARN) and services/service-com-amazonaws-endusermessaging-endusermessaging/src/state.rs minted_id (lines 73-101), mint_notify_code_configuration_id (lines 268-284) and notify_code_configuration_arn (lines 589-596).
