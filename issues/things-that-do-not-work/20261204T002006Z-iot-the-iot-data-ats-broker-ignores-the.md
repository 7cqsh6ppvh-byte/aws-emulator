Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.mqtt-connect-with-a-client-id-other-than-the-attached-thing-name-is-rejected
Issue-Shape-Id: com.amazonaws.iot#AWSIotService
Issue-Key: iot.mqtt-connect-with-a-client-id-other-than-the-attached-thing-name-is-rejected|run#26|AssertionError|assert not _accepted(outcome), (
Issue-Commit: bf19301c4bf4e5256e08149d467bc403a2a27f94

# iot: the iot:Data-ATS broker ignores the thing policy variable ${iot:Connection.Thing.ThingName} — a CONNECT whose client ID is NOT the certificate's attached thing name is accepted with CONNACK rc=0

> _Note: this issue was identified against the code base at commit `bf19301c4bf4e5256e08149d467bc403a2a27f94`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
MQTT CONNECT authorization on iot:Data-ATS (port 8883) with a thing policy variable in the iot:Connect resource ARN

## Description
Cause 1 of 1: the MQTT broker does not resolve thing policy variables, so an iot:Connect grant scoped to client/${iot:Connection.Thing.ThingName} admits ANY client ID.

AWS: recorded behavior only — the MQTT data plane is not in the Smithy model; the control plane that sets this up is (Smithy: CreatePolicy(policyName, policyDocument), AttachPolicy(policyName, target), AttachThingPrincipal PUT /things/{thingName}/principals with principal in the x-amzn-principal header, ListThingPrincipals, and TestAuthorization POST /test-authorization, which exists to pre-compute exactly these allow/deny decisions from principal + clientId + authInfos). AWS IoT resolves thing policy variables at connection time from the thing attached to the presenting certificate: a policy whose Allow of iot:Connect names Resource arn:aws:iot:<region>:<account>:client/${iot:Connection.Thing.ThingName} admits a CONNECT only when the CONNECT packet's client ID equals the name of the thing attached to that certificate (the one ListThingPrincipals reports). Any other client ID on the same certificate is refused — AWS closes the TLS/TCP transport during the handshake without a CONNACK, or answers CONNACK return code 5 (not authorised) — and the refusal does not disturb the certificate: the thing-named CONNECT keeps succeeding afterwards. The region, account id, thing name and client ID are values from the request and the emulator's state; the requirement is the substitution-and-scoping rule, not any one recorded name.

