Issue-Source: trace-sweep-divergence
Issue-Trace: redshift-serverless-get-credentials-input-validation
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: redshift-serverless-get-credentials-input-validation
Issue-Shape-Id: com.amazonaws.redshiftserverless#RedshiftServerless
Issue-Key: redshift-serverless|GetCredentials|2xx->2xx|$.expiration
Issue-Key: redshift-serverless|GetCredentials|2xx->2xx|$.nextRefreshTime
Issue-Key: redshift-serverless|GetCredentials|4xx->2xx|$.__type
Issue-Key: redshift-serverless|GetCredentials|4xx->2xx|$.message
Issue-Key: redshift-serverless|GetCredentials|4xx->2xx|status
Issue-Commit: de2dd96964dec2227bf1798c3b33c52bb7e2ac89

# redshift-serverless GetCredentials: unvalidated dbName and non-conforming response timestamps

> _Note: this issue was identified against the code base at commit `de2dd96964dec2227bf1798c3b33c52bb7e2ac89`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCredentials

## Description
GetCredentials answers the request-shaping half of its contract wrongly in two independent ways: the two Timestamp members of its success response are not the values AWS puts on the wire, and the documented character/first-character rule on `dbName` is never applied, so a request AWS refuses is served credentials. 2 causes, both in service `redshift-serverless`, operation `GetCredentials`.

Cause 1 of 2: the GetCredentialsResponse timestamps do not conform to the recorded shape, and `nextRefreshTime` is never a future instant.
AWS: Smithy (services/service-com-amazonaws-redshiftserverless-redshiftserverless/smithy-model/com-amazonaws-redshiftserverless-redshiftserverless.json) — service RedshiftServerless, protocol awsJson1_1; GetCredentialsResponse$expiration and GetCredentialsResponse$nextRefreshTime both target `Timestamp` with no @timestampFormat override, so each is serialized as an epoch-seconds number. The model documents expiration as "The date and time the password in DbPassword expires" and nextRefreshTime as "The date and time of when the DbUser and DbPassword authorization refreshes". The recorded success response carries both members at whole-second epoch resolution; the replay asserts them by shape rather than by literal value (they are per-run instants), and that shape assertion is what fails. Hypothesis: AWS reports nextRefreshTime as the instant at which the authorization will next refresh — an instant AFTER the response is produced — whereas the emulator reports an instant that has already passed; the recording states only the shape of the two members, not this ordering, so the ordering is labelled a hypothesis and the shape divergence is the asserted fact.
Emulator: both members come back as fractional epoch-second floats carrying sub-second precision, e.g. $.expiration = 1796167173.5980637 and $.nextRefreshTime = 1796166273.5980637 — the same nanosecond fraction on both, because both are derived from one `SystemTime::now()` reading: nextRefreshTime is set to the issuance instant itself and expiration to that instant plus the credential lifetime. The replay reports `$.expiration: value_mismatch (expected '<shaped-not-asserted>', got 1796167173.5980637)` and `$.nextRefreshTime: value_mismatch (expected '<shaped-not-asserted>', got 1796166273.5980637)` at status 200 (expected 200). The two concrete numbers above are one run's clock readings and are not themselves a requirement — the requirement is the resolution/form of the emitted value and that nextRefreshTime names a refresh instant rather than the issuance instant.
Why: a client deserializing these members into a timestamp gets sub-second noise AWS never emits, so a fixture, snapshot or equality check against a second-resolution timestamp fails against the emulator while passing against AWS. Separately, a credential-caching client that schedules its next GetCredentials call at nextRefreshTime sees an instant that is already in the past the moment it is parsed, so it refreshes immediately and then on every subsequent call — an unbounded refresh loop that does not happen against AWS, where nextRefreshTime is reached only after the credentials have been held for a while.
Fix: the GetCredentials handler's response construction — the two Timestamp members it fills from the issuance clock. Emit each at the resolution AWS emits (truncate the issuance instant to whole seconds before both members are derived from it) and derive nextRefreshTime as the instant the authorization next refreshes rather than the instant it was issued.
Traces: redshift-serverless-get-credentials-input-validation#task#2 (representative; cluster also covers redshift-serverless-get-credentials-input-validation#task#4).

