Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted
Issue-Key: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted|_outlast_lookback#29|Timeout|time.sleep(_POLL_INTERVAL_S)
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# ds__logs: the Managed Microsoft AD log-subscription forwarding lifecycle reaches no verdict — no domain-controller security event is ever forwarded into the subscribed CloudWatch Logs group

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLogSubscription

## Description
Cause 1 of 1: the scenario that proves a Directory Service log subscription forwards domain-controller security events into a CloudWatch Logs log group, withholds them while the subscription is deleted, and resumes when it is re-created, reaches no verdict against this emulator. Failing check: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted.

Related open issues that do NOT cover this check (the suite reported no owner for it): 20261127T095643Z-ds-data-every-managed-ad-data-plane-rejection.md (a Managed AD stays Stage 'Requested') and 20261113T164150Z-ds-3-net-new-causes-the-msad-stage.md (the MSAD stage chain settles late). This finding is the log-forwarding path and is filed separately; a fixer should re-replay the check id below.

AWS: Smithy (directoryservice-2015-04-16) models CreateLogSubscription{DirectoryId ^d-[0-9a-f]{10}$, LogGroupName length 1..512 pattern ^[-._/#A-Za-z0-9]+$}, ListLogSubscriptions{LogSubscriptions} and DeleteLogSubscription{DirectoryId}, each with an empty success output. The behaviour AWS documents around them: CreateMicrosoftAD returns a DirectoryId whose DescribeDirectories Stage advances to a terminal 'Active'; EnableDirectoryDataAccess drives DescribeDirectoryDataAccess DataAccessStatus to 'Enabled' so ds-data writes (CreateUser) are audited acts on the domain controller; once CreateLogSubscription names a log group whose CloudWatch Logs resource policy allows logs:CreateLogStream/logs:PutLogEvents to the service principal ds.amazonaws.com for that group, the directory's domain-controller security event log (including the 'Audit User Account Management' category, which records an account creation and names the SAMAccountName) is forwarded into that group and is readable via FilterLogEvents; ListLogSubscriptions then reports exactly that one association for the directory. AWS documents that log entries created before forwarding was enabled are NOT transferred, so an account created before the subscription never appears. DeleteLogSubscription removes the association (ListLogSubscriptions no longer reports it) and forwarding stops: an account created while the subscription is absent is never forwarded, not even retroactively once a new subscription is created, and the group's storedBytes does not advance. Re-creating the subscription resumes forwarding for accounts created after it. Recorded behavior only for the delivery latencies.

Emulator: the check produces no response evidence at all. The replay report records only `Error: Check timed out after 60.0s`, so no leg returned a verdict — not the directory reaching Stage 'Active', not DataAccessStatus reaching 'Enabled', not the positive-control forwarded event, not the withhold window, not the restore leg.

Why: a client that enables Directory Service log forwarding to audit its domain controllers gets no audit stream at all, and no answer either. Because nothing is ever delivered, the emulator cannot be distinguished from one that forwards everything, including entries that predate the subscription or that occur while it is deleted — exactly the leakage the subscription contract forbids. Any workflow that waits for a forwarded DC security event blocks indefinitely rather than failing.

Fix: the Directory Service log-subscription component — the CreateLogSubscription/ListLogSubscriptions/DeleteLogSubscription handlers and the directory state that drives domain-controller event generation and its delivery into CloudWatch Logs — must (a) advance a created Managed Microsoft AD to a terminal Stage so forwarding is meaningful, (b) emit a domain-controller security event for each audited ds-data account change and deliver it into the subscribed log group under the group's resource policy, and (c) start delivery only at subscription time and stop it on delete, with no retroactive backfill.

Traces: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted.

## Evidence
Expected (AWS): DescribeDirectories reports Stage 'Active' for the created Managed Microsoft AD; DescribeDirectoryDataAccess reports DataAccessStatus 'Enabled'; ListLogSubscriptions reports exactly [the created log group] for the directory; FilterLogEvents on that group returns at least one event whose message names the SAMAccountName created after CreateLogSubscription; no event names the account created before it; after DeleteLogSubscription no event names an account created during the absence window and the group's storedBytes does not advance; after re-creating the subscription an event naming the newly created account arrives.
Actual (emulator): `Error: Check timed out after 60.0s` — no leg of the lifecycle returned, so no directory stage, no data-access status, and no forwarded log event were observable at all.

## Steps to Reproduce
1. ds.CreateMicrosoftAD(Name=<fqdn>, ShortName, Password, Edition="Standard", VpcSettings with two subnets in distinct AZs) and poll ds.DescribeDirectories until Stage is terminal; expect 'Active'.
2. ds.EnableDirectoryDataAccess and poll ds.DescribeDirectoryDataAccess until DataAccessStatus is 'Enabled'.
3. logs.CreateLogGroup(/aws/directoryservice/<name>) and logs.PutResourcePolicy allowing logs:CreateLogStream and logs:PutLogEvents to Principal Service ds.amazonaws.com on arn:aws:logs:<region>:<account>:log-group:<name>:*.
4. ds-data.CreateUser(<pre-subscription SAMAccountName>), then ds.CreateLogSubscription(DirectoryId, LogGroupName) and ds.ListLogSubscriptions to confirm the association.
5. ds-data.CreateUser(<post-subscription SAMAccountName>) and poll logs.FilterLogEvents on the group for an event naming it.
6. Observe: the lifecycle never reaches that verdict — the check exhausts its budget before any forwarded event (or even the directory's terminal stage) is observable.
