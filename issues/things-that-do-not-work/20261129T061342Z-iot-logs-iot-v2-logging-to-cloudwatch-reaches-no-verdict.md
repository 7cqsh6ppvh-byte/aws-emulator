Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot__logs.v2-logging-delivers-broker-entries-to-cloudwatch-and-disableall-stops-them
Issue-Key: iot__logs.v2-logging-delivers-broker-entries-to-cloudwatch-and-disableall-stops-them|run#47|Timeout|time.sleep(5)
Issue-Commit: cf822c779cbc68a1097c912336fa29a1d47743fc

# IoT V2 logging to CloudWatch reaches no verdict: the broker-session leg never completes and no AWSIotLogsV2 entry is delivered

> _Note: this issue was identified against the code base at commit `cf822c779cbc68a1097c912336fa29a1d47743fc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetV2LoggingOptions

## Description
One net-new cause, grounded in the single failing check of the `iot__logs` group. Note: this check is NOT marked OWNED or ALREADY FILED by the replay report, so it is filed here. Two open issues describe a neighbouring symptom on the `iot` service — 20261122T200530Z-iot-the-iot-data-ats-mqtt-broker-never.md and 20261110T222008Z-iot-the-published-data-plane-address-serves-no.md — and this cause may share the broker leg with them, but neither carries this check's replay key and neither covers the CloudWatch delivery half described below.

Cause 1 of 1: IoT V2 logging never produces broker session entries in CloudWatch Logs, and the end-to-end flow stalls instead of reaching any verdict. Failing check: iot__logs.v2-logging-delivers-broker-entries-to-cloudwatch-and-disableall-stops-them.

AWS: Smithy: iot#SetV2LoggingOptions (POST /v2LoggingOptions; members roleArn (AwsArn), defaultLogLevel (LogLevel: DEBUG|DISABLED|ERROR|INFO|WARN), disableAllLogs (required, default false), eventConfigurations; errors InternalException 500, InvalidRequestException 400, ServiceUnavailableException 503) and iot#GetV2LoggingOptions (reports roleArn/defaultLogLevel/disableAllLogs/eventConfigurations; error NotConfiguredException 404 "The resource is not configured" when an account never set them). The delivery behaviour itself is recorded behavior only — the model does not describe it: once an account has V2 logging configured with a role that can write to CloudWatch Logs and disableAllLogs=false, the message broker delivers one JSON entry per session event into the account-owned log group `AWSIotLogsV2`, readable with logs#FilterLogEvents against that group. Each entry carries at least `eventType` (e.g. `Connect`), `clientId` (the MQTT client id of the session, taken from the CONNECT packet), `principalId` (the authenticating certificate's id, taken from the mTLS handshake), `status` (`Success` for a session that did connect) and, for a publish, `topicName` (the topic from the PUBLISH packet). Setting disableAllLogs=true stops delivery for subsequent sessions while leaving the role and level untouched, and setting it back to false resumes delivery for an identical session. Every quoted field name and the group name `AWSIotLogsV2` are fixed text; the client ids, certificate ids, topic names and timestamps in any one recording are values taken from the request and the emulator's state and are not part of the requirement.

Emulator: the flow makes no progress to a verdict. The replay reports, for this check, only `Error: Check timed out after 60.0s` — no HTTP status, error code or body was produced for the leg that stalled. The check's sequence is: SetV2LoggingOptions(roleArn, defaultLogLevel=DEBUG, disableAllLogs=false) -> GetV2LoggingOptions readback -> DescribeEndpoint(endpointType=iot:Data-ATS) -> a mutual-TLS MQTT 3.1.1 session on port 8883 of the announced address (CONNECT + PUBLISH qos 1) -> logs#FilterLogEvents on `AWSIotLogsV2` filtering for the client id. The control-plane halves exist in the checkout (set/get of the options are implemented and the set installs a session-logging sink), so the stall is in the remainder: the broker session at the address the emulator itself announced for iot:Data-ATS, and/or the delivery of that session's events into `AWSIotLogsV2`. No `AWSIotLogsV2` entry naming the session's clientId with eventType `Connect`, status `Success` and principalId equal to the authenticating certificate id was ever observed, and no publish entry naming the published topic was observed.

Why: a client that relies on IoT V2 logging to audit device sessions gets nothing. Operators and compliance tooling read `AWSIotLogsV2` to prove which certificate connected under which client id and which topics it published to, and to prove that disableAllLogs=true actually silences that stream. Against this emulator the stream is empty and the call path hangs rather than answering, so a caller cannot distinguish "logging is off" from "logging is broken", and any client that blocks waiting for its own session's entry blocks indefinitely.

Fix: the IoT service's V2-logging delivery path — the broker-session logging sink installed by SetV2LoggingOptions and the writer that emits session events into the account's CloudWatch Logs group — together with the MQTT listener serving the iot:Data-ATS address DescribeEndpoint announces, which must complete a mutual-TLS CONNECT/PUBLISH for a session to be loggable at all. The handler, its state module and the broker listener it installs into are the components; no change is needed in the Set/Get option readback, which already records and reports the options.

Traces: iot__logs.v2-logging-delivers-broker-entries-to-cloudwatch-and-disableall-stops-them (the only failing check in the `iot__logs` group; verdict `mismatch`, detail `Check timed out after 60.0s`).

## Evidence
Expected (AWS): after SetV2LoggingOptions(roleArn=<role>, defaultLogLevel=DEBUG, disableAllLogs=false) and a mutual-TLS MQTT session, logs#FilterLogEvents(logGroupName="AWSIotLogsV2", filterPattern='"<clientId>"') returns JSON entries including one with eventType="Connect", clientId=<the session's client id>, status="Success", principalId=<the authenticating certificate's id>, and one with topicName=<the published topic>. With disableAllLogs=true a fresh session yields no entries; with it back to false an identical session yields a Connect entry again.

Actual (emulator): the check produced no verdict at all — replay detail: `Error: Check timed out after 60.0s`. No status code, error code or message was returned by the stalled leg. No AWSIotLogsV2 entry for the session was observed. The stalling legs are the mutual-TLS MQTT session on port 8883 of the announced iot:Data-ATS address and/or the delivery of broker session events into AWSIotLogsV2; SetV2LoggingOptions and GetV2LoggingOptions themselves do answer and do record/report the options.

## Steps to Reproduce
1. iot SetV2LoggingOptions with roleArn=<an IAM role trusted by iot.amazonaws.com with the AWSIoTLogging policy>, defaultLogLevel="DEBUG", disableAllLogs=false -> 200.
2. iot GetV2LoggingOptions -> confirms roleArn, defaultLogLevel="DEBUG", disableAllLogs=false.
3. iot DescribeEndpoint(endpointType="iot:Data-ATS") -> take endpointAddress.
4. iot CreatePolicy (Allow iot:Connect/Publish/Subscribe/Receive on *), CreateKeysAndCertificate(setAsActive=true), AttachPolicy(target=<certificateArn>).
5. Open a mutual-TLS MQTT 3.1.1 session to <endpointAddress>:8883 with that certificate and key, client id C; publish once at qos 1 to topic T; disconnect.
6. logs FilterLogEvents(logGroupName="AWSIotLogsV2", startTime=<just before step 5>, filterPattern='"C"') -> expect a Connect entry (clientId=C, status="Success", principalId=<certificate id>) and an entry with topicName=T. Observed: the flow never completes and no such entries appear.
7. iot SetV2LoggingOptions(..., disableAllLogs=true); repeat step 5 with a new client id -> expect no entries. Then set disableAllLogs=false and repeat step 5 -> expect a Connect entry again.
