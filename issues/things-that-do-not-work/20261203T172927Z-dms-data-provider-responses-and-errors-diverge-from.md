Issue-Source: trace-sweep-divergence
Issue-Trace: data-provider-lifecycle
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: data-provider-lifecycle
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: dms|CreateDataProvider|2xx->2xx|$.DataProvider.DataProviderCreationTime
Issue-Key: dms|CreateDataProvider|2xx->2xx|$.DataProvider.Settings.PostgreSqlSettings.SslMode
Issue-Key: dms|DescribeDataProviders|2xx->2xx|$.DataProviders[*].DataProviderCreationTime
Issue-Key: dms|DescribeDataProviders|2xx->2xx|$.DataProviders[*].Settings.PostgreSqlSettings.SslMode
Issue-Key: dms|CreateDataProvider|4xx->4xx|$.__type
Issue-Key: dms|CreateDataProvider|4xx->4xx|$.message
Issue-Key: dms|DescribeDataProviders|4xx->2xx|$.__type
Issue-Key: dms|DescribeDataProviders|4xx->2xx|$.message
Issue-Key: dms|DescribeDataProviders|4xx->2xx|status
Issue-Commit: 802e2c473751c76f375b919e6ba07eb0cf1c3a37

# dms data provider responses and errors diverge from AWS

> _Note: this issue was identified against the code base at commit `802e2c473751c76f375b919e6ba07eb0cf1c3a37`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDataProvider

## Description
The emulator's DMS data-provider surface diverges from AWS in five distinct ways: DataProviderCreationTime is serialized in the wrong wire form, the PostgreSQL settings default for SslMode is dropped from the response, both faults repeat on the describe (read) path, the duplicate-identifier rejection uses the wrong error shape and message, and a filtered describe that matches nothing returns success instead of the modeled not-found fault. This issue bundles FIVE causes; all five must be fixed before closing.

