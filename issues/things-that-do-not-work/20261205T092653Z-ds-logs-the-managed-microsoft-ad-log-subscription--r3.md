Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted
Issue-Key: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted|_outlast_lookback#29|Timeout|time.sleep(_POLL_INTERVAL_S)
Issue-Commit: b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19

# ds__logs: the Managed Microsoft AD log-subscription forwarding lifecycle still reaches no verdict — no directory/data-access/forwarding step converges inside the replay budget

> _Note: this issue was identified against the code base at commit `b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLogSubscription

## Description
One net-new root cause, grounded in the single failing check the suite report lists under `### ds__logs` (1/1 failed) and marks neither "ALREADY FILED" nor "OWNED by" any open issue.

SCOPE NOTE (read before changing code): the check reports only `Error: Check timed out after 60.0s`. Its own budgets (a 3600 s directory-Active wait, a 300 s DataAccessStatus wait, a 300 s forwarding lookback before each subscribe, a 900 s positive-control delivery poll, an absence window of at least 300 s and a 1800 s restore poll) all exceed the replay ceiling, so the replay proves only that nothing the check awaited had happened while it ran. NO HTTP status, error code or error message of the emulator diverges here: every call the emulator was asked it answered, and no refusal is being graded. Statements about WHICH wait blocks are labelled Hypothesis.

PRIOR WORK (neither covers this failure; both are resolved and the suite marks this check neither OWNED nor ALREADY FILED): 20261124T223818Z-ds-logs-the-managed-microsoft-ad-log-subscription.md and 20261130T024358Z-ds-logs-the-managed-microsoft-ad-log-subscription--r2.md both recorded the same scenario reaching no verdict. This is not a call those fixes left refused — it is the same asynchronous lifecycle still not converging, so it is recorded as a continuation rather than a new defect class.

Cause 1 of 1: the Managed Microsoft AD → CloudWatch Logs forwarding lifecycle never converges, so neither the positive control (a ds-data user creation forwarded into the subscribed log group as a domain-controller security event) nor either negative control (a user created before subscribing, and a user created while the subscription is deleted, must never be forwarded) nor the restore beat is ever observable.
Failing check ids for this cause: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted.

