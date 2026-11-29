Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.indexing-configuration-enforced-thing-connectivity
Issue-Shape-Id: com.amazonaws.iot#AWSIotService
Issue-Key: iot.indexing-configuration-enforced-thing-connectivity|run#15|AssertionError|assert message == (
Issue-Commit: da2975cde305cc29851a838d9ff131fdc048420b

# iot GetThingConnectivityData's connectivity-indexing-disabled InvalidRequestException message is truncated — it omits AWS's "and wait for the index to become active" clause

> _Note: this issue was identified against the code base at commit `da2975cde305cc29851a838d9ff131fdc048420b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetThingConnectivityData

## Description
Cause 1 of 1: the message of the InvalidRequestException GetThingConnectivityData raises while the account's thing index carries no connectivity data is short of AWS's wording. Failing check: iot.indexing-configuration-enforced-thing-connectivity.

AWS: Smithy (services/service-com-amazonaws-iot-awsiotservice/smithy-model/com-amazonaws-iot-awsiotservice.json) models GetThingConnectivityData POST /things/{thingName}/connectivity-data with errors IndexNotReadyException (400), InvalidRequestException (400, "The request is not valid"), ResourceNotFoundException (404), UnauthorizedException (401), ThrottlingException (400), ServiceUnavailableException (503), InternalFailureException (500). The model does not state the message text, so the requirement is recorded behavior only: with thingIndexingMode=REGISTRY and thingConnectivityIndexingMode=OFF, and the AWS_Things index settled to ACTIVE, AWS refuses the read with HTTP 400, error code InvalidRequestException and message
  "connectivity indexing has not been enabled on AWS_Things index. Please update your indexing configuration and wait for the index to become active."
Fixed text of that error class: "connectivity indexing has not been enabled on " … " index. Please update your indexing configuration and wait for the index to become active." The ONE variable part is the fleet index the read is served from, taken from service state (the thing index, named AWS_Things); nothing in the message comes from the request or from a per-run value.

Emulator: the status (400) and the error code (InvalidRequestException) are right, but the message stops one clause early:
  "connectivity indexing has not been enabled on AWS_Things index. Please update your indexing configuration."
The trailing " and wait for the index to become active" is missing and the sentence is terminated after "configuration". The text is built by crate::state::connectivity_indexing_disabled_message and is literally formatted without that clause.

Why: a client that matches on this refusal's message — the documented instruction telling an operator that enabling connectivity indexing is not enough, the index must also finish rebuilding before the read answers — does not see it. A caller distinguishing "turn the mode on" from "turn the mode on and wait" (the exact contrast this operation's two 400s draw with IndexNotReadyException) is mis-informed, and assertions or log scrapers keyed on AWS's sentence do not match.

Fix: the IoT service's refusal-message helper for this precondition — the connectivity-indexing-disabled message builder shared by the connectivity read path, not the GetThingConnectivityData handler's control flow, which already picks the correct class and status.

Traces: failing check iot.indexing-configuration-enforced-thing-connectivity (step 1: connectivity indexing forced OFF, AWS_Things ACTIVE, then GetThingConnectivityData). Code citations: services/service-com-amazonaws-iot-awsiotservice/src/state/thing_connectivity.rs lines 91-96 (connectivity_indexing_disabled_message) and services/service-com-amazonaws-iot-awsiotservice/src/ops/get_thing_connectivity_data.rs lines 208-217 (the raise site).

## Evidence
Check: iot.indexing-configuration-enforced-thing-connectivity
AssertionError raised at check_iot_indexing_configuration_enforced_thing_connectivity.py line 67 on the message assertion.

Request: GetThingConnectivityData(thingName=<a registered thing>) after UpdateIndexingConfiguration{thingIndexingMode: REGISTRY, thingConnectivityIndexingMode: OFF} and after DescribeIndex(AWS_Things).indexStatus == ACTIVE.

Expected (AWS): HTTP 400, code InvalidRequestException, Message:
  "connectivity indexing has not been enabled on AWS_Things index. Please update your indexing configuration and wait for the index to become active."

Actual (emulator): HTTP 400, code InvalidRequestException (correct), Message:
  "connectivity indexing has not been enabled on AWS_Things index. Please update your indexing configuration."

Diverging part: the omitted fixed clause " and wait for the index to become active" (the period is placed after "configuration" instead). The index name ("AWS_Things") is the only variable part of the template and it matches.

Source: services/service-com-amazonaws-iot-awsiotservice/src/state/thing_connectivity.rs:91-96 formats the text without that clause; the handler raises it at services/service-com-amazonaws-iot-awsiotservice/src/ops/get_thing_connectivity_data.rs:208-217.

## Steps to Reproduce
1. iot.create_thing(thingName=<name>)
2. iot.update_indexing_configuration(thingIndexingConfiguration={"thingIndexingMode": "REGISTRY", "thingConnectivityIndexingMode": "OFF"})
3. Poll iot.get_indexing_configuration() until thingConnectivityIndexingMode == "OFF", then poll iot.describe_index(indexName="AWS_Things") until indexStatus == "ACTIVE".
4. Call iot.get_thing_connectivity_data(thingName=<name>) and read the ClientError's Error.Code and Error.Message.
5. Code is InvalidRequestException (correct) but the message ends at "...Please update your indexing configuration." instead of "...Please update your indexing configuration and wait for the index to become active."

Replay: run the behavioral check iot.indexing-configuration-enforced-thing-connectivity.