Cause 1 of 5: CreateDataProvider serializes DataProviderCreationTime as an epoch number instead of an ISO-8601 date-time string.
AWS: Smithy model services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101 — shape DataProvider, member DataProviderCreationTime targets Iso8601DateTime and carries @timestampFormat("date-time"), so despite the service's awsJson1_1 epoch-seconds default this member goes on the wire as an RFC3339/ISO-8601 string; the recorded AWS response carries a shape-asserted string there.
Emulator: returns $.DataProvider.DataProviderCreationTime as a bare JSON number of epoch seconds with a fractional part (the recorded run showed 1796318832.168 — that run's clock value, not a requirement; the requirement is the ISO-8601 string form of the creation instant).
Why: SDK clients deserialize this member with a date-time parser because the model pins @timestampFormat date-time, so a bare number either fails to parse or yields a nonsense instant; callers cannot read when the data provider was created and anything that renders or compares creation time breaks.
Fix: the DMS CreateDataProvider response serializer, or the shared timestamp serialization for members targeting Iso8601DateTime — honor the member's @timestampFormat("date-time") instead of falling back to the protocol's epoch default.
Traces: data-provider-lifecycle#task#1.

Cause 2 of 5: CreateDataProvider omits the defaulted SslMode from the returned PostgreSQL data-provider settings.
AWS: Smithy model shape PostgreSqlDataProviderSettings, member SslMode targets the DmsSslModeValue enum and is documented "The SSL mode used to connect to the PostgreSQL data provider. The default value is none." The recorded AWS response for a CreateDataProvider request whose PostgreSqlSettings omit SslMode echoes the settings back with SslMode populated with that default value, i.e. "none".
Emulator: the member is absent from $.DataProvider.Settings.PostgreSqlSettings — the echoed settings carry only what the request supplied, so a caller that omitted SslMode never learns which mode the provider actually uses.
Why: a client reads the create response as the authoritative stored configuration; with SslMode absent it cannot tell whether SSL is in effect, and round-tripping the returned settings into a subsequent Modify call silently drops the field. Code that switches on the enum hits a null/None where AWS always returns a value.
Fix: the CreateDataProvider handler's settings normalization / data-provider state construction — apply the modeled default ("none") to PostgreSqlDataProviderSettings.SslMode when the request omits it, and store it so later reads report the same value.
Traces: data-provider-lifecycle#task#1.

Cause 3 of 5: DescribeDataProviders repeats both serialization faults on the read path.
AWS: DescribeDataProviders output member DataProviders is a DataProviderList of the same DataProvider shape, so $.DataProviders[*].DataProviderCreationTime is an ISO-8601 date-time string and $.DataProviders[*].Settings.PostgreSqlSettings.SslMode carries the stored (defaulted) enum value "none".
Emulator: returns $.DataProviders[0].DataProviderCreationTime as an epoch-seconds number (recorded run: 1796318832.168 — a per-run clock value, not part of the requirement) and omits $.DataProviders[0].Settings.PostgreSqlSettings.SslMode entirely.
Why: describe is where clients normally observe these fields, so a fix applied only to the create path leaves listing still diverging; inventory/diff tooling sees an unparsable timestamp and a missing SSL mode on every data provider.
Fix: the DescribeDataProviders response serializer — better, the shared DataProvider structure serializer plus the stored-state defaulting from Cause 2, so both paths agree.
Traces: data-provider-lifecycle#task#2.

Cause 4 of 5: CreateDataProvider with an already-used identifier raises the wrong error shape and message.
AWS: recorded behavior only for the error selection — the model binds ResourceAlreadyExistsFault (client, httpError 400) to CreateDataProvider, but the recorded AWS response for a duplicate data-provider identifier is HTTP 400 with __type "InvalidParameterValueException" and message "A data provider with the identifier <identifier> already exists. Enter a different identifier." The fixed text is "A data provider with the identifier " ... " already exists. Enter a different identifier."; the single variable part is the identifier taken verbatim from the request's DataProviderName.
Emulator: HTTP 400 (status matches) with __type "ResourceAlreadyExistsFault" and a state-derived message of the form "data provider <name> already exists as <arn>" (recorded run: "data provider sim2real-probe-dms-dp-e62468ead4 already exists as arn:aws:dms:us-west-2:000000000000:data-provider:MR30ONF7T9CPLBNOPUIGEFF03J" — the name and ARN are per-run values; the defect is the error code and the wording, not those values).
Why: clients branch on the error code, and create-if-absent / retry wrappers match InvalidParameterValueException for the identifier-collision case; receiving ResourceAlreadyExistsFault sends them down a different branch or into an unhandled-error path, and the non-AWS message text breaks assertions and user-facing surfacing. Leaking an internal ARN in the message is also not AWS behavior.
Fix: the CreateDataProvider handler's duplicate-identifier validation — emit InvalidParameterValueException with AWS's message template, interpolating only the requested DataProviderName, instead of constructing a ResourceAlreadyExistsFault from emulator state.
Traces: data-provider-lifecycle#task#4.

Cause 5 of 5: DescribeDataProviders returns 200 with an empty list when the filters match nothing, instead of the modeled not-found fault.
AWS: the Smithy model binds ResourceNotFoundFault (errorKind client, httpError 400) to DescribeDataProviders; the recorded AWS response for a filter that selects no data provider is HTTP 400 with __type "ResourceNotFoundFault" and message "DMS can't find Data Providers that match the provided filters. Change the filter values, and try again." — all fixed text, with no per-request values interpolated.
Emulator: HTTP 200 with no __type and no message (an empty/absent DataProviders result).
Why: a client that deletes a data provider and then asserts it is gone, or that resolves a provider by filter, relies on the 400 ResourceNotFoundFault to detect absence; a 200 with an empty list reads as "lookup succeeded", so absence checks silently pass and error-handling paths are never exercised.
Fix: the DescribeDataProviders handler's filter resolution — when a filter is supplied and selects no data provider, raise ResourceNotFoundFault (400) with AWS's message instead of returning an empty success body.
Traces: data-provider-lifecycle#task#7 (same cause also at data-provider-lifecycle#task#9).

Note: the open issue 20261201T202847Z-dms-instance-profile-responses-and-errors-diverge-from.md owns the structurally analogous instance-profile divergences (same timestamp form, same duplicate-name error shape, same empty-filter-returns-200 behavior) and the fix likely shares code, but it does not cover the data-provider operations and its replay key does not exercise them, so these causes are filed here.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200, data listener accepting):

