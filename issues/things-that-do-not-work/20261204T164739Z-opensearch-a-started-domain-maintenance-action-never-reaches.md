Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearch.domain-maintenance-status-window-expiry
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: opensearch.domain-maintenance-status-window-expiry|run#10|AssertionError|assert final is not None, (
Issue-Commit: f923915b0521356efc58c707b98f615e1ddfc4c0

# opensearch: a started domain maintenance action never reaches a terminal Status — GetDomainMaintenanceStatus reports no SUCCESS/COMPLETED to a polling client inside its execution window

> _Note: this issue was identified against the code base at commit `f923915b0521356efc58c707b98f615e1ddfc4c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDomainMaintenanceStatus

## Description
One net-new root cause on service `opensearch`, grounded in the one failing opensearch check the replay report marked neither ALREADY FILED nor OWNED. (Two further opensearch failures in this run — opensearch.index-settings-unicode-analyzer-rejected and opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only — were excluded as NOT attributable to the emulator: each check mandates an unconditional sustained window longer than the harness's per-check cap (15 x 20 s sustained-refusal sampling, and an asserted 240 s persistence window), so they report "Check timed out after 60.0s" against any target and say nothing about fidelity. See the run summary.)

=== Cause 1 of 1: a domain maintenance action's Status never becomes terminal for the client that started it ===
Failing check: opensearch.domain-maintenance-status-window-expiry.

AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService, 2021-01-01) models the maintenance lifecycle as a status a client polls to a terminal value: StartDomainMaintenance (POST /2021-01-01/opensearch/domain/{DomainName}/domainMaintenance, Action: MaintenanceType = REBOOT_NODE | RESTART_SEARCH_PROCESS | RESTART_DASHBOARD, optional NodeId) answers HTTP 200 with MaintenanceId; GetDomainMaintenanceStatus (GET .../domainMaintenance?maintenanceId=...) answers HTTP 200 with Status (MaintenanceStatus: PENDING | IN_PROGRESS | COMPLETED | FAILED | TIMED_OUT), NodeId, Action, CreatedAt, UpdatedAt; ListDomainMaintenances (GET .../domainMaintenances) lists the recent actions with the same Status. No refusal is involved anywhere in this flow — every call is a 200. Recorded behavior only for the terminal VALUE and the pacing: a finished RESTART_SEARCH_PROCESS is reported as `SUCCESS` (a value outside the modelled MaintenanceStatus enum), ListDomainMaintenances shows the same action with that same status, and on AWS the action finishes inside a short execution window so a client polling GetDomainMaintenanceStatus on a steady cadence observes the terminal status with no further client-driven step (no second Start, no UpdateDomainConfig, nothing else is required to make it progress).

Emulator: StartDomainMaintenance(DomainName, Action=RESTART_SEARCH_PROCESS, NodeId from DescribeDomainNodes) is ACCEPTED and returns a MaintenanceId, but the action then never becomes terminal for its own caller: repeated GetDomainMaintenanceStatus calls for that MaintenanceId return a non-terminal Status for the whole execution window the client allots, so the check fails on `AssertionError: maintenance action never reached a terminal Status within its execution window, with no additional client-driven step issued` and neither the terminal-value assertion (Status == "SUCCESS") nor the ListDomainMaintenances row for the finished action is ever reached. Hypothesis: this is the same mechanism open issue 20261202T114152Z-opensearch-2-net-new-causes-every-transient-lifecycle.md describes in its Cause 1 — a transient status held for a fixed wall-clock span in services/service-com-amazonaws-opensearch-amazonopensearchservice/src/state.rs and materialised only once that span has elapsed (GetDomainMaintenanceStatus's handler advances the record only by what `settled_mut(..., now)` already owes at `now`) — but that issue carries a different replay key (opensearch.domain-maintenance-lifecycle, a Timeout inside `_wait_maintenance_terminal`) and the report marks THIS check neither ALREADY FILED nor OWNED, so it is filed here as its own live grounded example: the observable defect is not the pacing alone but that a maintenance action started by a client is never reported finished to that client, and never with AWS's `SUCCESS`.

Why: a client that uses the only documented way to wait for a maintenance action — start it, then poll GetDomainMaintenanceStatus for its MaintenanceId until the Status is terminal — makes no progress and concludes the node restart is hung, on a sequence AWS completes; any automation that gates a following step (re-enabling traffic, a second node's restart, a health assertion) on the terminal status, or that filters ListDomainMaintenances by Status, never proceeds. A client coded against AWS's recorded terminal value `SUCCESS` additionally never matches, since that value is never published.

Fix: the maintenance progression in the opensearch state module (the maintenance record and the settle path GetDomainMaintenanceStatus / ListDomainMaintenances read it through) — a started action must advance to its terminal status on the caller's NEXT read rather than after a wall-clock span, and the terminal status published for a completed action must be the value AWS reports (`SUCCESS`), consistently in both GetDomainMaintenanceStatus$Status and the ListDomainMaintenances row for the same MaintenanceId. Fixed text of nothing changes here: the flow is all HTTP 200, so the requirement is the status VALUE and when it is observable, not a message. MaintenanceId, NodeId, domain name and the timestamps are per-run values and are not part of the requirement.

Traces (example): opensearch.domain-maintenance-status-window-expiry.

## Evidence
Suite replay against the emulator built from this checkout: 325/368 passed (88.3%), 37 mismatched, 6 errored, 0 skipped. Service opensearch: 250/281 with 31 failures, 28 of them OWNED by an open issue or ALREADY FILED. Of the three remaining, one grounds this issue and two were excluded as not attributable (see Description).

[mismatch] opensearch.domain-maintenance-status-window-expiry
  File "check_opensearch_domain_maintenance_status_window_expiry.py", line 63, in run
    assert final is not None, (
  AssertionError: maintenance action never reached a terminal Status within its execution window, with no additional client-driven step issued

Path the check drove (all calls answered, none refused):
  1. CreateDomain(t3.small.search x3, gp3 10 GiB, account-root AccessPolicies) -> poll DescribeDomain until Processing=False.
  2. DescribeDomainNodes -> a NodeId.
  3. StartDomainMaintenance(DomainName, Action="RESTART_SEARCH_PROCESS", NodeId) -> ACCEPTED, MaintenanceId returned (the assertion below is downstream of this, so the start itself worked).
  4. GetDomainMaintenanceStatus(DomainName, MaintenanceId) polled every 5 s for the action's execution window, waiting for Status in {SUCCESS, COMPLETED, FAILED, TIMED_OUT}.

Expected (AWS): HTTP 200 with Status reaching the terminal value `SUCCESS` with no further client-driven step, then ListDomainMaintenances(DomainName) containing an entry whose MaintenanceId equals the started action's and whose Status is `SUCCESS`.
Actual (emulator): no read inside the window reported any terminal Status (`final` stayed None), so the terminal-status assertion and the ListDomainMaintenances assertion were never reached. The emulator never publishes `SUCCESS` for the finished action to the client that started it.

## Steps to Reproduce
1. git clone the repo and let the behavioral suite build and boot the emulator from it.
2. opensearch.CreateDomain(DomainName=<name>, ClusterConfig={InstanceType: t3.small.search, InstanceCount: 3}, EBSOptions={EBSEnabled: true, VolumeType: gp3, VolumeSize: 10}, AccessPolicies admitting the account root). Poll DescribeDomain until DomainStatus.Processing is false.
3. DescribeDomainNodes(DomainName=<name>) and take any DomainNodesStatusList[].NodeId.
4. StartDomainMaintenance(DomainName=<name>, Action="RESTART_SEARCH_PROCESS", NodeId=<that id>) -> note the MaintenanceId.
5. Poll GetDomainMaintenanceStatus(DomainName=<name>, MaintenanceId=<id>) every 5 s, issuing NO other call. Observe that Status never becomes terminal: AWS reaches `SUCCESS`.
6. ListDomainMaintenances(DomainName=<name>) and look for the entry with that MaintenanceId: AWS lists it with Status `SUCCESS`.
7. After the fix, the action must be terminal on the client's next read (not after a wall-clock span) and the published terminal status must be `SUCCESS` in both reads. Re-replay opensearch.domain-maintenance-status-window-expiry.
