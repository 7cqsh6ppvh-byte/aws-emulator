Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds.ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens
Issue-Key: ds.ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens|_wait_for#11|AssertionError|raise AssertionError(f"{what}: still {value!r} after {budget_s:.0f}s")
Issue-Commit: 46c78d0e4813dc5b8157a6f32d24c63e5e2e0b9e

# ds: a Managed Microsoft AD created with CreateMicrosoftAD never leaves Stage 'Requested', so the group-membership idempotency/conflict scenario reaches no verdict

> _Note: this issue was identified against the code base at commit `46c78d0e4813dc5b8157a6f32d24c63e5e2e0b9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDirectories

## Description
One net-new root cause, grounded in the single ds failing check of this replay that is marked neither ALREADY FILED nor OWNED.

Cause 1 of 1: a Managed Microsoft AD directory created with CreateMicrosoftAD never presents a settled creation stage to a polling client. Every DescribeDirectories probe the check can afford reads Stage 'Requested'; no stage in the terminal set {Active, Inoperable, Impaired, Failed, Deleted} is ever observed, so EnableDirectoryDataAccess is never called and the entire ds-data group-membership surface this scenario exists to pin (AddGroupMember, RemoveGroupMember, ListGroupMembers, ListGroupsForMember, CreateUser/CreateGroup) is never exercised. Failing check id: ds.ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens.

AWS: Smithy (services/service-com-amazonaws-directoryservice-directoryservice-20150416/smithy-model/com-amazonaws-directoryservice-directoryservice-20150416.json): CreateMicrosoftAD(Name @required @pattern ^([a-zA-Z0-9]+[\.-])+([a-zA-Z0-9])+$, Password @required @sensitive, VpcSettings @required, ShortName, Edition, Description @length 0..128, Tags) -> {DirectoryId @pattern ^d-[0-9a-f]{10}$}. Creation readiness is exposed ONLY through DescribeDirectories -> DirectoryDescriptions[].Stage (shape DirectoryDescription, member Stage -> enum DirectoryStage = [Requested, Creating, Created, Active, Inoperable, Impaired, Restoring, RestoreFailed, Deleting, Deleted, Failed, Updating]); StageReason carries additional information about the stage. 'Requested' is a transient first stage, not a terminal one. For the wall-clock duration of creation there is recorded behavior only: a real directory leaves 'Requested', dwells in 'Creating'/'Created' and settles at 'Active' — i.e. a client that keeps polling DescribeDirectories ALWAYS reaches a settled terminal stage.

Emulator: after CreateMicrosoftAD returns a well-formed DirectoryId (d- plus ten hex digits, which this emulator does satisfy), every DescribeDirectories probe inside the check's budget answers HTTP 200 with DirectoryDescriptions[0].Stage == 'Requested' and no StageReason. The check dies in its creation wait with "AssertionError: directory creation: still {...'Stage': 'Requested'...} after 1s". The remaining fields of that same description are already fully populated (Name, ShortName, Size 'Small', Edition 'Standard', Alias == DirectoryId, AccessUrl '<alias>.awsapps.com', DnsIpAddrs with two addresses, Type 'MicrosoftAD', VpcSettings with two AvailabilityZones and a sg- SecurityGroupId, SsoEnabled false, DesiredNumberOfDomainControllers 2, RegionsInfo.PrimaryRegion, OsVersion, NetworkType 'IPv4', LaunchTime == StageLastUpdatedDateTime), so the record is built but its stage is never advanced off the initial transient. No status, error code, message or shape divergence is reported for any call, because the scenario issues no ds-data request at all.

Why: a client cannot provision a Managed AD. Readiness polling never terminates, so EnableDirectoryDataAccess / DescribeDirectoryDataAccess are unreachable and the directory data plane cannot be opened; a client written against AWS (poll DescribeDirectories to a terminal stage, assert 'Active', enable data access, then create users and groups) hangs instead of proceeding. Because the scenario reaches no verdict, every group-membership contract it grades is also unverified and a regression in any of it passes silently: a second AddGroupMember of a name already in the group (and the same name in a different letter case) must be refused HTTP 409 Error.Code 'ConflictException' with Message = fixed text 'Member already exists in directory ' + the DirectoryId from the request + ' group.'; an AddGroupMember/RemoveGroupMember ClientToken replayed with the SAME request data must answer exactly as it first did and must NOT re-run its effect, while a token reused with DIFFERENT request data must be refused HTTP 409 'ConflictException' with the fixed message 'Client token was used in a previous request to this API with different request data. Please use a different client token value.' (no variable part); a RemoveGroupMember of a name that is not a member must be refused HTTP 404 'ResourceNotFoundException' with Message = fixed text 'Member, group, or membership does not exist in directory ' + the DirectoryId from the request + '.'; a refused call must leave the membership untouched (the refused reuse leaves the other member in the group) and, once a member leaves, the add previously refused as a duplicate must succeed again. In each of those messages only the directory id is taken from the request; the rest is fixed text, and no single run's id, address or timestamp belongs in the requirement. Smithy for the graded calls: AddGroupMember / RemoveGroupMember (DirectoryId @required @pattern ^d-[0-9a-f]{10}$, GroupName @required @length 1..64, MemberName @required @length 1..63, MemberRealm, ClientToken @idempotencyToken @length 1..128) declare ConflictException(409) and ResourceNotFoundException(404); ListGroupMembers is paginated on NextToken/Members.

Fix: the ds directory-lifecycle state machine that owns the creation stage chain and its clock-owed transitions (Requested -> Creating -> Created -> Active) plus the DescribeDirectories projection that reads Stage off it — a created directory must advance off 'Requested' and present a settled 'Active' that a polling client observes within a realistic budget. No ds-data operation handler is reported answering wrongly here; the DirectoryDescription projection is otherwise populated, so only the stage advance (and the DataAccessStatus Enabling -> Enabled chain that follows it) is at fault.

Related open issues that this replay did NOT mark as owning this check id, and which therefore do not cover it: 20261201T095452Z-ds-data-the-managed-ad-directory-never-settles.md reports the same reading from the ds-data side for two OTHER check ids; 20261203T053808Z-ds-2-net-new-causes-the-simple-ad.md reports the same stage/clock mechanism for ds.simple-ad-small-lifecycle-to-active-then-deleted and ds.e2e-trust-create-verify-delete-flow; 20261130T154254Z-ds-ec2-6-net-new-causes-a-new.md reports the OPPOSITE reading (a fresh directory instantly 'Active') for ds__ec2 ids. They are all the one stage-machine contract and are best resolved together, but none of them names this check id.

Traces: ds.ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens (verdict mismatch; dies in the creation _wait_for with the last description reporting Stage 'Requested').

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against this checkout: 18/22 passed (81.8%); mismatched 4, errored 0, skipped 0, unloadable 0. Per-service: ds 11/12 (1 failed), ds-data 7/9 (2 failed), ds__logs 0/1 (1 failed). The two ds-data failures are marked OWNED by 20261201T095452Z-ds-data-the-managed-ad-directory-never-settles.md and the ds__logs failure OWNED by 20261130T024358Z-ds-logs-the-managed-microsoft-ad-log-subscription--r2.md; all three are excluded here. The ds failure below is marked neither ALREADY FILED nor OWNED.

### ds
[mismatch] ds.ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens
  File "check_ds_ds_data_group_membership_refuses_duplicate_adds_and_reused_tokens.py", line 198, in run
    desc = _wait_for(describe, lambda d: d["Stage"] in _CREATE_DONE, budget_s=..., what="directory creation")
  File "...", line 37, in _wait_for
    raise AssertionError(f"{what}: still {value!r} after {budget_s:.0f}s")
  AssertionError: directory creation: still {'DirectoryId': 'd-003ba5fe5a', 'Name': '<generated>.example.com', 'ShortName': 'ORCHARD', 'Size': 'Small', 'Edition': 'Standard', 'Alias': 'd-003ba5fe5a', 'AccessUrl': 'd-003ba5fe5a.awsapps.com', 'Description': 'sim2real ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens', 'DnsIpAddrs': ['10.61.8.4', '10.61.9.4'], 'Stage': 'Requested', 'LaunchTime': <t>, 'StageLastUpdatedDateTime': <t>, 'Type': 'MicrosoftAD', 'VpcSettings': {'VpcId': <vpc>, 'SubnetIds': [<a>, <b>], 'SecurityGroupId': <sg>, 'AvailabilityZones': ['us-west-2a', 'us-west-2b']}, 'SsoEnabled': False, 'DesiredNumberOfDomainControllers': 2, 'RegionsInfo': {'PrimaryRegion': 'us-west-2'}, 'OsVersion': 'SERVER_2019', 'NetworkType': 'IPv4'} after 1s

_CREATE_DONE in the check is {Active, Inoperable, Impaired, Failed, Deleted} — the wait accepts ANY terminal stage, not just 'Active', and still never sees one. The generated directory id, host names, private addresses, VPC/subnet/security-group ids, timestamps and the clamped poll budget above are per-run values and are not requirements; the requirement is that a polling client observes the directory leave 'Requested' and settle.

Expected (AWS): after CreateMicrosoftAD in a VPC with one subnet in each of two placeable AZs, DescribeDirectories reports Stage leaving 'Requested' and settling at 'Active'; EnableDirectoryDataAccess then settles DescribeDirectoryDataAccess.DataAccessStatus from 'Enabling' to 'Enabled'; the scenario then grades the ds-data group-membership contract:
  - CreateUser x3 (alder, birch, cedar) and CreateGroup succeed; the first AddGroupMember makes alder the group's only member via ListGroupMembers.
  - A second AddGroupMember of 'alder' and of 'ALDER' are each HTTP 409 Error.Code 'ConflictException' with Message 'Member already exists in directory <DirectoryId> group.' (fixed prefix 'Member already exists in directory ', the DirectoryId from the request, fixed suffix ' group.').
  - An AddGroupMember carrying a ClientToken, replayed with the same request data, returns the identical response body and does not re-run the add; ListGroupMembers settles at exactly [alder, birch].
  - A RemoveGroupMember ClientToken reused for a DIFFERENT MemberName is HTTP 409 'ConflictException' with Message exactly 'Client token was used in a previous request to this API with different request data. Please use a different client token value.' — entirely fixed text — and the refused call leaves alder in the group (ListGroupsForMember still lists it).
  - Replaying that remove token with its original request data answers as it first did.
  - RemoveGroupMember of 'birch', no longer a member, is HTTP 404 'ResourceNotFoundException' with Message 'Member, group, or membership does not exist in directory <DirectoryId>.' (fixed prefix 'Member, group, or membership does not exist in directory ', the DirectoryId from the request, fixed suffix '.').
  - A late replay of the add token answers as it first did and does not re-add birch; after adding cedar the group lists exactly [alder, cedar] and ListGroupsForMember for birch does not include the group.
  - After removing alder the group lists exactly [cedar], and the add that was refused as a duplicate succeeds again.

Actual (emulator): not one of those assertions is reached. The check is killed in the ds creation-stage wait with the last observed Stage 'Requested'; no ds-data request is issued and the replay reports no status, error-code, message or shape divergence for the check.

Model evidence:
  ds (services/service-com-amazonaws-directoryservice-directoryservice-20150416/smithy-model/com-amazonaws-directoryservice-directoryservice-20150416.json): DirectoryStage = [Requested, Creating, Created, Active, Inoperable, Impaired, Restoring, RestoreFailed, Deleting, Deleted, Failed, Updating]; DirectoryDescription members include Stage -> DirectoryStage, StageReason, LaunchTime, StageLastUpdatedDateTime, VpcSettings, RegionsInfo, OsVersion, NetworkType; CreateMicrosoftAD -> {DirectoryId ^d-[0-9a-f]{10}$}.
  ds-data (services/service-com-amazonaws-directoryservicedata-directoryservicedata/smithy-model/com-amazonaws-directoryservicedata-directoryservicedata.json): AddGroupMember POST /GroupMemberships/AddGroupMember and RemoveGroupMember POST /GroupMemberships/RemoveGroupMember take DirectoryId @required @pattern ^d-[0-9a-f]{10}$, GroupName @required @length 1..64, MemberName @required @length 1..63, MemberRealm, ClientToken @idempotencyToken @length 1..128, and declare AccessDeniedException(403), ConflictException(409), DirectoryUnavailableException(400), ResourceNotFoundException(404), ThrottlingException(429), ValidationException(400), InternalServerException(500); ListGroupMembers is paginated {inputToken NextToken, outputToken NextToken, items Members}.

## Steps to Reproduce
1. Boot the emulator and create botocore clients for 'sts', 'ec2', 'ds' and 'ds-data' against it.
2. Build a VPC (e.g. 10.61.0.0/16) with one subnet in each of two Availability Zones that can hold a domain controller.
3. Call ds.create_microsoft_ad(Name='<label>.example.com', ShortName='ORCHARD', Password=<strong, three character classes>, Edition='Standard', Description=..., VpcSettings={'VpcId': <vpc>, 'SubnetIds': [<a>, <b>]}, Tags=[...]). Confirm the returned DirectoryId matches ^d-[0-9a-f]{10}$ (it does).
4. Poll ds.describe_directories(DirectoryIds=[<id>]) and read DirectoryDescriptions[0]['Stage']. Observe it is 'Requested' on the first probe and on every subsequent probe — it never advances to 'Creating'/'Created'/'Active' nor to any other terminal stage in {Active, Inoperable, Impaired, Failed, Deleted}, although every other member of the description is already populated.
5. Because of step 4, ds.enable_directory_data_access(DirectoryId=<id>) is never reached, DescribeDirectoryDataAccess is never polled to 'Enabled', and no ds-data call is made — the scenario ends with no verdict.
6. Replay the failing check id ds.ds-data-group-membership-refuses-duplicate-adds-and-reused-tokens and confirm it dies in the creation wait with "directory creation: still {...'Stage': 'Requested'...}".
7. Fix the ds directory-lifecycle stage machine so a created directory advances off 'Requested' and presents a settled 'Active' to a polling client within a realistic budget, keeping the Stage read by the DescribeDirectories projection consistent with that state (and the DataAccessStatus Enabling -> Enabled chain settling after EnableDirectoryDataAccess).
8. Confirm the ds-data responses themselves are right by walking the sequence once the directory is Active: AddGroupMember of an existing member (same case and upper case) -> 409 'ConflictException' Message 'Member already exists in directory <DirectoryId> group.'; a ClientToken replayed with the same request data -> the identical body and no repeated effect; a RemoveGroupMember ClientToken reused for a different MemberName -> 409 'ConflictException' Message 'Client token was used in a previous request to this API with different request data. Please use a different client token value.' with the membership untouched; RemoveGroupMember of a non-member -> 404 'ResourceNotFoundException' Message 'Member, group, or membership does not exist in directory <DirectoryId>.'; and after the member leaves, the previously refused add succeeds.
9. Re-replay the check id and confirm it reaches a verdict on the assertions in step 8 rather than dying in the directory-stage wait. Best resolved together with 20261201T095452Z-ds-data-the-managed-ad-directory-never-settles.md, 20261203T053808Z-ds-2-net-new-causes-the-simple-ad.md and 20261130T154254Z-ds-ec2-6-net-new-causes-a-new.md, which carry sibling check ids for the same stage-machine contract.

## Resolution: cause 1 of 1 DECLINED — the stage walk is observable and settles; what cannot be fitted is this check's own clamped poll budget

Filed here rather than left open because the stage behaviour the report calls missing is the
behaviour the emulator already has and already pins, and because the surface this scenario
exists to grade is now pinned too (one defect of it was found that way and fixed — below).
The check id still replays as a mismatch for the reason given here, so a reader of this file
should expect that rather than take it for a regression.

What the emulator does. `CreateMicrosoftAD` (like `CreateDirectory`, `ConnectDirectory` and
`CreateHybridAD`) persists the opening stage and stamps the first leg's due instant;
`state::advance_clock` materialises `Requested` -> `Creating` -> `Active` as the clock makes
each leg due, and nothing else moves it; `DescribeDirectories` projects `Stage` off that
record. A client that issues nothing but `DescribeDirectories` therefore observes the whole
walk and reads a settled `Active` within the two spans the service publishes, after which the
stage stays put however often it is read; `EnableDirectoryDataAccess` settles
`DataAccessStatus` on `Enabled` the same way. That is pinned, over a table of creates and
with every wait POLLED rather than slept through, by
`core/router/tests/all/ds_directory_create_settles_for_a_polling_client.rs`, which passes on
this checkout.

Why this check still cannot see it. Its creation wait reports a budget of 1 s
("still {...'Stage': 'Requested'...} after 1s"), i.e. a single probe issued immediately after
the create answered — the same clamp recorded for the sibling ids in
20261201T095452Z-ds-data-the-managed-ad-directory-never-settles.md, where shortening the whole
walk to 0.5 s still left both checks on the first stage and only a walk of ZERO length passed.
A create whose stage walk has no duration is a `Requested`/`Creating` stage no client can
observe, which contradicts the model (`CreateMicrosoftAD`'s whole output is `DirectoryId`; it
reports no status, and `DirectoryStage` declares `Requested` and `Creating` beside `Active`),
contradicts AWS (a Managed Microsoft AD build takes tens of minutes, so no AWS directory is
`Active` a quarter-second after the create), and removes the stage-gated refusals a sibling
scenario grades — 20261130T154254Z-ds-ec2-6-net-new-causes-a-new.md reads an instantly-`Active`
directory as the defect. The report itself calls the clamped poll budget a per-run value and
not a requirement; it is the one part of the recorded instance this fix does not fit.

What changed, so the contract the check exists to grade cannot regress silently. The whole
group-membership surface was driven through the data plane the way the scenario would have:
`services/service-com-amazonaws-directoryservicedata-directoryservicedata/tests/all/membership_set_is_state_derived.rs`
pins that a duplicate add is refused exactly while the group holds the member and is served
again once it has left, that a removal of a non-member is refused and removes nothing, and
that a replayed `ClientToken` answers as the call it first served without ever re-running its
effect — including a replay issued after that effect was reversed. Doing so exposed one real
divergence, now fixed in `state.rs`: `Directory::member_view` reported the member's
`SAMAccountName` as the spelling the `AddGroupMember` request happened to use, so a member
added as `ALDER` was listed as `ALDER` while the stored account is `alder`. A membership names
an OBJECT, so the name is read off that object's own record, as its SID already was.
