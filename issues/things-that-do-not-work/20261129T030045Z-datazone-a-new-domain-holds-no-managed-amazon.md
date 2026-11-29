Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: datazone.time-series-data-points-window-and-summary
Issue-Shape-Id: com.amazonaws.datazone#DataZone
Issue-Key: datazone|GetFormType|ResourceNotFoundException
Issue-Commit: 0fe04ee0963d1471235c742b1c66ed96c148a0f1

# datazone: a new domain holds no managed amazon.datazone.* form types, so GetFormType 404s for amazon.datazone.DataQualityResultFormType

> _Note: this issue was identified against the code base at commit `0fe04ee0963d1471235c742b1c66ed96c148a0f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFormType

## Description
Cause 1 of 1: GetFormType cannot resolve the service-managed (system) form types that every DataZone domain carries from the moment it is created, because domain creation seeds none.

AWS: Smithy GetFormType (GET /v2/domains/{domainIdentifier}/form-types/{formTypeIdentifier}, 200) takes the form type's NAME as formTypeIdentifier (FormTypeIdentifier, len 1..385, pattern ^(?!\.)[\w\.]*\w$ — the dots are there precisely so a qualified managed name can address it) and answers the required members domainId, name, revision and model. The modeled output member `name` has pattern ^(amazon.datazone.)?(?![0-9_])\w+$|^_\w*[a-zA-Z0-9]\w*$, i.e. the `amazon.datazone.` namespace is part of the modeled form-type surface, and the operation's own documentation in this service's model describes reading @amazon.datazone#searchable / @amazon.datazone#glossaryterm annotations out of the returned model — annotations that only exist on the managed form types. AWS ships those managed form types inside every domain without the caller ever calling CreateFormType; among them amazon.datazone.DataQualityResultFormType, whose smithy model annotates the members `passingPercentage` and `evaluationsCount` with @amazon.datazone#timeSeriesSummary (the data-quality time-series surface documented at https://docs.aws.amazon.com/datazone/latest/userguide/datazone-data-quality.html). Recorded behavior: against a freshly created domain, GetFormType(domainIdentifier=<that domain>, formTypeIdentifier="amazon.datazone.DataQualityResultFormType") returns 200 with name=amazon.datazone.DataQualityResultFormType, a revision, and model.smithy containing those @amazon.datazone#timeSeriesSummary members.

Emulator: the same call is refused with HTTP 404, error code ResourceNotFoundException and message "The given FormType doesn't exist. Try creating FormType before accessing it." (that message is entirely fixed text — it has no variable part, and it is the emulator's generic form-type miss text, so the refusal is a lookup miss, not a wording defect). The miss is structural: a domain is constructed with an EMPTY form-type map, so only form types a caller created with CreateFormType are ever resolvable, and no amazon.datazone.* name resolves in any domain.

Why: a client relying on AWS cannot read any managed form type. In particular it cannot discover which members of amazon.datazone.DataQualityResultFormType are the timeSeriesSummary members, and it cannot name that typeIdentifier when posting or listing data-quality time-series points — so the whole managed-form-type/data-quality flow is unreachable rather than merely unimplemented. Any client that reads a managed form type to decide how to render or index a metadata form sees "create it first", which is advice AWS would reject (the managed namespace is service-owned).

Fix: domain state seeding plus the GetFormType lookup path — the domain record must be born holding the service-managed amazon.datazone.* form types (name, revision, smithy model, status, createdAt/createdBy, owning project) so that the ordinary form-type lookup finds them, instead of being created with no form types at all. No caller-visible create should be required, and DeleteFormType/CreateFormType on a managed name should keep treating it as service-owned.

Note for the fixer: the same check goes on to call PostTimeSeriesDataPoints, which is a separate, already-filed unimplemented stub (20261127T125208Z-datazone-posttimeseriesdatapoints-stub.md); that issue does not cover this one — the GetFormType refusal happens before any time-series call and is this issue's only cause.

Traces: datazone.time-series-data-points-window-and-summary (failed at GetFormType).

## Evidence
Check datazone.time-series-data-points-window-and-summary, after CreateDomain/GetDomain/CreateProject all succeeded:

Request: GET /v2/domains/<dzd_...>/form-types/amazon.datazone.DataQualityResultFormType (botocore: dz.get_form_type(domainIdentifier=domain_id, formTypeIdentifier="amazon.datazone.DataQualityResultFormType"))

Expected (AWS): HTTP 200 with {domainId, name: "amazon.datazone.DataQualityResultFormType", revision, model: {smithy: "...@amazon.datazone#timeSeriesSummary ... passingPercentage ... evaluationsCount ..."}}; the check then asserts the summary members are exactly {passingPercentage, evaluationsCount}.

Actual (emulator): HTTP 404 ResourceNotFoundException — botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the GetFormType operation: The given FormType doesn't exist. Try creating FormType before accessing it.

Code evidence: services/service-com-amazonaws-datazone-datazone/src/ops/create_domain.rs:348 constructs the domain with `form_types: std::collections::BTreeMap::new()`, and services/service-com-amazonaws-datazone-datazone/src/ops/get_form_type.rs:213-226 resolves only `live_domain(...).form_types.get(&input.form_type_identifier)`, returning ResourceKind::FormType.not_found_message() otherwise — so no amazon.datazone.* managed form type can ever resolve.

## Steps to Reproduce
1. CreateDomain(name=<unique>, domainExecutionRole=<assumable role arn>) and poll GetDomain until status AVAILABLE.
2. CreateProject(domainIdentifier=<domain id>, name=<unique>).
3. Call GetFormType(domainIdentifier=<domain id>, formTypeIdentifier="amazon.datazone.DataQualityResultFormType") without having called CreateFormType.
4. AWS answers 200 with the managed form type's model (its smithy text annotates passingPercentage and evaluationsCount with @amazon.datazone#timeSeriesSummary); the emulator answers 404 ResourceNotFoundException "The given FormType doesn't exist. Try creating FormType before accessing it."
