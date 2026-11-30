Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-function-url-cors-expose-headers-count-and-origin-length-bounds
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-function-url-cors-expose-headers-count-and-origin-length-bounds lambda-update-function-configuration-durable-execution-timeout-bounds lambda-create-code-signing-config-allowed-publishers-count-bound update-esm-batch-size-range-on-standard-queue
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|UpdateFunctionUrlConfig|2xx->2xx|$.Cors.ExposeHeaders[*]
Issue-Key: lambda|GetFunctionUrlConfig|2xx->2xx|$.Cors.ExposeHeaders[*]
Issue-Key: lambda|UpdateFunctionConfiguration|2xx->2xx|$.LoggingConfig.ApplicationLogLevel
Issue-Key: lambda|UpdateFunctionConfiguration|2xx->2xx|$.LoggingConfig.LogFormat
Issue-Key: lambda|UpdateFunctionConfiguration|2xx->2xx|$.LoggingConfig.SystemLogLevel
Issue-Key: lambda|UpdateFunctionConfiguration|2xx->2xx|$.Timeout
Issue-Key: lambda|GetFunctionConfiguration|2xx->2xx|$.LoggingConfig.ApplicationLogLevel
Issue-Key: lambda|GetFunctionConfiguration|2xx->2xx|$.LoggingConfig.LogFormat
Issue-Key: lambda|GetFunctionConfiguration|2xx->2xx|$.LoggingConfig.SystemLogLevel
Issue-Key: lambda|GetFunctionConfiguration|2xx->2xx|$.Timeout
Issue-Key: lambda|GetCodeSigningConfig|2xx->2xx|$.CodeSigningConfig.AllowedPublishers.SigningProfileVersionArns[*]
Issue-Key: lambda|UpdateEventSourceMapping|2xx->2xx|$.State
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda mutations are normalized or silently dropped instead of being stored as sent (6 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateFunctionUrlConfig

## Description
Six clusters show successful mutations whose stored result is not what the request asked for: a list is case-folded on the way into state, two configuration members are ignored, a list AWS collapses is stored with every duplicate, and an event-source-mapping state transition reports the wrong value. In every case the status is the expected 2xx -- only the persisted/served content diverges, which is why these do not surface as refusals.

Cause 1 of 6: UpdateFunctionUrlConfig alters the case of Cors.ExposeHeaders entries.
AWS: Smithy -- Cors.ExposeHeaders is a HeadersList with @length max 100 and no normalization trait; AWS stores and returns the header names exactly as sent (the recordings expect the lowercase names the request sent).
Emulator: returns each entry title-cased (first letter and each post-hyphen letter capitalized), for all 100 entries.
Why: CORS expose-header names are compared case-insensitively by browsers but a client that reads its configuration back to diff it against the desired state sees 100 spurious differences and re-applies the config forever. Any config-management loop over function URLs never converges.
Fix: the function-URL CORS state record / UpdateFunctionUrlConfig serializer -- store and emit ExposeHeaders verbatim, without case normalization.
Traces: lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#7.

Cause 2 of 6: GetFunctionUrlConfig returns the same case-folded list.
AWS / Emulator / Why: as cause 1, on the read path.
Fix: the same state record; the read must not normalize either.
Traces: lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#8 (cluster also covers #task#11).

Cause 3 of 6: UpdateFunctionConfiguration ignores Timeout and LoggingConfig.
AWS: 200 with the updated configuration -- the recording shows Timeout taking the requested value and LoggingConfig carrying LogFormat 'JSON' with ApplicationLogLevel and SystemLogLevel both 'INFO'.
Emulator: answers 200 but Timeout keeps its previous value and LoggingConfig.LogFormat stays 'Text' with no ApplicationLogLevel / SystemLogLevel at all -- the requested members were accepted and discarded.
Why: a client that sets a function's timeout or switches it to structured JSON logging is told the update succeeded while nothing changed; the function keeps running with the old timeout and text logs.
Fix: UpdateFunctionConfiguration's handler -- apply Timeout and the LoggingConfig members (LogFormat, ApplicationLogLevel, SystemLogLevel) to the function's stored configuration.
Traces: lambda-update-function-configuration-durable-execution-timeout-bounds#task#4 (cluster also covers #task#9).

Cause 4 of 6: GetFunctionConfiguration serves the un-applied values.
AWS / Emulator / Why: as cause 3, on the read path -- Timeout and LoggingConfig read back as the pre-update values.
Fix: follows from cause 3.
Traces: lambda-update-function-configuration-durable-execution-timeout-bounds#task#5 (cluster also covers #task#8 and #task#10).

Cause 5 of 6: CreateCodeSigningConfig stores every duplicate in AllowedPublishers.SigningProfileVersionArns.
AWS: Smithy -- AllowedPublishers.SigningProfileVersionArns is required with @length min 1 max 20. Recorded behavior: when the request repeats one signing-profile-version ARN to fill the list, AWS stores a single entry -- the set is collapsed to its distinct members.
Emulator: the config reads back with all 20 copies of the same ARN.
Why: a client that enumerates the allowed publishers sees 20 publishers where AWS reports 1, and a client that then appends another distinct ARN hits the 20-entry ceiling that AWS would not have reached.
Fix: CreateCodeSigningConfig's handler/state -- collapse SigningProfileVersionArns to its distinct members before storing, and serve the collapsed list.
Traces: lambda-create-code-signing-config-allowed-publishers-count-bound#task#4 (observed on the GetCodeSigningConfig read of the created config).

Cause 6 of 6: UpdateEventSourceMapping reports State 'Updating' where AWS reports 'Disabled'.
AWS: recorded behavior only -- the 202 response to an UpdateEventSourceMapping on a mapping that is disabled carries State 'Disabled'; AWS does not interpose an 'Updating' state for this transition.
Emulator: State 'Updating'.
Why: a client that polls the mapping's state after an update waits for a transition out of 'Updating' that the recording shows never happens, or concludes the mapping is mid-change when AWS already reports its settled state.
Fix: the UpdateEventSourceMapping handler's state-machine -- report the mapping's settled state for this transition rather than a generic 'Updating'.
Traces: update-esm-batch-size-range-on-standard-queue#task#12.

## Evidence
Cause 1 (lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#7, UpdateFunctionUrlConfig): status 200==200; $.Cors.ExposeHeaders[0..99] each diverge, e.g. expected 'x-expose-000' got 'X-Expose-000', expected 'x-expose-024' got 'X-Expose-024' (all 100 indices listed in the cluster's divergence_key).

Cause 2 (#task#8, GetFunctionUrlConfig): identical set of 100 ExposeHeaders divergences. affected_count 2 (also #task#11).

Cause 3 (lambda-update-function-configuration-durable-execution-timeout-bounds#task#4, UpdateFunctionConfiguration): status 200==200; $.Timeout expected 600, got 900; $.LoggingConfig.LogFormat expected 'JSON', got 'Text'; $.LoggingConfig.ApplicationLogLevel missing (expected 'INFO'); $.LoggingConfig.SystemLogLevel missing (expected 'INFO'). affected_count 2.

Cause 4 (#task#5, GetFunctionConfiguration): identical divergence set (Timeout 600 vs 900, LogFormat JSON vs Text, ApplicationLogLevel/SystemLogLevel absent). affected_count 3.

Cause 5 (lambda-create-code-signing-config-allowed-publishers-count-bound#task#4, GetCodeSigningConfig): status 200==200; $.CodeSigningConfig.AllowedPublishers.SigningProfileVersionArns[1] through [19] all reported 'extra (expected None, got arn:aws:signer:us-west-2:000000000000:/signing-profiles/sim2real_probe_lambda_cscmax_6a03d2e2/0000000001)' -- i.e. AWS kept index [0] only. Smithy: AllowedPublishers.SigningProfileVersionArns @length min 1 max 20.

Cause 6 (update-esm-batch-size-range-on-standard-queue#task#12, UpdateEventSourceMapping): status 202==202; $.State expected 'Disabled', got 'Updating'.

Model citations: smithy_query query=shape on Cors, AllowedPublishers.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-2: replay fixture lambda-function-url-cors-expose-headers-count-and-origin-length-bounds. Step task#7 sends UpdateFunctionUrlConfig with 100 lowercase Cors.ExposeHeaders names; the response (and step task#8's GetFunctionUrlConfig) returns them title-cased.
3. Causes 3-4: replay fixture lambda-update-function-configuration-durable-execution-timeout-bounds. Step task#4 sends UpdateFunctionConfiguration with Timeout=600 and LoggingConfig {LogFormat: JSON, ApplicationLogLevel: INFO, SystemLogLevel: INFO}; the 200 response still reports Timeout 900 and LogFormat Text. Step task#5's GetFunctionConfiguration confirms nothing was stored.
4. Cause 5: replay fixture lambda-create-code-signing-config-allowed-publishers-count-bound. Create a config whose AllowedPublishers.SigningProfileVersionArns repeats one ARN 20 times, then read it back at step task#4 -- 20 entries instead of 1.
5. Cause 6: replay fixture update-esm-batch-size-range-on-standard-queue, step task#12 -- UpdateEventSourceMapping on a disabled mapping and inspect $.State.
