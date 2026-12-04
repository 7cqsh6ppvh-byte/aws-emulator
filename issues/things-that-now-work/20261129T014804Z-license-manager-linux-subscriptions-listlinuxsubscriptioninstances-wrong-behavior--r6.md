Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 7042c264aa3b603187531e209351381f28d09a03

# A truncated discovery pass keeps reporting a terminated instance as running

_Filed: 2026-11-29T01:48:04Z_
_Operation: ListLinuxSubscriptionInstances | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `7042c264aa3b603187531e209351381f28d09a03`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The discovery pass establishes, per instance, that a TERMINATED instance is gone — `inventory_instance` drops it — and the two write paths then treat that established fact differently:

* a COMPLETE region pass (`record_discovery_pass`) deletes every stored record of the Region before inserting what it found, so the stale record of the now-terminated instance disappears;
* a TRUNCATED region pass (`merge_discovery_pass`) only INSERTS what it found, so the earlier record — whose stored `Instance$Status` is still `running` — survives.

Because `running_discovered_instances_in_order` filters on the STORED status, `ListLinuxSubscriptionInstances` goes on reporting that instance as a running instance (and `ListLinuxSubscriptions` goes on counting it in `Subscription$InstanceCount`) indefinitely. The merge path's own doc justifies keeping records the pass "did not reach" — but this instance WAS reached, on a page the owner answered, and the pass did establish it is gone; the terminated-instance fact is simply discarded on that path.

This is not an exotic corner: `complete` requires `reached_end && answered && from.is_none()`, so a Region holding more discoverable instances than one pass may record (`MAX_DISCOVERED_INSTANCES`) is Truncated on EVERY pass — the pass that walks the remainder resumes with `from = Some(..)`, which is Truncated by definition — so for such a Region no pass ever removes a record and a terminated instance is reported as running forever. A single failed `DescribeImages` hop (`answered = false`) truncates a pass the same way.

## Evidence

The pass establishes the instance is gone — `src/state/discovery.rs:559`:
```
/// The inventory facts of one instance EC2 reported, or `None` when it is not an instance
/// of `region` this pass can place a subscription on: a terminated one (gone), ...
```
and `src/state/discovery.rs:572`: `if status == INSTANCE_STATE_TERMINATED { return None; }` — so the terminated instance is absent from `found`.

The two write paths, `src/state/discovery.rs:287-297`:
```
        match read.pass {
            // The Region's whole inventory was read, so these records are what it holds.
            RegionPass::Complete(found) => {
                state.lock().record_discovery_pass(region, found, now);
            }
            // Only part of it was read, so the rest of what an earlier pass found there is
            // still the best evidence about it and is kept.
            RegionPass::Truncated(found) => {
                state.lock().merge_discovery_pass(found, now);
            }
        }
```
Complete drops the stale record — `src/state.rs:645-651`:
```
        let timestamped = self.timestamped(found, now);
        self.discovered_instances
            .retain(|_, record| record.region != region);
        for record in timestamped {
            self.discovered_instances
                .insert(record.instance_id.clone(), record);
```
Truncated does not — `src/state.rs:666-674`:
```
    pub fn merge_discovery_pass(&mut self, found: Vec<DiscoveredInstanceRecord>, now: SystemTime) {
        let discovered = self.discovered_regions();
        for record in self.timestamped(found, now) {
            if !discovered.contains(&record.region) {
                continue;
            }
            self.discovered_instances
                .insert(record.instance_id.clone(), record);
```
whose own justification only covers records the pass never reached — `src/state.rs:657-660`:
```
    /// What a pass that stopped before the end of a Region's inventory records: it did not
    /// establish that the instances it did not reach are gone, so an earlier pass's records
    /// for them stay the best evidence there is
```
The stale record is then reported, because the report reads the STORED status — `src/state.rs:613-618`:
```
    pub fn running_discovered_instances_in_order(&self) -> Vec<DiscoveredInstanceRecord> {
        self.discovered_instances
            .values()
            .filter(|record| record.is_running())
```
and the model says this operation reports running instances only — `smithy_query(query="doc",shape="ListLinuxSubscriptionInstances")`: "Lists the running Amazon EC2 instances that were discovered with commercial Linux subscriptions."; `Subscription$InstanceCount`: "The total amount of running instances using this subscription."

Reachability — `src/state/discovery.rs:494`: `let complete = reached_end && answered && from.is_none();`, with the budget at `src/state/discovery.rs:130`: `pub const MAX_DISCOVERED_INSTANCES: usize = 1_000;`

Test coverage: the termination rule is pinned only for COMPLETE passes over tiny fleets — `tests/all/discovery_from_ec2.rs:668` `the_count_is_the_running_instances_and_a_terminated_one_is_gone` and `tests/all/discovery_from_ec2.rs:891` `a_fleet_that_changed_while_discovery_was_off_is_reported_as_it_is_now` (3 and 2 instances). `tests/all/discovery_partial_inventory_read.rs` exercises the truncated path but never terminates an instance (no occurrence of `terminat` in that file), so nothing pins this combination.

## Steps to Reproduce

1. Call UpdateServiceSettings with LinuxSubscriptionsDiscovery=Enabled and SourceRegions=[us-east-1].
2. In that Region, launch more than MAX_DISCOVERED_INSTANCES (1000) EC2 instances from an AMI whose PlatformDetails names a Linux subscription (e.g. Red Hat Enterprise Linux), so every discovery pass over the Region is RegionPass::Truncated (`complete = reached_end && answered && from.is_none()` is false).
3. Call POST /subscription/ListLinuxSubscriptionInstances and note one reported instance id I with Status "running".
4. Terminate instance I through EC2 and wait until EC2 reports it `terminated`.
5. Call POST /subscription/ListLinuxSubscriptionInstances again (repeatedly, so further passes read the page I sat on): I is still reported with Status "running", and POST /subscription/ListLinuxSubscriptions still counts it in the subscription's InstanceCount.
6. Expected: once a pass has read the page carrying I and seen it terminated, I is no longer an element of the running-instance report, exactly as it is dropped by the complete-pass path.
