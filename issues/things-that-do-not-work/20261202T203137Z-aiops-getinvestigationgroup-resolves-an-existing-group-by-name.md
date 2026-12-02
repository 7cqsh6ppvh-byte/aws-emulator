Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: aiops.get-investigation-group-by-name-and-arn-equivalent
Issue-Shape-Id: com.amazonaws.aiops#AIOps
Issue-Key: aiops.get-investigation-group-by-name-and-arn-equivalent|run#12|AssertionError|raise AssertionError(f"expected GetInvestigationGroup(identifier=<name>) to 404, it returned {result!r}")
Issue-Commit: fd753cdb5e71405a9ab6ed9e383cf784bb0671c4

# aiops: GetInvestigationGroup resolves an existing group by NAME and returns 200, where AWS refuses any non-ARN identifier with 404 ResourceNotFoundException "InvestigationGroup does not exist."

> _Note: this issue was identified against the code base at commit `fd753cdb5e71405a9ab6ed9e383cf784bb0671c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetInvestigationGroup

## Description
Cause 1 of 1: GetInvestigationGroup's `identifier` is resolved as "name OR ARN", so an existing group's NAME is accepted and the group is returned with HTTP 200. Real AIOps resolves an investigation group only by its ARN; an identifier that is not the group's ARN addresses nothing, even when it is exactly the name of a group that exists in that Region and account.

AWS: recorded behavior only — the Smithy model's `GetInvestigationGroupRequest.identifier` doc says "Specify either the name or the ARN of the investigation group" and `InvestigationGroupIdentifier` admits both forms by pattern (`^(?:[\-_A-Za-z0-9]{1,512}|arn:...:investigation-group\/[A-Za-z0-9]{16})$`), but the recording shows AWS never resolves an existing group by name: the call is refused with the operation's modelled `ResourceNotFoundException`, HTTP 404, error code `ResourceNotFoundException`, message `InvestigationGroup does not exist.` (the whole message is fixed text for this error class — it carries no value from the request or from state; it is the same message the emulator already produces for a genuinely absent group). The documented name lookup is prose the service does not implement, so the model's doc must not be taken as the behavior here.

Emulator: GetInvestigationGroup(identifier=<the group's name>) returns 200 with the full group representation (createdBy/createdAt/lastModifiedBy/lastModifiedAt/name/arn/roleArn/encryptionConfiguration/retentionInDays/isCloudTrailEventHistoryEnabled), i.e. the same body the ARN lookup returns, instead of raising the 404. In the failing check the ARN lookup, the ListInvestigationGroups name/ARN pairing and the representation all matched; only the name lookup was wrongly satisfied.

Why: a client that uses the 404 as the authoritative "this identifier is not a group ARN" signal gets the opposite answer. Code that probes an identifier to decide whether it holds an ARN or a name, that round-trips a Ref/GetAtt value, or that relies on the name never being a valid address (so a stale name cannot silently hit a live group) all take the wrong branch against the emulator and then break against AWS. It also masks a real class of client bug — passing a name where an ARN is required — which AWS surfaces immediately.

Fix: the identifier resolution the GetInvestigationGroup handler reads through, i.e. the service state's name-or-ARN resolver, not the handler's own body: it must resolve the ARN form only and fall through to the existing `investigation_group_not_found()` 404 for every other identifier, so a name never addresses a stored group. The 404's status, code and message are already correct and need no change.

Traces: failing check aiops.get-investigation-group-by-name-and-arn-equivalent. Code citations: services/service-com-amazonaws-aiops-aiops/src/ops/get_investigation_group.rs:188 (`store.group(&input.identifier, &region)`), services/service-com-amazonaws-aiops-aiops/src/state.rs:264-284 (`resolve_group_identifier` ORs `resolve_group_arn` with `resolve_group_name`) and src/state.rs:314-317 (`group()`); the module doc at src/state.rs:9-21 states the name-or-ARN rule this issue contradicts. Note that the same resolver backs `group_mut`/`remove_group` (Update/Delete and the policy operations), but the only failing check filed here exercises GetInvestigationGroup; nothing in this sweep asserts the other members' behavior. This issue is distinct from the open issue 20261130T170150Z-aiops-listinvestigationgroups-maintainability--r2.md (a doc/`is_group_id` maintainability note on page tokens), which does not cover it.

## Evidence
Expected (AWS, per the recording the check replays): GetInvestigationGroup(identifier="<existing group's name>") -> HTTP 404, Error.Code="ResourceNotFoundException", Error.Message="InvestigationGroup does not exist." (entirely fixed text for this error class).

Actual (emulator): HTTP 200 with the group body, e.g. ResponseMetadata.HTTPStatusCode=200 and {'name': '<the requested name>', 'arn': 'arn:aws:aiops:<region>:<account>:investigation-group/<16-char id>', 'roleArn': '<role arn>', 'retentionInDays': 90, 'isCloudTrailEventHistoryEnabled': True, 'encryptionConfiguration': {'type': 'AWS_OWNED_KEY'}, createdBy/createdAt/lastModifiedBy/lastModifiedAt ...}. The concrete name, arn, role arn, account and timestamps in that body are per-run values, not part of the requirement; the requirement is that no 2xx body is returned at all for a name identifier.

Check assertion that fired: AssertionError: expected GetInvestigationGroup(identifier=<name>) to 404, it returned {...200 body...} (check_aiops_get_investigation_group_by_name_and_arn_equivalent.py line 43). The same check's ARN lookup, ListInvestigationGroups pairing and field equality assertions all passed, so the divergence is isolated to name resolution.

## Steps to Reproduce
1. Create an IAM role trusting aiops.amazonaws.com and note its ARN.
2. aiops.create_investigation_group(name=<NAME>, roleArn=<role arn>) and note the returned `arn`.
3. aiops.get_investigation_group(identifier=<arn>) -> 200 with name=<NAME> (correct).
4. aiops.list_investigation_groups(maxResults=50) -> exactly one entry with that arn/name (correct).
5. aiops.get_investigation_group(identifier=<NAME>) -> emulator returns HTTP 200 with the group body; AWS returns HTTP 404 ResourceNotFoundException with message "InvestigationGroup does not exist."