Cause 2 of 2: a `dbName` that breaks the documented character and first-character rules is accepted and credentials are issued, instead of the modelled ValidationException.
AWS: Smithy GetCredentialsRequest$dbName documentation states the constraints verbatim — "Must be 1 to 64 alphanumeric characters or hyphens. Must contain only uppercase or lowercase letters, numbers, underscore, plus sign, period (dot), at symbol (@), or hyphen. The first character must be a letter. Must not contain a colon ( : ) or slash ( / ). Cannot be a reserved word." GetCredentials models ValidationException (errorKind client, httpError 400, required member `message`). The recorded response for a dbName breaking those rules is HTTP 400 with `__type` = "ValidationException" and message = "The DbName parameter must begin with a letter, contain only alphanumeric characters, underscore ('_'), plus sign ('+'), dot ('.'), at ('@'), or hyphen ('-'), and be less than 64 characters." That whole sentence is FIXED text for this error class: it names the parameter (DbName) and the rule, and interpolates nothing from the request — no part of it is taken from the submitted value or from emulator state, so there is no variable part to fill and no per-run value in it.
Emulator: HTTP 200 with a full success body — the replay reports `status: expected 400, got 200`, `$.__type: missing (expected 'ValidationException', got None)` and `$.message: missing (expected "The DbName parameter must begin with a letter, contain only alphanumeric characters, underscore ('_'), plus sign ('+'), dot ('.'), at ('@'), or hyphen ('-'), and be less than 64 characters.", got None)`. The handler applies only a LENGTH check to dbName (`db_name_length_refusal`), whose own doc comment records that the character class and first-character rule are deliberately not applied; nothing else judges the member, so any 1..64-character value is accepted and a temporary password is minted and held against the workgroup.
Why: a client that relies on AWS rejecting a malformed database name gets a 200 and a credential pair for a database name AWS would never authorize, so the error path is untestable against the emulator and a caller's own validation/retry logic for ValidationException is never exercised. Worse, the emulator issues and stores a real credential for the bad name, so later state (the workgroup's issued-credential set and what its data-plane endpoint authenticates) diverges from AWS for the rest of the session.
Fix: GetCredentials' input validation — the dbName refusal in this service's temporary-credentials state module, which currently covers only the length. Add the documented character-class and first-character rules (and the colon/slash prohibition) and raise the modelled ValidationException at HTTP 400 carrying AWS's fixed sentence for this class exactly as worded above.
Traces: redshift-serverless-get-credentials-input-validation#task#8.

No open issue covers either cause: the only open redshift-serverless issues are the two cloudformation__redshift-serverless namespace-provisioning issues, which concern CreateStack/Namespace and not GetCredentials.

## Evidence
Replay of fixture `redshift-serverless-get-credentials-input-validation` against the emulator (trace set simparity-wire-aws-v1; emulator_up=true, bootstrap_signal=false, 2 divergence clusters, both service=redshift-serverless, operation=GetCredentials, no stub_path, no owned_by).

Cause 1 — step task#2 (cluster also affects task#4), verdict mismatch, expected_status 200 / actual_status 200:
  $.expiration: value_mismatch (expected '<shaped-not-asserted>', got 1796167173.5980637)
  $.nextRefreshTime: value_mismatch (expected '<shaped-not-asserted>', got 1796166273.5980637)
Expected: both members emitted as epoch-seconds at the whole-second resolution the recording carries, with nextRefreshTime naming a future refresh instant.
Actual: fractional epoch-second floats sharing one nanosecond fraction; nextRefreshTime is the issuance instant and expiration is that instant + the 900 s default lifetime (the two numbers are this run's clock readings, not a requirement).
Source: services/service-com-amazonaws-redshiftserverless-redshiftserverless/src/ops/get_credentials.rs:216 (`issued_at = SystemTime::now()`), :242 (`expiration = DateTime::from(issued_at + duration)`), :281 (`next_refresh_time = Some(DateTime::from(issued_at))`).

Cause 2 — step task#8, verdict mismatch, expected_status 400 / actual_status 200:
  status: expected 400, got 200
  $.__type: missing (expected 'ValidationException', got None)
  $.message: missing (expected "The DbName parameter must begin with a letter, contain only alphanumeric characters, underscore ('_'), plus sign ('+'), dot ('.'), at ('@'), or hyphen ('-'), and be less than 64 characters.", got None)
Expected: HTTP 400, __type ValidationException, that exact fixed sentence.
Actual: HTTP 200 with dbUser/dbPassword/expiration/nextRefreshTime and no error members at all.
Source: services/service-com-amazonaws-redshiftserverless-redshiftserverless/src/ops/get_credentials.rs:204-208 (only `db_name_length_refusal` is consulted) and services/service-com-amazonaws-redshiftserverless-redshiftserverless/src/state/temporary_credentials.rs:172-186, whose doc comment states that the documented character class and first-character rule are not applied.
Model: smithy_query(query="operation", operation="GetCredentials") — errors include ValidationException (client, httpError 400); smithy_query(query="doc", shape="GetCredentialsRequest", member="dbName") — the constraint prose quoted in the description; smithy_query(query="service_info") — protocol awsJson1_1.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from it (health on /__admin/health, data listener accepting).
2. replay_wire_corpus() — fixture `redshift-serverless-get-credentials-input-validation` replays 2 divergence clusters, both GetCredentials.
3. Cause 1: replay step task#2 (or task#4) — a GetCredentials call naming an existing workgroup. Inspect the 200 body's $.expiration and $.nextRefreshTime: both are fractional epoch-second numbers sharing one sub-second fraction, and $.nextRefreshTime is the instant the response was produced (so it is already in the past when the client reads it) rather than a future refresh instant. AWS returns both at whole-second resolution with nextRefreshTime in the future.
4. Cause 2: replay step task#8 — a GetCredentials call whose `dbName` breaks the documented first-character/character-class rule (e.g. a name that does not begin with a letter or contains a character outside letters, digits, '_', '+', '.', '@', '-'), against an existing workgroup. The emulator answers HTTP 200 with dbUser/dbPassword/expiration/nextRefreshTime; AWS answers HTTP 400 with __type "ValidationException" and message "The DbName parameter must begin with a letter, contain only alphanumeric characters, underscore ('_'), plus sign ('+'), dot ('.'), at ('@'), or hyphen ('-'), and be less than 64 characters."
5. Re-replay both fixture steps after the fix: task#2 and task#4 must satisfy the timestamp shape assertion, and task#8 must return the 400 ValidationException with that exact message.
