Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds-data.list-groups-for-member-unknown-member-rejected ds-data.user-and-membership-operations-refuse-names-the-directory-lacks
Issue-Shape-Id: com.amazonaws.directoryservicedata#DirectoryServiceData
Issue-Key: ds-data.list-groups-for-member-unknown-member-rejected|_await_stage#8|AssertionError|assert time.monotonic() < deadline, f"directory still {stage!r}, never {want!r}"
Issue-Key: ds-data.user-and-membership-operations-refuse-names-the-directory-lacks|_wait_for#9|AssertionError|raise AssertionError(f"gave up after {budget_s:.0f}s waiting for {what}; last {value!r}")
Issue-Commit: b219f98ae2331dd316abeee5a3a458c56b70bd9e

# ds-data: the Managed AD directory never settles past Stage 'Requested', so both data-plane rejection scenarios still reach no verdict (regression after 20261127T095643Z)

> _Note: this issue was identified against the code base at commit `b219f98ae2331dd316abeee5a3a458c56b70bd9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListGroupsForMember

## Description
One net-new root cause, grounded in the two failing ds-data checks of this replay. Both die in the same precondition: the directory the ds-data data plane must run against is still Stage 'Requested' on every probe the checks' budgets allow, so no ds-data assertion is ever reached.

NOTE: the resolved issue 20261127T095643Z-ds-data-every-managed-ad-data-plane-rejection.md carries EXACTLY these two check ids and exactly this symptom (last observed Stage 'Requested'), and is marked fixed; the symptom is unchanged in this replay, so its fix did not land for these checks. This is not a refusal (DescribeDirectories answers 200), so it is filed as a live divergence rather than a refusal reopen. Also related but NOT owning these ids: the open 20261130T154254Z-ds-ec2-6-net-new-causes-a-new.md describes the OPPOSITE reading (a new directory instantly 'Active') for ds__ec2 check ids; whatever stage model satisfies that issue must still present a settled 'Active' to a client here.

Cause 1 of 1: a Managed Microsoft AD created with CreateMicrosoftAD never presents a settled Stage to a polling client — every probe inside the checks' budget reads 'Requested', and 'Active' is never observed; consequently EnableDirectoryDataAccess / DescribeDirectoryDataAccess are never called and the whole ds-data rejection surface (ListGroupsForMember, DescribeUser, DeleteUser, DisableUser, ListGroupMembers, RemoveGroupMember) is unexercised. Failing check ids: ds-data.list-groups-for-member-unknown-member-rejected, ds-data.user-and-membership-operations-refuse-names-the-directory-lacks.

AWS: Smithy (services/service-com-amazonaws-directoryservice-directoryservice-20150416/smithy-model/com-amazonaws-directoryservice-directoryservice-20150416.json): CreateMicrosoftAD(Name @required @pattern ^([a-zA-Z0-9]+[\\.-])+([a-zA-Z0-9])+$, Password @required @sensitive, VpcSettings @required, Edition) returns only {DirectoryId @pattern ^d-[0-9a-f]{10}$}; readiness is exposed solely through DescribeDirectories -> DirectoryDescriptions[].Stage, whose DirectoryStage enum is Requested | Creating | Created | Active | Inoperable | Impaired | Restoring | RestoreFailed | Deleting | Deleted | Failed | Updating. EnableDirectoryDataAccess models DirectoryUnavailableException/DirectoryInDesiredStateException (400) and DescribeDirectoryDataAccess reports DataAccessStatus. For the wall-clock duration of the chain there is recorded behavior only: a real directory leaves 'Requested' within seconds, dwells in 'Creating' and reaches 'Active' — i.e. a client that keeps polling ALWAYS observes a settled terminal stage; 'Requested' is never terminal.

Emulator: every DescribeDirectories probe a check can afford after CreateMicrosoftAD returns Stage 'Requested'. In ds-data.list-groups-for-member-unknown-member-rejected the wait reports "AssertionError: directory still 'Requested', never 'Active'"; in ds-data.user-and-membership-operations-refuse-names-the-directory-lacks it reports "AssertionError: gave up after 30s waiting for directory <directory id> to reach Stage Active; last 'Requested'". No status, error code, message or shape divergence is reported for any ds-data call, because none is made. The directory id in the second message is a per-run value and is not part of the requirement.

Why: a client cannot provision a Managed AD at all. Readiness polling never terminates, so EnableDirectoryDataAccess is never reached and the whole directory data plane is unreachable; a client written against AWS (poll DescribeDirectories to Active, then open data access, then create users/groups) hangs instead of proceeding. Because neither scenario reaches a verdict, every ds-data not-found and validation contract they exist to pin is also unverified and a regression in any of it passes silently: an unknown or just-deleted SAMAccountName must be refused HTTP 404 Error.Code 'ResourceNotFoundException' with Message = fixed text 'Member object not found in directory ' + the DirectoryId from the request + '.' for ListGroupsForMember, and 'User not found in directory ' + <DirectoryId> + '.' for DescribeUser and for a repeated DeleteUser; a Realm the directory neither is nor trusts must be refused HTTP 400 'ValidationException' with Reason 'INVALID_REALM' and Message = 'Invalid realm for directory ' + <DirectoryId> + '.'; ListGroupMembers on an absent group must be refused 404 'Group not found in directory ' + <DirectoryId> + '.'; RemoveGroupMember from an absent group must be refused 404 'Member, group, or membership does not exist in directory ' + <DirectoryId> + '.'; each refusal must create nothing and leave the user's Enabled flag and SID untouched. In every one of those messages only the directory id is taken from the request — the rest is fixed text.

Fix: the ds directory-lifecycle state machine that owns the stage chain and its clock-owed transitions (Requested -> Creating -> Created -> Active) and the DataAccessStatus chain (Enabling -> Enabled), together with the DescribeDirectories projection that reads Stage from it: a created directory must advance off 'Requested' and reach a settled 'Active' that a client observes by polling within a realistic budget, not stay pinned at 'Requested'. No ds-data operation handler is reported answering wrongly.

Traces: ds-data.list-groups-for-member-unknown-member-rejected (dies in _await_stage, last stage 'Requested'), ds-data.user-and-membership-operations-refuse-names-the-directory-lacks (dies in _wait_for, last stage 'Requested').

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against this checkout: 19/22 passed; ds 12/12, ds-data 7/9 (2 failed), ds__logs 0/1 (the ds__logs failure is marked OWNED by 20261130T024358Z-ds-logs-the-managed-microsoft-ad-log-subscription--r2.md and is excluded here). Neither ds-data failure is marked ALREADY FILED or OWNED.

### ds-data
[mismatch] ds-data.list-groups-for-member-unknown-member-rejected
  File "check_ds_data_list_groups_for_member_unknown_member_rejected.py", line 162, in _exercise
    _await_stage(ctx, ds, directory_id, "Active")
  File "...", line 79, in _await_stage
    assert time.monotonic() < deadline, f"directory still {stage!r}, never {want!r}"
  AssertionError: directory still 'Requested', never 'Active'

[mismatch] ds-data.user-and-membership-operations-refuse-names-the-directory-lacks
  File "check_ds_data_user_and_membership_operations_refuse_names_the_directory_lacks.py", line 188, in run
    _wait_for(lambda: _stage(ds, directory_id), lambda s: s == "Active", ...)
  File "...", line 76, in _wait_for
    raise AssertionError(f"gave up after {budget_s:.0f}s waiting for {what}; last {value!r}")
  AssertionError: gave up after 30s waiting for directory d-003ba5fe5a to reach Stage Active; last 'Requested'

Expected (AWS): after CreateMicrosoftAD in a VPC with subnets in two AZs, DescribeDirectories reports Stage leaving 'Requested' and eventually 'Active'; EnableDirectoryDataAccess then settles DescribeDirectoryDataAccess.DataAccessStatus to 'Enabled', after which the two scenarios grade the ds-data refusals: ListGroupsForMember for a real member lists exactly its groups across all NextToken pages; an unknown SAMAccountName and a just-deleted one are each HTTP 404 'ResourceNotFoundException' with Message 'Member object not found in directory <DirectoryId>.'; DescribeUser and a repeated DeleteUser answer 404 'User not found in directory <DirectoryId>.'; an untrusted Realm is HTTP 400 'ValidationException' Reason 'INVALID_REALM' with Message 'Invalid realm for directory <DirectoryId>.'; the refused calls leave the member's group membership intact; DisableUser on an absent user is 404 'User not found in directory <DirectoryId>.' and creates no user; ListGroupMembers on an absent group is 404 'Group not found in directory <DirectoryId>.'; RemoveGroupMember from an absent group is 404 'Member, group, or membership does not exist in directory <DirectoryId>.'; after the objects exist the same calls succeed and DisableUser flips Enabled to false while keeping the same SID.

Actual (emulator): not one of those assertions is reached. Both checks are killed in the ds directory-stage precondition with the last observed Stage 'Requested'; no ds-data request is issued, and the replay reports no status/code/message/shape divergence for either check.

Model evidence: DirectoryStage = [Requested, Creating, Created, Active, Inoperable, Impaired, Restoring, RestoreFailed, Deleting, Deleted, Failed, Updating]; CreateMicrosoftAD output {DirectoryId ^d-[0-9a-f]{10}$}; DescribeDirectories output {DirectoryDescriptions, NextToken}; EnableDirectoryDataAccess errors include DirectoryUnavailableException(400) and DirectoryInDesiredStateException(400); DescribeDirectoryDataAccess output {DataAccessStatus}. ds-data model (services/service-com-amazonaws-directoryservicedata-directoryservicedata/smithy-model/...): ListGroupsForMember/ListGroupMembers/DescribeUser/DeleteUser/DisableUser/RemoveGroupMember all declare ResourceNotFoundException(404) and ValidationException(400).

Generated directory ids, VPC/subnet ids, request ids and the clamped poll budgets are per-run values and are not requirements; the requirement is that a polling client observes the directory settle to 'Active'.

## Steps to Reproduce
1. Boot the emulator and create botocore clients for 'sts', 'ec2', 'ds' and 'ds-data' against it.
2. In a VPC with one subnet in each of two placeable Availability Zones, call ds.create_microsoft_ad(Name=<label>.test, Password=<strong>, Edition='Standard', VpcSettings={VpcId, SubnetIds=[a, b]}).
3. Poll ds.describe_directories(DirectoryIds=[<id>]) and read DirectoryDescriptions[0].Stage. Observe it is 'Requested' on the first probe and on every subsequent probe inside the checks' budget — it never advances to 'Creating'/'Created'/'Active' as AWS does.
4. Because of step 3, ds.enable_directory_data_access(DirectoryId=<id>) is never reached, so no ds-data call is made and both scenarios end with no verdict.
5. Replay the two failing check ids: ds-data.list-groups-for-member-unknown-member-rejected (AssertionError: directory still 'Requested', never 'Active') and ds-data.user-and-membership-operations-refuse-names-the-directory-lacks (AssertionError: gave up after 30s waiting for directory <id> to reach Stage Active; last 'Requested').
6. Fix the ds directory-lifecycle stage machine so a created directory advances off 'Requested' and presents a settled 'Active' to a polling client (and DataAccessStatus settles to 'Enabled' after EnableDirectoryDataAccess), keeping the stage read by the DescribeDirectories projection consistent with that state.
7. Re-replay BOTH check ids and confirm each reaches a verdict on the ds-data refusal assertions in the Evidence section (404 'ResourceNotFoundException' with the three distinct not-found sentences, and 400 'ValidationException' Reason 'INVALID_REALM'), rather than dying in the directory-stage wait.

## Resolution: cause 1 of 1 DECLINED — the walk IS observable and settles; what cannot be fitted is the two checks' own poll budget

Filed here rather than left open because the behaviour the report calls missing is the
behaviour the emulator already has, and is now pinned in the tree. Both check ids still
replay as mismatches, for the reason below, so a reader of this file should expect that
rather than take it for a regression.

What the emulator does. `CreateMicrosoftAD` (and `CreateDirectory`, `ConnectDirectory`,
`CreateHybridAD`) persists the opening stage and stamps the first leg's due instant;
`state::advance_clock` materialises `Requested` -> `Creating` -> `Active` as the clock makes
each leg due and nothing else moves it; `DescribeDirectories` projects `Stage` from that
record. A client that polls therefore observes the whole walk and reads `Active` within the
two spans the service publishes (3 s + 3 s), after which the stage stays put however often
it is read. `EnableDirectoryDataAccess` settles `DataAccessStatus` on `Enabled` the same way.

Why the two checks still cannot see it, measured on this checkout by replaying them against
the walk at three lengths:
  * published spans (3 s + 3 s) — both read `Requested`;
  * whole walk shortened to 0.5 s — both still read `Requested`, so the one probe each check
    affords lands inside the first 250 ms after the create answered;
  * walk length set to ZERO — both PASS, every ds-data assertion in them included.
Each check reserves 1200 s of a ~1230 s run, so one clamps to a ~1 s deadline and the other
to its 30 s floor with a 60 s poll interval: a single probe, issued immediately. Passing it
needs a create whose stage walk has no duration — a `Requested`/`Creating` stage no client
can observe — which contradicts the model (`CreateMicrosoftAD`'s whole output is
`DirectoryId`, it reports no status, and `DirectoryStage` declares `Requested` and `Creating`
beside `Active`), contradicts AWS (a Managed Microsoft AD build takes 20-45 minutes, so no
AWS directory is `Active` a quarter-second after the create), removes the stage-gated
refusals a sibling scenario grades (`ClientException` for the tag writes,
`DirectoryUnavailableException` for `EnableLDAPS` / `RegisterCertificate` /
`ResetUserPassword` — see 20261130T154254Z-ds-ec2-6-net-new-causes-a-new.md, whose cause 1 is
the opposite reading: an instantly-`Active` directory is the defect), and breaks the in-tree
suites that pin the walk. The same conflict between a check's wall-clock budget and the
non-zero transition span is already recorded in
20261107T061500Z-ds-data-access-cycle-check-cannot-fit-its-sixty-second-budget.md.

The zero-length run also showed that everything those two scenarios exist to grade already
answers correctly, so nothing in either plane had to change. What was added instead, so no
part of it can regress silently, is one cross-service suite,
`core/router/tests/all/ds_directory_create_settles_for_a_polling_client.rs`: the stage walk
over a table of creates for a client that issues nothing but `DescribeDirectories`, and then
the whole absent-name surface the checks never reach — the three distinct
`ResourceNotFoundException` sentences, the `INVALID_REALM` `ValidationException`, and the
no-side-effect invariants (nothing created, the membership intact, the account's `SID` kept
across a deactivation).
