Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: datazone.start-data-source-run-unknown-data-source-rejected
Issue-Shape-Id: com.amazonaws.datazone#DataZone
Issue-Key: datazone.start-data-source-run-unknown-data-source-rejected|run#7|AssertionError|assert code == "ResourceNotFoundException", f"StartDataSourceRun on an unknown data source: {code!r}"
Issue-Commit: 438ffdaab231d46c23985f6c98275e29abbf0ac4

# datazone StartDataSourceRun answers 501 NotImplemented instead of a modeled ResourceNotFoundException for an unknown data source id

> _Note: this issue was identified against the code base at commit `438ffdaab231d46c23985f6c98275e29abbf0ac4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartDataSourceRun

## Description
Cause 1 of 1: `StartDataSourceRun` is still an unimplemented scaffold stub, so every call to it — including the negative case of a dataSourceIdentifier the domain does not hold — is refused with the emulator's own `NotImplemented` error rather than any behaviour AWS models. Failing check id: datazone.start-data-source-run-unknown-data-source-rejected.

NOTE: the replay report did NOT mark this check "ALREADY FILED" or "OWNED by", and list_existing_issues shows no open datazone issue naming StartDataSourceRun (the existing datazone stub issues cover GetLineageNode, Search and CreateNotebook only), so this cause is net-new.

AWS: Smithy model `com.amazonaws.datazone#StartDataSourceRun` — POST /v2/domains/{domainIdentifier}/data-sources/{dataSourceIdentifier}/runs, success 200, and among its modeled errors `ResourceNotFoundException` (HTTP 404, errorKind client, documented "The specified resource cannot be found."). `dataSourceIdentifier` is an httpLabel-bound required `DataSourceId` (pattern ^[a-zA-Z0-9_-]{1,36}$), so a syntactically valid id that the domain simply does not hold is NOT a constraint violation — it is a lookup miss and must be answered 404 `ResourceNotFoundException`. Recorded behavior for the message: the fixed text is `The DataSource doesn't exist with dataSourceId=` followed by the requested data-source identifier and a terminating `.`; the only variable part is that identifier, taken verbatim from the request path, never a value from one run. For a data source that DOES exist the operation must instead return 200 with the modeled required members (domainId, dataSourceId, id, projectId, status, type, createdAt, updatedAt).

Emulator: the handler at services/service-com-amazonaws-datazone-datazone/src/ops/start_data_source_run.rs returns `Err(crate::scaffolded::Scaffolded::not_implemented("StartDataSourceRun"))` unconditionally (the file still carries the `//! SCAFFOLDED, NOT IMPLEMENTED` marker). The replay captured error code `NotImplemented` (HTTP 501) where `ResourceNotFoundException` was required: `AssertionError: StartDataSourceRun on an unknown data source: 'NotImplemented'`. Because the handler never runs lookup logic, the not-found message is absent too.

Why: a client cannot use the operation at all. The positive path never starts a data-source run, so no DataSourceRunId is ever produced and nothing downstream (GetDataSourceRun, ListDataSourceRunActivities) can be driven. On the negative path, `NotImplemented`/501 is neither modeled nor retryable-classified by the SDK the way `ResourceNotFoundException` is: botocore raises a bare ClientError with an unmodeled code, so `except dz.exceptions.ResourceNotFoundException` handlers do not fire, 404-vs-501 retry and error-branching logic takes the wrong path, and code that distinguishes "this data source is gone" from "the service is broken" cannot.

Fix: implement the operation's handler and its lookup/validation in services/service-com-amazonaws-datazone-datazone/src/ops/start_data_source_run.rs — resolve (domainIdentifier, dataSourceIdentifier) against the datazone service state, return `Err(StartDataSourceRunErrorModeled::ResourceNotFoundException(..).into())` with the message template above when the domain holds no such data source, otherwise create and return a data-source run populating the modeled required output members; then delete the SCAFFOLDED marker line.

Traces: datazone.start-data-source-run-unknown-data-source-rejected (mismatch).

## Evidence
Failing check: [mismatch] datazone.start-data-source-run-unknown-data-source-rejected

  File "check_datazone_start_data_source_run_unknown_data_source_rejected.py", line 33, in run
    assert code == "ResourceNotFoundException", f"StartDataSourceRun on an unknown data source: {code!r}"
  AssertionError: StartDataSourceRun on an unknown data source: 'NotImplemented'

Expected (AWS): HTTP 404, error code `ResourceNotFoundException`, message `The DataSource doesn't exist with dataSourceId=<dataSourceIdentifier from the request>.` — fixed text `The DataSource doesn't exist with dataSourceId=` plus the requested identifier and a trailing `.`.
Actual (emulator): HTTP 501, error code `NotImplemented`, no not-found message.

Source of the refusal: services/service-com-amazonaws-datazone-datazone/src/ops/start_data_source_run.rs line 191 — `Err(crate::scaffolded::Scaffolded::not_implemented("StartDataSourceRun"))`; the SCAFFOLDED marker is on line 4.

Model citation (smithy_query operation=StartDataSourceRun): errors include ResourceNotFoundException (httpError 404, errorKind client); input dataSourceIdentifier is a required httpLabel DataSourceId with pattern ^[a-zA-Z0-9_-]{1,36}$; http POST /v2/domains/{domainIdentifier}/data-sources/{dataSourceIdentifier}/runs, success code 200.

## Steps to Reproduce
1. Create a datazone domain and a project in it.
2. ListDataSources(domainIdentifier=<domain>, projectIdentifier=<project>) and confirm the id used below is not listed.
3. Call StartDataSourceRun(domainIdentifier=<domain>, dataSourceIdentifier=<a syntactically valid id, matching ^[a-zA-Z0-9_-]{1,36}$, that the domain does not hold>).
4. Observe HTTP 501 with error code `NotImplemented` instead of HTTP 404 `ResourceNotFoundException` whose message is `The DataSource doesn't exist with dataSourceId=<that id>.`
5. Equivalent replay: run the behavioral suite check datazone.start-data-source-run-unknown-data-source-rejected.