AWS: Smithy (directoryservice) CreateMicrosoftAD — required Name (DirectoryName, pattern ^([a-zA-Z0-9]+[\\.-])+([a-zA-Z0-9])+$), Password (sensitive), VpcSettings (DirectoryVpcSettings); optional ShortName, Description, Edition (DirectoryEdition enum), Tags; output DirectoryId (pattern ^d-[0-9a-f]{10}$); errors ClientException 400, DirectoryLimitExceededException 400, InvalidParameterException 400, UnsupportedOperationException 400, ServiceException 500. DescribeDirectories returns DirectoryDescriptions, each carrying Stage of the DirectoryStage enum (Requested, Creating, Created, Active, Inoperable, Impaired, Restoring, RestoreFailed, Deleting, Deleted, Failed, Updating) — a newly created directory must reach Stage 'Active'. CreateLogSubscription — required DirectoryId and LogGroupName (@length 1..512, pattern ^[-._/#A-Za-z0-9]+$), empty output; errors ClientException 400, EntityAlreadyExistsException 400, EntityDoesNotExistException 400, InsufficientPermissionsException 400, UnsupportedOperationException 400, ServiceException 500. ListLogSubscriptions returns LogSubscriptions of LogSubscription{DirectoryId, LogGroupName, SubscriptionCreatedDateTime}; DeleteLogSubscription takes DirectoryId only. The delivery itself is recorded behavior only (the model describes no CloudWatch side effect): with a log subscription in place and a CloudWatch Logs resource policy granting ds.amazonaws.com logs:CreateLogStream and logs:PutLogEvents on the group, a directory act audited under 'Audit User Account Management' (here a ds-data CreateUser) appears as a domain-controller security event in the subscribed log group, the event message embedding the SAM account name from the request; AWS documents that log entries produced BEFORE forwarding was enabled are not transferred, and after DeleteLogSubscription nothing more is forwarded (not even retroactively once a subscription is re-created). The directory id, FQDN, log group name and account names in any one run are per-run values, not requirements.

Emulator: no assertion of the check is reached; it ends on the replay ceiling (`Error: Check timed out after 60.0s`). Hypothesis (not attributable from this replay): the serial waits ahead of the first graded step consume the budget — CreateMicrosoftAD followed by polling DescribeDirectories for Stage 'Active', then EnableDirectoryDataAccess followed by polling DescribeDirectoryDataAccess for DataAccessStatus 'Enabled', then a 300 s lookback hold — and, as the two resolved issues above recorded for the same flow, the positive control would still not be satisfied with more time because no domain-controller security event is ever written into the subscribed log group.

Why: a client cannot distinguish 'log forwarding is off, so nothing arrives' from 'log forwarding is on and the emulator forwards nothing'. Every directory-audit workflow that depends on it — a compliance control proving DC security logs are being captured, an alert on account-management events, or the negative control proving that deleting the subscription stops delivery — reads as an empty log group in both arms, so the behavior it is meant to prove is inexpressible.

Fix: the directoryservice CreateLogSubscription/DeleteLogSubscription handlers and the forwarding side effect they own (a subscribed directory must write domain-controller security events naming the audited principal into the named CloudWatch Logs group, and must write nothing while no subscription exists), together with the directory and data-access state machines the flow polls (CreateMicrosoftAD → Stage 'Active', EnableDirectoryDataAccess → DataAccessStatus 'Enabled'), which must settle promptly enough for a polling client rather than only after a long dwell.

Traces: ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted ('Check timed out after 60.0s').

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 1156/1450 passed (79.7%), 229 mismatched, 65 errored, 0 skipped, bootstrap_signal false. Service heading '### ds__logs': 0/1 (0%), 1 failed, and the report marks that check neither OWNED nor ALREADY FILED.

Failing check, verbatim from the report:
[mismatch] ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted — Error: Check timed out after 60.0s

Expected (AWS):
1. CreateMicrosoftAD(Name=<fqdn>, ShortName, Password, Edition='Standard', VpcSettings={VpcId, SubnetIds:[two subnets in distinct AZs]}) returns a DirectoryId matching ^d-[0-9a-f]{10}$, and DescribeDirectories reports Stage 'Active'.
2. EnableDirectoryDataAccess then DescribeDirectoryDataAccess reports DataAccessStatus 'Enabled', so ds-data can produce an audited act.
3. With a log group and a logs:PutResourcePolicy statement allowing Principal {Service: ds.amazonaws.com} the actions logs:CreateLogStream and logs:PutLogEvents on arn:aws:logs:<region>:<account>:log-group:<group>:*, CreateLogSubscription(DirectoryId, LogGroupName) succeeds and ListLogSubscriptions(DirectoryId) returns exactly that one subscription.
4. A ds-data CreateUser issued AFTER subscribing produces a domain-controller security event in that log group whose message contains the new SAMAccountName (FilterLogEvents over the whole group finds it).
5. A user created BEFORE the subscription existed never appears — AWS documents that entries predating forwarding are not transferred.
6. After DeleteLogSubscription, ListLogSubscriptions no longer lists the group, a user created during that window never appears for at least 3x the measured delivery latency, and the group's storedBytes does not advance.
7. Re-creating the subscription restores delivery for a newly created user, while the two withheld users stay absent.

Actual (emulator): none of steps 1-7 is graded. The check is cut off at the 60 s replay ceiling with no assertion reached. No HTTP status, error code or error message diverges — the emulator refused nothing; what is missing is the asynchronous forwarding effect and timely settlement of the directory/data-access states the check polls. Directory ids, FQDNs, log group names, SAM account names and timestamps in any single run are per-run values and are not requirements.

Smithy consulted (directoryservice): CreateMicrosoftAD (required Name/Password/VpcSettings, output DirectoryId ^d-[0-9a-f]{10}$; errors ClientException, DirectoryLimitExceededException, InvalidParameterException, UnsupportedOperationException 400, ServiceException 500); DescribeDirectories (DirectoryDescriptions, paginated; DirectoryStage enum Requested|Creating|Created|Active|Inoperable|Impaired|Restoring|RestoreFailed|Deleting|Deleted|Failed|Updating); CreateLogSubscription (required DirectoryId, LogGroupName @length 1..512 pattern ^[-._/#A-Za-z0-9]+$; empty output; errors incl. EntityAlreadyExistsException, InsufficientPermissionsException); ListLogSubscriptions (LogSubscription{DirectoryId, LogGroupName, SubscriptionCreatedDateTime}); DeleteLogSubscription (required DirectoryId). The CloudWatch Logs delivery of DC security events is recorded behavior only.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay ds__logs.log-subscription-delivers-domain-controller-security-events-and-stops-when-deleted; it reproduces as 'Check timed out after 60.0s'.
2. Pick a VPC with two available subnets in distinct AZs and call ds CreateMicrosoftAD(Name=<unique>.example.com, ShortName=SIM2REAL, Password=<complex>, Edition=Standard, VpcSettings={VpcId, SubnetIds}). Poll DescribeDirectories(DirectoryIds=[<id>]) and record how long Stage takes to reach 'Active' (AWS: Active).
3. Call EnableDirectoryDataAccess(DirectoryId) and poll DescribeDirectoryDataAccess until DataAccessStatus settles; record the latency (AWS: 'Enabled').
4. logs CreateLogGroup(<group>) and logs PutResourcePolicy with a statement allowing Principal {Service: ds.amazonaws.com} logs:CreateLogStream + logs:PutLogEvents on arn:aws:logs:<region>:<account>:log-group:<group>:*.
5. ds-data CreateUser(DirectoryId, SAMAccountName=<pre>) and confirm DescribeUser finds it. Wait out the forwarding lookback.
6. ds CreateLogSubscription(DirectoryId, LogGroupName=<group>) and assert ListLogSubscriptions(DirectoryId) returns exactly that group.
7. ds-data CreateUser(DirectoryId, SAMAccountName=<post>), then poll logs FilterLogEvents over <group> (all streams, all pages) for an event whose message contains <post>.
   -> AWS: such an event arrives; record the latency L.
   -> Emulator: observe whether any event ever arrives.
8. Re-scan the group for <pre>.
   -> AWS: never present.
9. ds DeleteLogSubscription(DirectoryId); confirm ListLogSubscriptions no longer lists <group>; record storedBytes; ds-data CreateUser(SAMAccountName=<held>) and for max(3L, 300s) assert no event names <held> and storedBytes does not advance.
10. ds CreateLogSubscription(DirectoryId, LogGroupName=<group>) again, ds-data CreateUser(SAMAccountName=<back>), and poll for an event naming <back>; then confirm <pre> and <held> are still absent.
11. Re-replay the check id in trace_ids with per-wait timing recorded, to confirm the fix and to settle which wait blocks.
