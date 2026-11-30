Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot__lambda.pre-provisioning-hook-overrides-shape-the-registered-thing iot__lambda.pre-provisioning-hook-sees-register-thing-parameters
Issue-Key: iot__lambda.pre-provisioning-hook-overrides-shape-the-registered-thing|run#49|AssertionError|assert not mismatched, (
Issue-Key: iot__lambda.pre-provisioning-hook-sees-register-thing-parameters|run#50|AssertionError|assert attrs == expected, (
Issue-Commit: ca772afb080ac27f1b8b3a7ba5d0c12e8609ad31

# iot: the pre-provisioning hook's input object carries a claimCertificateId that is not the connecting claim certificate's id, so hook parameterOverrides derived from it land wrong values on the registered thing

> _Note: this issue was identified against the code base at commit `ca772afb080ac27f1b8b3a7ba5d0c12e8609ad31`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterThing

## Description
Cause 1 of 1: the pre-provisioning hook input's `claimCertificateId` is not the id of the certificate the provisioning device authenticated with.

AWS: recorded/documented behavior only — the pre-provisioning hook payload is a Lambda event contract, not a modelled API shape. Smithy (iot) states only the registration side: `ProvisioningHook` = {`targetArn` (required, @length 0..2048), `payloadVersion` (@length 10..32, @pattern ^[0-9-]+$)}, and `CreateProvisioningClaim` answers `certificateId` with @length 64..64 @pattern ^(0x)?[a-fA-F0-9]+$. Per the AWS IoT Core fleet-provisioning contract (payloadVersion "2020-04-01", https://docs.aws.amazon.com/iot/latest/developerguide/pre-provisioning-hook.html) IoT invokes the hook with an input object whose fields are `claimCertificateId`, `certificateId`, `certificatePem`, `templateArn`, `clientId` and `parameters`. The two ids are DISTINCT and must not be conflated: `claimCertificateId` is the 64-hex id of the claim certificate that authenticated the MQTT session issuing RegisterThing (the certificate minted by CreateProvisioningClaim, or the certificate the device connected with), while `certificateId` is the 64-hex id of the NEW device certificate being registered. Whatever the hook returns in `parameterOverrides` then replaces the device's own values for the template's declared Parameters, and the template's `{"Ref": "<Parameter>"}` substitutions put them on the thing's AttributePayload.

Emulator: registration itself succeeds — RegisterThing answers on the .../provision/json/accepted topic, names the expected thing, and the hook's parameterOverrides ARE substituted into the thing's attributes — but the value the hook reads out of `claimCertificateId` is not the connecting claim certificate's id. It is a different 64-hex certificate id, so every override derived from that field lands a wrong value. Every other field of the input object the two checks probe is correct: overrides derived from `parameters` (the reversed SerialNumber, the sorted parameter key list "SerialNumber,Site") and from `certificateId` (the new device certificate) all match.
  - pre-provisioning-hook-overrides-shape-the-registered-thing: the hook returns DeviceLabel="hooked-"+reversed serial, SeenClaim=event["claimCertificateId"], SeenCert=event["certificateId"]; the template maps them to attributes label/claim/cert. Only `claim` mismatched — "thing attributes ['claim'] do not carry the hook's overrides; label was 'hooked-<reversed-serial>', attribute keys ['cert', 'claim', 'label']". So `label` (from parameters) and `cert` (from certificateId) were right and `claim` (from claimCertificateId) was not the CreateProvisioningClaim certificateId.
  - pre-provisioning-hook-sees-register-thing-parameters: the hook returns HookKeys=sorted(parameters), HookSerial=reversed SerialNumber, HookClaim=event["claimCertificateId"]; read back the thing carried hookKeys='SerialNumber,Site' (correct) and hookSerial=<reversed serial> (correct), but hookClaim was a 64-hex id other than the connecting certificate's id — the check reports "claim id matched: False".

Hypothesis (neither the model nor the recording states it): the handler populates `claimCertificateId` from the newly minted device certificate (i.e. the same value it puts in `certificateId`) or from a freshly generated id, rather than from the certificate that owns the provisioning MQTT session.

Why: a pre-provisioning hook is the authorization point of fleet provisioning. Hooks routinely key their allowProvisioning decision, their audit record and their provenance overrides on the claim certificate's id — that is the only thing identifying WHICH claim credential a device presented. With the wrong id the hook cannot distinguish one claim certificate from another, so a client relying on AWS's behavior admits devices it meant to refuse, writes mis-attributed provenance attributes onto the registered thing, and cannot revoke-by-claim.

Fix: the IoT fleet-provisioning RegisterThing path that builds the pre-provisioning hook's input object before invoking the hook target — it must set `claimCertificateId` to the id of the certificate that authenticated the provisioning session (the claim certificate), keeping it distinct from `certificateId` (the new device certificate). The template-substitution and parameterOverrides merge already behave correctly and should not be touched.

Traces (examples of the one defect): iot__lambda.pre-provisioning-hook-overrides-shape-the-registered-thing, iot__lambda.pre-provisioning-hook-sees-register-thing-parameters. No open issue covers this: the existing iot provisioning issues (20261115T062827Z / 20261126T020902Z iot claim-certificate mTLS handshake, 20261114T165150Z iot CreateProvisioningClaim causes, 20261119T233847Z CreateProvisioningClaim claim lifetime) are about the claim certificate's TLS/lifetime behaviour, not the hook input's field values — here the mTLS session and the registration both succeeded.

## Evidence
Check iot__lambda.pre-provisioning-hook-overrides-shape-the-registered-thing [mismatch]:
  AssertionError: thing attributes ['claim'] do not carry the hook's overrides; label was 'hooked-fb8ba3beffb4ns', attribute keys ['cert', 'claim', 'label']
  Expected attributes: {'label': 'hooked-<reversed SerialNumber>', 'claim': <CreateProvisioningClaim certificateId>, 'cert': <new device certificateId>}.
  Actual: 'label' and 'cert' as expected; 'claim' != the claim certificate's id.

Check iot__lambda.pre-provisioning-hook-sees-register-thing-parameters [mismatch]:
  AssertionError: thing attributes [('hookClaim', 'c8f7bc74059cd6c1e69dd7328e4c8782073020a8d842392eb82cd50d7c684aea'), ('hookKeys', 'SerialNumber,Site'), ('hookSerial', 'a0375e1c2813-vedhpp-cvsx-laer2mis')] do not show the hook seeing the device's parameters (expected keys SerialNumber,Site and the reversed serial); claim id matched: False
  Expected: {'hookKeys': 'SerialNumber,Site', 'hookSerial': <reversed serial>, 'hookClaim': <certificateId of the certificate the device connected with>}.
  Actual: hookKeys and hookSerial correct; hookClaim a different 64-hex certificate id.

(The quoted serials, labels and 64-hex ids are per-run values that fill the template; the requirement is the identity claimCertificateId == the connecting claim certificate's id, and claimCertificateId != certificateId.)

## Steps to Reproduce
1. Create a Lambda hook whose handler returns {"allowProvisioning": true, "parameterOverrides": {"HookClaim": event.get("claimCertificateId", ""), "HookKeys": ",".join(sorted(event.get("parameters") or {})), "HookSerial": event["parameters"]["SerialNumber"][::-1]}}, and grant iot.amazonaws.com lambda:InvokeFunction on it with SourceArn of the provisioning template ARN.
2. iot CreateProvisioningTemplate with enabled=true, a provisioningRoleArn trusting iot.amazonaws.com with AWSIoTThingsRegistration, preProvisioningHook={targetArn: <hook arn>, payloadVersion: "2020-04-01"}, and a templateBody declaring Parameters SerialNumber/Site/HookKeys/HookSerial/HookClaim plus an AWS::IoT::Thing whose AttributePayload maps hookClaim->{"Ref": "HookClaim"} (and hookKeys/hookSerial likewise).
3. Mint the claim credential — either iot CreateProvisioningClaim(templateName=<template>) or iot CreateKeysAndCertificate(setAsActive=true) with a policy allowing Connect/Publish/Subscribe on $aws/certificates/create/* and $aws/provisioning-templates/<template>/provision/* — and record its certificateId as CLAIM_ID.
4. Connect over mutual TLS to the iot:Data-ATS endpoint with that claim certificate, publish {} to $aws/certificates/create/json and take certificateOwnershipToken and certificateId (NEW_ID) from the accepted reply.
5. Publish {"certificateOwnershipToken": <token>, "parameters": {"SerialNumber": <serial>, "Site": "plant-7"}} to $aws/provisioning-templates/<template>/provision/json and wait for .../accepted.
6. iot DescribeThing on the registered thing and read attributes: hookClaim must equal CLAIM_ID (and must NOT equal NEW_ID). Observed: hookClaim is a 64-hex id other than CLAIM_ID while hookKeys and hookSerial are correct.
