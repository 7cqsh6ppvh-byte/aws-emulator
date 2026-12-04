Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.batch-write-item-and-delete-item-index-capacity-arms-follow-item-estate dynamodb.update-item-index-capacity-ladder-follows-key-vs-projected-change dynamodb.hot-partition-key-throttled-while-distributed-keys-at-same-rate-rejected
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.batch-write-item-and-delete-item-index-capacity-arms-follow-item-estate|_wait_active#6|AssertionError|raise AssertionError(f"table {table} did not reach ACTIVE with its GSI before the deadline")
Issue-Key: dynamodb.update-item-index-capacity-ladder-follows-key-vs-projected-change|_wait_active#6|AssertionError|raise AssertionError(f"table {table} did not reach ACTIVE with its GSI before the deadline")
Issue-Key: dynamodb.hot-partition-key-throttled-while-distributed-keys-at-same-rate-rejected|_paced_arm#16|Timeout|f.result()
Issue-Related: 20261129T190000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-suites-wait-and-one-batchwriteitem-shape.md
Issue-Related: 20261202T041207Z-dynamodb-4-net-new-causes-an-index-bearing.md
Issue-Commit: 16991b722

# dynamodb: a table with a secondary index still does not settle inside the checks' wait, and the paced hot-key load still runs out its budget (2 causes)

> _Provenance: these are causes 1 and 3 of
> `issues/things-that-now-work/20261129T190000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-suites-wait-and-one-batchwriteitem-shape.md`
> (itself a re-filing of causes 4 and 5 of `20261111T170613Z`). That report's cause 2 — one
> `BatchWriteItem` shape AWS refuses that was served 200 — is FIXED and its check replays green,
> so the report moved; these two are not, and are re-filed here with their own `Issue-Key` and
> `Issue-Trace-Ids` lines so their three checks are not recorded as working. Cause 1 of
> `20261202T041207Z` is the same defect as cause 1 below, over six more checks._

## Operation
DescribeTable / BatchWriteItem

## Description

Cause 1 of 2 — a table created with a global secondary index does not reach `ACTIVE` with that
index inside the two checks' wait, so both fail at setup, before any assertion about the
per-index capacity arms they exist to grade.
AWS: `CreateTable` answers `TableStatus` `CREATING`, and the table becomes `ACTIVE` with each
`GlobalSecondaryIndexes[].IndexStatus` `ACTIVE` shortly after; a client that waits on
`table_exists` and then confirms the index finds it already settled.
Emulator: the wait expires (`table <name> did not reach ACTIVE with its GSI before the
deadline`).
What FOUR fix attempts have now established, so whoever picks this up need not repeat it:
* It is not the statuses, not the table being absent, not `DescribeTable` waiting out the
  creation span, and not the 501 an index's `OnDemandThroughput` used to earn (the attempts
  recorded on `20261118T031500Z` and `20261129T190000Z`).
* Over the wire, a table and its index settle on the FIRST `DescribeTable` poll — 3.00 s, the
  one span this emulator compresses a clock-owed transition into, which that reader waits out —
  for one GSI, two GSIs, a GSI beside an LSI, `PROVISIONED` and `PAY_PER_REQUEST`,
  `ALL`/`KEYS_ONLY`/`INCLUDE` projections, a GSI keyed on the table's own attributes, a GSI
  beside a stream, a GSI carrying an on-demand ceiling, and the checks' own table-name shape in
  three Regions. That rule is pinned by `tests/all/secondary_index_first_poll.rs` and
  `tests/all/new_table_polling.rs`.
* The two remaining "it is something that accumulates" explanations are also ruled out, by
  measurement in the attempt that filed this report: writes to a table carrying a GSI and an LSI
  cost a FLAT ~0.5 ms per 1 KB item from 200 to 2000 items (nothing about seeding an item estate
  degrades as it grows), and the provisioned-capacity quota a create is held to is per-table
  only (`state::check_table_capacity_quota`), so a long suite run cannot push a later
  `CreateTable` over an account-wide total and have it refused.
