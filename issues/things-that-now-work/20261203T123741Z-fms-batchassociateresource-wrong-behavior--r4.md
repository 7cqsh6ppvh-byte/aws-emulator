Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9ae2ccad54e27af92731da34867f7edbc083d1e4

# BatchAssociateResource double-counts a URI the request names twice when it weighs the membership bound, refusing a batch that would add one member

_Filed: 2026-12-03T12:37:41Z_
_Operation: BatchAssociateResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9ae2ccad54e27af92731da34867f7edbc083d1e4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler classifies every element of `Items` independently and pushes each admissible one onto a `Vec` (`associated`), which keeps duplicates. It then decides the stored-membership bound from that Vec by counting the entries the set does not already hold — so a URI the SAME call names twice counts as TWO additions.

The write that follows does not: `held` is a `BTreeSet` and the write is `membership.extend(associated)`, so the stored membership grows by the number of DISTINCT new URIs. The handler therefore refuses, with `LimitExceededException`, a call whose effect would have left the set at or below the bound.

This contradicts the rule the handler states in two places of its own — its module doc ("associating the same URI twice is the same association") and the comment directly above the arithmetic ("counting only what this call would ADD") — and the set semantics the crate's own test for the membership asserts. The model permits the input: `com.amazonaws.fms#IdentifierList` declares no `uniqueItems`, so a request may legitimately name one URI more than once, and nothing earlier in the handler deduplicates `Items` (the only earlier check is the per-call item count).

The sibling `BatchDisassociateResource` is unaffected: its per-item Vec is only used for `membership.remove(uri)`, which is idempotent, and it weighs no bound.

The fix is to count DISTINCT new URIs (the same thing the write adds), not Vec entries; the bound value itself is not in question.

## Evidence

The arithmetic, with the comment stating the rule it breaks — `services/service-com-amazonaws-fms-awsfms-20180101/src/ops/batch_associate_resource.rs:289-315`:
```
        let mut failed_items = Vec::new();
        let mut associated = Vec::new();
        for uri in &input.items {
            match crate::state::resource_set_item_failure_reason(...) {
                Some(reason) => failed_items.push(FailedItem {...}),
                None => associated.push(uri.clone()),
            }
        }

        // The stored membership is bounded too, counting only what this call
        // would ADD: re-associating a resource the set already holds changes
        // nothing, so it cannot be refused for crossing the bound.
        let added = associated
            .iter()
            .filter(|uri| !held.contains(*uri))
            .count();
        let holding = held.len();
        if holding + added > MAX_RESOURCES_PER_RESOURCE_SET {
```

The WRITE in the same handler, which dedupes — `batch_associate_resource.rs:334-336`:
```
        let mut membership = held;
        membership.extend(associated);
        crate::state::write_resource_set_resources(&mut store, &id, membership, now)
```
and `held` is a set — `services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:3227-3228`:
```
    /// The resource URIs the set holds right now.
    pub held: BTreeSet<String>,
```

The rule the same file states — `batch_associate_resource.rs:5-7`:
```
//! Associates resource URIs with a Firewall Manager resource set. A MUTATING
//! operation: the set's membership is a SET of URIs, so associating the same URI
//! twice is the same association.
```

The store's own writer doc agrees — `state.rs:647-651`: "A call that leaves the membership identical — associating a URI the set already holds, removing one it does not, or naming nothing at all — changed nothing, so the timestamp stays where it is: the membership is a SET, not a log of calls."

The model admits the input: `smithy_query(query="shape", shape="com.amazonaws.fms#IdentifierList")` returns `{"shape_id": "com.amazonaws.fms#IdentifierList", "type": "list", "member": {"target": "Identifier", "length": {"min": 1, "max": 2048}, ...}}` — no `uniqueItems`.

Test coverage: the crate asserts the SET semantics for the membership itself — `services/service-com-amazonaws-fms-awsfms-20180101/tests/all/resource_set_resources.rs:209-215`:
```
        Case {
            // Associating a URI twice is associating it once: the membership is a
            // SET, so the report carries it once too.
            name: "holds-a-resource-named-twice",
            resource_types: vec![state::RESOURCE_TYPE_EC2_INSTANCE],
            members: vec![instance(ACCOUNT, 9), instance(ACCOUNT, 9)],
        },
```
but no test exercises the bound with a repeated URI: grepping the suite for `MAX_RESOURCES_PER_RESOURCE_SET` returns no test hit, so this arithmetic is unpinned. The bound is `const MAX_RESOURCES_PER_RESOURCE_SET: usize = 500;` (`batch_associate_resource.rs:175`) and one call may carry at most `MAX_RESOURCE_SET_ITEMS_PER_CALL = 100` items (`state.rs:3194`).

## Steps to Reproduce

1. POST AssociateAdminAccount {"AdminAccount": "<emulator account>"} to open the administrator gate.
2. POST PutResourceSet with {"ResourceSet": {"Name": "bound", "ResourceTypeList": ["AWS::EC2::Instance"]}} and note the minted 22-character Id.
3. Fill the set to 499 members: five BatchAssociateResource calls (100, 100, 100, 100, 99) whose Items are distinct well-formed ARNs the classifier admits, e.g. "arn:aws:ec2:<request region>:<emulator account>:instance/i-0000000000000001" … "/i-0000000000000499". (A test may instead seed `store.resource_sets[id].resources` with 499 such URIs directly.)
4. POST BatchAssociateResource with {"ResourceSetIdentifier": "<id>", "Items": ["arn:aws:ec2:<region>:<account>:instance/i-0000000000000500", "arn:aws:ec2:<region>:<account>:instance/i-0000000000000500"]} — the SAME new URI twice.
5. Observed: HTTP 400 LimitExceededException, message "resource set <id> holds 499 of the maximum 500 resources, so 2 more cannot be associated"; the membership is left at 499.
6. Expected (the handler's own rule, and what the write would do): the call adds ONE member, leaving 500 — so it is accepted, exactly as the identical call naming that URI ONCE is accepted. Verify the contrast by repeating step 4 with a single occurrence of the URI: HTTP 200, and ListResourceSetResources then reports 500 members.
