Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge
Issue-Shape-Id: com.amazonaws.cloudfrontkeyvaluestore#CloudFrontKeyValueStore
Issue-Key: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge|run#10|EgressRefused|before = kvs.describe_key_value_store(KvsARN=kvs_arn)
Issue-Commit: 29545458f980dde1ec91918ea033bfe6de1a23d0

# cloudfront-keyvaluestore: the data-plane host a client DERIVES from the store's ARN resolves nowhere in an emulator run, so the KVS-at-the-edge check reaches no verdict — no emulator-side work is left for it

## Resolution

The emulator half of this cause is implemented and is now pinned end to end on the ASSEMBLED
emulator, where every service is mounted, by
`core/router/tests/all/cloudfront_key_value_store_derived_host.rs`: CloudFront's
`CreateKeyValueStore` mints the `arn:aws:cloudfront::<12-digit account>:key-value-store/<id>`
the endpoint resolution reads, a client polls that control plane to `READY`, and all six
data-plane operations (`DescribeKeyValueStore`, `GetKey`, `PutKey`, `ListKeys`, `UpdateKeys`,
`DeleteKey`) are answered from the one store the `KvsARN` names at every address that
resolution builds — the account-id-labelled loopback endpoint, the modelled default endpoint
host, the published regional host, a label naming another account, the absolute-form request
URI, and under both the `sigv4a` and the plain `sigv4` scope — with exactly one service
claiming each of them. The second suite drives the recorded chain to its end: the pair
written at the derived address is the pair a `cloudfront-js-2.0` function reads through
`cf.kvs()` and reports from `TestFunction`.

What remains is outside this repository and unchanged: the host is built CLIENT-side from the
`KvsARN`, and a run may dial only the endpoint under test, so the address never becomes a
request. Nothing the emulator can put in a well-formed `KvsARN` (twelve digits) makes the
derived host equal the bare authority, and the process certificate names only the loopback
addresses it is bound to (`vendor/server/src/tls_certificate_authority.rs`, read-only here),
so a labelled host would not verify either. The check reaches a verdict once a run resolves
`<label>.<endpoint-host>` to the endpoint under test.

> _Split out of
> `20261202T063641Z-cloudfront-2-net-new-causes-the-keyvaluestore-data.md` (cause 1 of 2) when
> cause 2 of that bundle (the `InvalidArgument` wording of the >1-KeyValueStoreAssociation
> refusal) was fixed. This record carries cause 1 alone, so the issue log does not report a
> check that still fails as working._

## Operation
DescribeKeyValueStore

## Description
Cause 1 of 1. The check `cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge`
creates a key value store through CloudFront's control plane, waits for it to reach `READY`,
and then makes its first `cloudfront-keyvaluestore` data-plane call. That call is never
emitted: the run's egress layer refuses the address the client resolved for it —
`CapabilityNotOffered: the target serves no address for <account-id>.<endpoint-host>` /
`egress refused: '<account-id>.<endpoint-host>' is not the endpoint under test
(<endpoint-host>)`. Nothing of `DescribeKeyValueStore`, `PutKey`, `GetKey` or the function's
store read at the edge is exercised.

AWS: the `cloudfront-keyvaluestore` endpoint rules resolve every one of the six data-plane
operations to a host built from the `KvsARN` the request carries — the ARN's account id
prepended as a leading DNS label to the endpoint authority the client was pointed at — and
real AWS answers on that virtual host through wildcard DNS. CloudFront's
`CreateKeyValueStore` returns the ARN that resolution reads.

Emulator, as it stands: the half of this that the emulator owns already holds, and is pinned
by tests.

* `CreateKeyValueStore` mints `arn:aws:cloudfront::<12-digit account>:key-value-store/<uuid>`
  — the form the model's `KeyValueStoreARN` pattern fixes, whose account segment is a DNS
  label.
* The key value store data plane answers a request on EVERY host it arrives under, the
  account-id-prefixed one included: it claims a request by its own model's published path
  space rather than by the host
  (`services/service-com-amazonaws-cloudfrontkeyvaluestore-cloudfrontkeyvaluestore/src/service.rs`,
  `can_handle`). All six operations are asserted at that address, over several authorities with
  and without the prefix, by
  `services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/tests/all/function_runtime_modules.rs::the_data_plane_answers_every_operation_on_the_account_id_prefixed_host`.
* A `cloudfront-js-2.0` function's `cf.kvs()` reads that same data-plane store
  (`services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/src/state/function_environment.rs`),
  so the edge behaviour the check wants is served once a request arrives.

Why it still fails, and why no emulator change reaches it: the host is built CLIENT-SIDE, by
the modelled endpoint rules, out of the `KvsARN` the caller passes — both branches of those
rules prepend the parsed ARN's account id as a label — and a run may dial only the endpoint
under test. No value the emulator can put in a well-formed `KvsARN` (the pattern requires
twelve digits) makes that derived host equal the bare authority, and the emulator can change
neither the client's resolution nor the run's name resolution. So this is not a refusal the
emulator answers (it answers that address when reached) and not a value it can shape: it is
blocked outside the emulator, in the client's endpoint resolution and the run's address
allowlist.

What would close it: an emulator run that resolves `<label>.<endpoint-host>` to the endpoint
under test — the same thing the sibling records below need for the `{AccountId}.` host prefix
of other services. Until then the check reaches no verdict however completely the data plane
is implemented.

Sibling open records of the same platform limitation, which do not carry this check id:
`20261116T223611Z-cloudfront-keyvaluestore-data-plane-is-unaddressable-the-sdk.md`,
`20261117T143723Z-cloudfront-cloudfront-keyvaluestore-s3-the-cloudfront-keyvaluestore-data.md`,
and the s3control `{AccountId}.`-prefix records.

## Evidence
Expected: after `CreateKeyValueStore` reaches `READY`, the `cloudfront-keyvaluestore` client
reaches the store's data plane; `DescribeKeyValueStore` answers `ItemCount` 0 and an `ETag`,
`PutKey` writes the key and reports `ItemCount` 1, `GetKey` reads the value back, and
`TestFunction` on a `cloudfront-js-2.0` function with one `KeyValueStoreAssociation` returns
that value in the response body.

Actual: `Error: CapabilityNotOffered: the target serves no address for
000000000000.127.0.0.1` / `simparity.egress.EgressRefused: egress refused:
'000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1)`. The refusal lands on the
first data-plane call, so `PutKey`, `GetKey` and `TestFunction` never run. (The account id and
the loopback authority are per-run values; the fixed part is that the derived host carries a
label ahead of the served authority.)

## Steps to Reproduce
1. `cloudfront.CreateKeyValueStore(Name=...)` and poll until `Status == READY`.
2. Build a `cloudfront-keyvaluestore` client against the emulator endpoint and call
   `DescribeKeyValueStore(KvsARN=<ARN from step 1>)`.
3. Observe that the client resolves `<account id from the ARN>.<endpoint authority>` and that
   the run refuses that address before any HTTP request exists.
4. For the emulator-side half, send the same six data-plane calls to that host directly: each
   is answered from the store's own state (the suite named above does exactly this).