Emulator: with the thing created, the policy attached to the certificate and the certificate attached to the thing (ListThingPrincipals returned exactly that certificate ARN, and the thing-named CONNECT was accepted as the check's positive control), three consecutive CONNECTs presenting the SAME certificate with client ID "<thingName>-other" were all accepted: `AssertionError: CONNECT with client ID 'sim2real-thingvar-624254da2c72-other', not the attached thing's name, was accepted: [{'rc': 0, 'closed': False, 'error': None}, {'rc': 0, 'closed': False, 'error': None}, {'rc': 0, 'closed': False, 'error': None}]`. So the broker neither substituted the ${iot:Connection.Thing.ThingName} variable nor compared the resulting client ARN with the CONNECT client ID; it returned CONNACK rc=0 with no close and no error instead of dropping the transport (rc None) or answering CONNACK 5.

Related but NOT covering this: open issue 20261122T200530Z-iot-the-iot-data-ats-mqtt-broker-never.md, whose Cause 3 covers a LITERAL client ARN in the iot:Connect resource. This check is not marked OWNED or ALREADY FILED by the suite; the missing piece here is the thing-policy-variable resolution path (certificate -> attached thing -> ${iot:Connection.Thing.ThingName}), which is a separate evaluation step from a literal-ARN match and is exercised with a policy document AWS documents at https://docs.aws.amazon.com/iot/latest/developerguide/thing-policy-variables.html.

Why: thing policy variables are the standard way to write ONE device policy for a whole fleet while pinning each credential to its own device identity. Against the emulator that pin does nothing: one device's certificate can connect under any other device's client ID, so impersonation defects in firmware, in provisioning templates or in a fleet policy pass every test, and a least-privilege review validated on the emulator is meaningless. A client also cannot tell an authorized session from an unauthorized one, because both end in CONNACK rc=0.

Fix: the iot:Data-ATS broker's CONNECT handler, in its authorization step — it must resolve the presented mTLS certificate to its attached policies AND to its attached thing (the AttachThingPrincipal state), expand the thing policy variables (${iot:Connection.Thing.ThingName}, and the same resolver's siblings ${iot:Connection.Thing.ThingTypeName} / ${iot:Connection.Thing.Attributes[...]} / ${iot:ClientId}) in each statement's Resource before matching, and on deny close the transport without a CONNACK (or answer CONNACK 5) rather than admitting the session. A certificate with no attached thing must resolve the variable to no value and therefore match nothing.

Traces: iot.mqtt-connect-with-a-client-id-other-than-the-attached-thing-name-is-rejected.

## Evidence
Suite: 317/380 passed. One failing check under the report heading `### iot`, marked neither ALREADY FILED nor OWNED:

[mismatch] iot.mqtt-connect-with-a-client-id-other-than-the-attached-thing-name-is-rejected (check line 173)
  Setup: CreateThing(<thing>); CreatePolicy with Statement [{Effect: Allow, Action: "iot:Connect", Resource: "arn:aws:iot:<region>:<account>:client/${iot:Connection.Thing.ThingName}"}]; CreateKeysAndCertificate(setAsActive=true); AttachPolicy(policy, certArn); AttachThingPrincipal(thing, certArn). ListThingPrincipals(thing) == [certArn] (asserted, passed). CONNECT with client ID == <thing> accepted, CONNACK rc=0 (positive control, passed) — so the policy and the attachment were in force at the broker.
  Expected: each of 3 CONNECTs with client ID "<thing>-other" refused — rc in (None, 5) together with a transport close or an error — and the thing-named CONNECT still accepted afterwards.
  Actual: `AssertionError: CONNECT with client ID 'sim2real-thingvar-624254da2c72-other', not the attached thing's name, was accepted: [{'rc': 0, 'closed': False, 'error': None}, {'rc': 0, 'closed': False, 'error': None}, {'rc': 0, 'closed': False, 'error': None}]`

Note on per-run values: the generated thing name, the region and the account id in the resource ARN are per-run values filling the message/ARN templates; the requirement is that the client ID must equal the attached thing's name and that any other client ID is refused.

## Steps to Reproduce
1. Clone the repo and run the behavioral suite (run_behavioral_suite): iot.mqtt-connect-with-a-client-id-other-than-the-attached-thing-name-is-rejected fails as shown.
2. Manually, against the emulator's iot endpoint:
   a. CreateThing(thingName=T).
   b. CreatePolicy(policyName=P, policyDocument={"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"iot:Connect","Resource":"arn:aws:iot:<region>:<account>:client/${iot:Connection.Thing.ThingName}"}]}).
   c. cert = CreateKeysAndCertificate(setAsActive=true); AttachPolicy(policyName=P, target=cert.certificateArn); AttachThingPrincipal(thingName=T, principal=cert.certificateArn). Confirm ListThingPrincipals(thingName=T) == [cert.certificateArn].
   d. DescribeEndpoint(endpointType="iot:Data-ATS") and open a mutual-TLS MQTT 3.1.1 session to that host on port 8883 with cert.certificatePem / cert.keyPair.PrivateKey, client_id=T: CONNACK rc=0 (correct).
   e. Repeat the CONNECT with client_id=T+"-other" on the same certificate: the emulator answers CONNACK rc=0 and keeps the session open. AWS closes the transport without a CONNACK (or answers CONNACK 5, not authorised). Repeating it 3 times shows it is not propagation lag.
   f. CONNECT again with client_id=T: still accepted (unchanged on both sides).