What the next attempt needs: the requests these two checks actually send and the wait they
actually use — whether the index arrives with the create or through a later `UpdateTable`, how
long the helper gives it, and whether the helper swallows a `ClientError` from the create (which
would turn any refusal of the create, or any client-side timeout, into exactly this assertion).
Without that, no rule can be stated that is not a guess at the span.
Traces: dynamodb.batch-write-item-and-delete-item-index-capacity-arms-follow-item-estate,
dynamodb.update-item-index-capacity-ladder-follows-key-vs-projected-change.

Cause 2 of 2 — the paced hot-key load never reports an arm result inside the harness's 60 s
budget.
AWS: on a `PROVISIONED` table (3,000 RCU / 4,000 WCU), 2,500 writes/s of 1 KB items spread over
50 partition keys is admitted whole, while the same rate aimed at ONE partition key is throttled
at the per-partition-key ceiling, with `ThrottlingReasons` naming
`TableWriteKeyRangeThroughputExceeded` and the table's ARN.
Emulator: the admission RULE is implemented and pinned by
`tests/all/hot_partition_key_write_rate.rs` — one key is held to its ceiling's rate plus one
partition-second of credit, the same load spread over many keys is admitted whole, and the
single-item refusal names that ceiling and the table — but the check still ends `Check timed out
after 60.0s`, so no arm result is ever observed.
What the attempt that filed this report established:
* Where the per-request cost went, measured in-process: of the ~9.0 ms a 25 x 1 KB
  `BatchWriteItem` took, 4.1 ms was spent RE-READING the request body in the layers ahead of the
  operation (the deserialization layer 2.7 ms, the attribute-value member reader 0.5 ms, the
  clause scopes 0.5 ms, the latency series 0.5 ms) and 3.2 ms in the operation itself.
* That duplication is now gone: the body is read once per request and the reading is shared
  (`src/service/request_body_document.rs`), and a body that READS into the input as it stands is
  no longer asked the two questions only a body that does not read can answer
  (`src/service/request_layer.rs`). The same call now takes ~6.1–7.0 ms, so one client's
  sequential write rate went from ~2,600 to ~3,600–4,100 1 KB items/s — above the 2,500/s the
  probe offers, which means the offered rate is no longer the binding constraint.
* What remains is the check's own wall clock: the probe offers three 10 s arms with a warm-up
  and quiesce gaps between them (described on `issues/things-that-now-work/20261027T061147Z`),
  which is at or past the harness's 60 s cap before any emulator work is counted — and the two
  recorded interruption points agree, one inside the quiesce sleep (`run#15` at
  `time.sleep(_QUIESCE_S)`) and one inside an arm (`_paced_arm#16` at `f.result()`).
What the next attempt needs: whether this check can complete inside its budget at all — the
arms' schedule and the harness cap are both outside this emulator — and, if it can, what the
remaining per-item cost is (~280 us per 1 KB item, of which ~130 us is the operation's own work:
the item is cloned and canonicalized twice on the batch path, and the previous image is cloned
per write).
Traces: dynamodb.hot-partition-key-throttled-while-distributed-keys-at-same-rate-rejected.

## Evidence
Verbatim from the replay of the fix attempt that filed this report:
- `AssertionError: table sim2real-behav-ddbbwdl-3e6db42e5b81 did not reach ACTIVE with its GSI before the deadline`
- `AssertionError: table sim2real-behav-ddbupl-b450fd24cc1d did not reach ACTIVE with its GSI before the deadline`
- `Check timed out after 60.0s`
(The table names and the 60 s budget are that run's values; the settling of a table with its
index and the per-partition-key rate are the requirement.)

## Steps to Reproduce
1. Build and boot the emulator, then replay the three check ids in `Issue-Trace-Ids`.
2. For cause 1: `CreateTable` with one `GlobalSecondaryIndex`, then poll `DescribeTable` —
   locally this settles on the first poll, so the next attempt needs the checks' own request
   sequence and their wait.
3. For cause 2: drive 2,500 1 KB writes/s for 10 s in 25-item `BatchWriteItem` calls, once over
   50 partition keys and once over one, with single `PutItem` probes alongside, and measure
   whether the arms complete inside the budget.
