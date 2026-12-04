Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.validation-messages-are-customer-intelligible
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.validation-messages-are-customer-intelligible|_error#7|AssertionError|raise AssertionError(f'real AWS rejects this call, but it SUCCEEDED and returned {result!r}')
Issue-Related: 20261118T031500Z-dynamodb-a-secondary-index-table-never-reaches-active-and-updateitem-clause-overhead.md
Issue-Related: 20261205T000000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-checks-wait-and-the-paced-hot-key-load.md
Issue-Commit: a3ab195fc5eb983e3efe64ad285cb6c5857ef9e4

# dynamodb: a table with a secondary index still does not settle inside the suite's wait, one BatchWriteItem shape AWS refuses is still served, and the paced hot-key load still runs out its budget (3 causes)

> _Resolution: this report is the ONE cause of it that is fixed — cause 2, the `BatchWriteItem`
> shape AWS refuses that was answered 200. The shape the check sends is a `PutRequest` item whose
> string set lists one member twice, and the refusal it earned echoed that collection with its
> members unquoted where AWS double-quotes each of them. The item write path no longer has a
> rendering of its own: one renderer names a refused set's collection wherever the request carried
> it (`tests/all/duplicate_set_member_one_rendering.rs`), and
> `dynamodb.validation-messages-are-customer-intelligible` now replays green. Only that cause's
> `Issue-Key` and `Issue-Trace-Ids` line remain above._
>
> _Causes 1 and 3 below are NOT fixed. They are re-filed, with their own three `Issue-Key` and
> their `Issue-Trace-Ids` lines, as
> `issues/things-that-do-not-work/20261205T000000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-checks-wait-and-the-paced-hot-key-load.md`,
> so their three checks are not recorded as working; everything the fixing attempt established
> about each — including the measurements that rule out the remaining "something accumulates"
> explanations for cause 1, and the per-request cost breakdown and the body-reading refactor for
> cause 3 — is written down there. Read that file, not the two cause descriptions below, which
> are kept only for the provenance._
>
> _Provenance: these are causes 4, 6 and the wall-clock half of cause 5 of
> `20261111T170613Z-dynamodb-consumedcapacity-numbers-diverge-on-index-reads-and.md`. That
> report's causes 1, 2 and 3 are fixed and it now sits under `issues/things-that-now-work/`;
> these causes are not, and are re-filed here so their four remaining checks are not recorded
> as working. Their `Issue-Key` and `Issue-Trace-Ids` lines moved with them. Cause 1 of
> `20261118T031500Z` is the same defect as cause 1 below, over six more checks._

## Operation
BatchWriteItem (cause 2, the fixed one) / DescribeTable (cause 1, re-filed)

## Description

Cause 1 of 3 — RE-FILED, NOT FIXED: see
`issues/things-that-do-not-work/20261205T000000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-checks-wait-and-the-paced-hot-key-load.md`,
which carries this cause with everything four attempts have established about it. The original
description follows, for the provenance only.

A table created with a global secondary index does not reach `ACTIVE` with
that index inside the suite's wait, so two checks fail at setup, before any assertion about
the per-index capacity arms they exist to grade.
AWS: `CreateTable` answers `TableStatus` `CREATING`, and the table becomes `ACTIVE` with each
`GlobalSecondaryIndexes[].IndexStatus` `ACTIVE` shortly after; a client that waits on
`table_exists` and then confirms the index finds it already settled.
Emulator: the wait expires (`table <name> did not reach ACTIVE with its GSI before the
deadline`).
What two fix attempts have established, so whoever picks this up need not repeat it:
* It is not the statuses, not the table being absent, not `DescribeTable` waiting out the
  creation span, and not the 501 an index's `OnDemandThroughput` used to earn — each was built
  as a diagnostic and replayed, and each changed nothing (the first three in the attempt
  recorded on `20261118T031500Z`, the last in the attempt that filed this report, where the
  member is now implemented and reported).
* Over the wire, a table and its index settle on the FIRST `DescribeTable` poll — 3.00 s, the
  transient span this emulator compresses a clock-owed transition into, which that reader
  waits out — for one GSI, two GSIs, a GSI beside an LSI, `PROVISIONED` and `PAY_PER_REQUEST`,
  `ALL`/`KEYS_ONLY`/`INCLUDE` projections (including `INCLUDE` naming a table key, an index
  key, a repeated name and twenty names), a GSI keyed on the table's own attributes, a GSI
  beside a stream, a GSI carrying an on-demand ceiling, and the checks' own table-name shape
  in three Regions. An index ADDED by `UpdateTable` settles one span later, which a client has
  to poll through. Every index shape AWS refuses is refused here too.
* So what these checks wait on is not a `DescribeTable` answer this emulator can give
  differently. The only figure left is the span itself, and the one hard measurement of such a
  check's budget — `WorkflowIndex did not reach ACTIVE within 1s`, from the sibling report — is
  SHORTER than that span, which this emulator fixes at 3 s for a resource AWS returns in a
  non-terminal status.