Cause 1 — data-provider-lifecycle#task#1, CreateDataProvider, expected 200 / actual 200:
  $.DataProvider.DataProviderCreationTime: value_mismatch (expected ISO-8601 date-time string [shape-asserted], got 1796318832.168)

Cause 2 — data-provider-lifecycle#task#1, CreateDataProvider, expected 200 / actual 200:
  $.DataProvider.Settings.PostgreSqlSettings.SslMode: missing (expected 'none', got None)

Cause 3 — data-provider-lifecycle#task#2, DescribeDataProviders, expected 200 / actual 200:
  $.DataProviders[0].DataProviderCreationTime: value_mismatch (expected ISO-8601 date-time string [shape-asserted], got 1796318832.168)
  $.DataProviders[0].Settings.PostgreSqlSettings.SslMode: missing (expected 'none', got None)

Cause 4 — data-provider-lifecycle#task#4, CreateDataProvider, expected 400 / actual 400:
  $.__type: expected 'InvalidParameterValueException', got 'ResourceAlreadyExistsFault'
  $.message: expected 'A data provider with the identifier <DataProviderName> already exists. Enter a different identifier.', got 'data provider <name> already exists as <arn>'

Cause 5 — data-provider-lifecycle#task#7 (also task#9), DescribeDataProviders:
  status: expected 400, got 200
  $.__type: expected 'ResourceNotFoundFault', got None
  $.message: expected "DMS can't find Data Providers that match the provided filters. Change the filter values, and try again.", got None

Model evidence (services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json):
  DataProvider.DataProviderCreationTime -> Iso8601DateTime, @timestampFormat "date-time"
  PostgreSqlDataProviderSettings.SslMode -> DmsSslModeValue, doc "The default value is none."
  DescribeDataProviders errors: AccessDeniedFault, FailedDependencyFault, ResourceNotFoundFault (client, 400)
  CreateDataProvider errors: AccessDeniedFault, FailedDependencyFault, ResourceAlreadyExistsFault, ResourceQuotaExceededFault (AWS answers the duplicate-identifier case with InvalidParameterValueException)

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture data-provider-lifecycle from trace set simparity-wire-aws-v1.
2. Cause 1 & 2: step task#1 — CreateDataProvider with Engine=postgres and Settings.PostgreSqlSettings supplying ServerName/Port/DatabaseName but NOT SslMode. Inspect $.DataProvider.DataProviderCreationTime: it is a JSON epoch number instead of an ISO-8601 date-time string. Inspect $.DataProvider.Settings.PostgreSqlSettings.SslMode: it is absent instead of 'none'.
3. Cause 3: step task#2 — DescribeDataProviders. $.DataProviders[0].DataProviderCreationTime has the same epoch-number form and $.DataProviders[0].Settings.PostgreSqlSettings.SslMode is still absent.
4. Cause 4: step task#4 — CreateDataProvider again with the SAME DataProviderName. The emulator answers 400 ResourceAlreadyExistsFault with a state-derived message naming the existing ARN; AWS answers 400 InvalidParameterValueException with "A data provider with the identifier <DataProviderName> already exists. Enter a different identifier."
5. Cause 5: steps task#7 and task#9 — DescribeDataProviders with a Filters entry selecting a data provider that does not exist (e.g. after deletion). The emulator answers 200 with an empty result; AWS answers 400 ResourceNotFoundFault with "DMS can't find Data Providers that match the provided filters. Change the filter values, and try again."