What the next attempt needs: the requests these two checks actually send, and the wait they
actually use — whether the index arrives with the create or through a later `UpdateTable`, and
how long the helper gives it. Without that, no rule can be stated that is not a guess at the
span.
Traces: dynamodb.batch-write-item-and-delete-item-index-capacity-arms-follow-item-estate,
dynamodb.update-item-index-capacity-ladder-follows-key-vs-projected-change.

Cause 2 of 3 — FIXED. One `BatchWriteItem` request shape AWS refuses was answered HTTP 200
with `UnprocessedItems {}`.
AWS: the shape this check sends is refused with a 400 `ValidationException` whose message
names the concept the request broke.
Emulator: it succeeds.
The replay names neither the shape nor the message, and three attempts have now looked for it
(this report's, `20261103T042714Z` cause 10 and `20261103T065250Z` cause 2). What is already
refused, with the service's own sentence: a write request stating neither or both of
`PutRequest`/`DeleteRequest`, an empty or over-25 request map, an item or key off the table's
schema, an empty `Item` or `Key`, an empty set, a duplicate set member, an `AttributeValue`
with no member or with two, a non-true `NULL`, a text that is no number, an attribute name
over 64 KB, an empty key string, the nesting and item-size ceilings, a table addressed twice,
and an ARN of another Region. What is still served, and is served by AWS too: an empty String
or Binary value in a non-key attribute and inside a set, an empty list or map, `NULL` true, a
signed or exponent-form number, and a table addressed by its ARN. One asymmetry was found and
deliberately left for its own report rather than guessed at: a table ARN naming ANOTHER
account is resolved to this account's table, where AWS makes a cross-account access decision.
What the next attempt needs: the shape, or the message, disclosed from the recording.
Traces: dynamodb.validation-messages-are-customer-intelligible.

Cause 3 of 3 — RE-FILED, NOT FIXED: see
`issues/things-that-do-not-work/20261205T000000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-checks-wait-and-the-paced-hot-key-load.md`,
which carries this cause, the per-request cost breakdown asked for below and what the
body-reading refactor that answered it changed. The original description follows, for the
provenance only.

The paced hot-key load never reports an arm result inside the harness's 60 s
budget.
AWS: on a `PROVISIONED` table (3,000 RCU / 4,000 WCU), 2,500 writes/s of 1 KB items spread
over 50 partition keys is admitted whole, while the same rate aimed at ONE partition key is
throttled at the per-partition-key ceiling, with `ThrottlingReasons` naming
`TableWriteKeyRangeThroughputExceeded` and the table's ARN.
Emulator: the admission RULE is now implemented and pinned by
`tests/all/hot_partition_key_write_rate.rs` — one key is held to its ceiling's rate plus one
partition-second of credit, the same load spread over many keys is admitted whole, and the
single-item refusal names that ceiling and the table — but the check still ends `Check timed
out after 60.0s`, so no arm result is ever observed. The probe offers three 10 s arms with a
warm-up and quiesce gaps between them (described on
`issues/things-that-now-work/20261027T061147Z`), which is near or past the harness's own
budget before any emulator work is counted, and this emulator serves about 2,700 1 KB writes
per second through one table's store from a single client.
What the next attempt needs: whether the check can complete inside its budget at all, and —
if the offered rate is the binding constraint — a measurement of where the per-item cost of
the batch write path goes (about 0.33 ms per item in-process, beside 0.8 ms per request).
Traces: dynamodb.hot-partition-key-throttled-while-distributed-keys-at-same-rate-rejected.

## Evidence
Verbatim from the replay of the attempt that FIXED cause 2, where its check passes:
- `dynamodb.validation-messages-are-customer-intelligible` — passed; the duplicate-set-member
  row now reads
  `1 validation error detected: One or more parameter values were invalid: Input collection ["a", "a"] contains duplicates.`
  where it read `Input collection [a, a] contains duplicates.` before (`"a"` is the check's own
  input and only fills the template; the quoting and the separators are the requirement).

From the replay of the attempt that filed this report, for the two causes now re-filed:
- `AssertionError: table sim2real-behav-ddbbwdl-e3b8c7277986 did not reach ACTIVE with its GSI before the deadline`
- `AssertionError: table sim2real-behav-ddbupl-2cbeb800112b did not reach ACTIVE with its GSI before the deadline`
- `Check timed out after 60.0s`
(The table names and the 60 s budget are that run's values; the settling of a table with its
index, the refusal of a request AWS cannot serve, and the per-partition-key rate are the
requirement.)

## Steps to Reproduce
1. Build and boot the emulator, then replay the four check ids in `Issue-Trace-Ids`.
2. For cause 1: `CreateTable` with one `GlobalSecondaryIndex`, then poll `DescribeTable` —
   locally this settles on the first poll, so the next attempt needs the checks' own request
   sequence and their wait.
3. For cause 2: send the malformed `BatchWriteItem` that check sends and read the status.
4. For cause 3: drive 2,500 1 KB writes/s for 10 s in 25-item `BatchWriteItem` calls, once
   over 50 partition keys and once over one, with single `PutItem` probes alongside, and
   measure whether the arms complete inside the budget.
