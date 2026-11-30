Issue-Severity: HIGH
Issue-Gap-Class: event-propagation
Issue-Commit: b5e1d5eea51119ae50d3264353b0c05ff5481d1c

# A Region opted in through EnableRegion is still published and gated as not-opted-in by EC2, so the opt-in never leaves the account crate's store

_Filed: 2026-11-30T00:44:42Z_
_Operation: EnableRegion | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `b5e1d5eea51119ae50d3264353b0c05ff5481d1c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

EnableRegion records the opt-in in the account crate's own store (`Account::region_opt_status`), where `GetRegionOptStatus`/`ListRegions` then report `ENABLING` → `ENABLED`, and the DynamoDB endpoint gate reads that very store so a Region enabled through this API starts serving DynamoDB requests. Amazon EC2, the service this repo designates as the one that PUBLISHES each Region's opt-in status, does not read that store at all: `region_opt_in_status` is a pure function of the Region code that answers `not-opted-in` for every opt-in Region forever, and the pre-dispatch gate built on it (`region_is_enabled_for_account` → `region_refusal`) keeps refusing every EC2 request signed for that Region with `AuthFailure`.

The consequence is that after a successful `EnableRegion` (and after its transition settles) the emulator holds two contradictory answers to one documented fact — "which Regions can this account use": the Account API and DynamoDB say the Region is usable, while EC2's `DescribeRegions` still reports `OptInStatus: not-opted-in` for it and EC2's endpoint in that Region answers nothing but `AuthFailure`. EC2's own comment states the premise that makes this correct — "this emulator holds no account-level opt-in store" — and that premise is false: this service holds exactly such a store, writes it from `EnableRegion`/`DisableRegion`, and another crate already reads it. `DisableRegion` is unobservable in EC2 for the same reason (EC2 already reports every opt-in Region as off).

## Evidence

The account service WRITES and OWNS the opt status:
- services/service-com-amazonaws-account-account/src/state.rs:57-61 — "The Region opt-in slice hangs off that same record: [`Account::region_opt_status`] holds the opt status of every Region the account has been opted into or out of, which `EnableRegion` and `DisableRegion` write and `GetRegionOptStatus` and `ListRegions` report."
- services/service-com-amazonaws-account-account/src/ops/enable_region.rs:236-243 — `RegionOptState::Disabled => { account.region_opt_status.insert(region_name, RegionOptState::Enabling { ready_at: now + crate::state::REGION_OPT_TRANSITION }); }`

EC2 contradicts it on a FALSE premise:
- services/service-com-amazonaws-ec2-amazonec2/src/state/local_gateways_and_filter_patterns.rs:285-287 — "Every OTHER Region requires one the account has to make, and this emulator holds no account-level opt-in store — EC2 has no operation that opts a Region in or out (that is the Account API's `EnableRegion`) — so this account has made NONE of them and every opt-in Region is reported `not-opted-in`."
- same file:293-299 — `pub fn region_opt_in_status(region: &str) -> &'static str { if partition_prefix_of(region).is_some() || REGIONS_ENABLED_BY_DEFAULT.contains(&region) { OPT_IN_NOT_REQUIRED } else { OPT_IN_STATUS_NOT_OPTED_IN } }` (no engine, no store, so no EnableRegion can change it)
- same file:314-316 — `pub fn region_is_enabled_for_account(region: &str) -> bool { !is_catalog_region(region) || region_opt_in_status(region) != OPT_IN_STATUS_NOT_OPTED_IN }`
- services/service-com-amazonaws-ec2-amazonec2/src/service.rs:1013-1025 — `fn region_refusal(...) { ... if crate::state::region_is_enabled_for_account(&region) { return None; } ... code: crate::state::AUTH_FAILURE ... message: crate::state::REGION_NOT_ENABLED_MESSAGE ... }`

The repo's own rule, and the pattern that already honours this store:
- core/router/tests/all/dynamodb_endpoint_honours_the_region_opt_in_ec2_publishes.rs:13-19 — "This suite lives beside the router because the rule spans three services that must agree about ONE fact — which Regions this account can use: Amazon EC2 publishes each Region's opt-in status (`DescribeRegions`), the Account API owns the opt-in itself (`EnableRegion` / `DisableRegion` / `GetRegionOptStatus`), and the DynamoDB endpoint is gated on it. A Region one of them publishes as needing an opt-in and another knows nothing about is the defect this suite pins"
- services/service-com-amazonaws-dynamodb-dynamodb-20120810/src/state/region_opt_in.rs:14-20 — "Which Regions are on for an account is NOT this service's state: the Account API owns it (`EnableRegion`, `DisableRegion`, `GetRegionOptStatus`), so the status is read from that service's store on the shared engine — the same place `GetRegionOptStatus` answers from ... A Region enabled through that API therefore serves this service's requests from the moment its opt-in settles"; same file:50-73 reads `account::state::service_state(engine)` and `record.region_opt_state(region, kind, at)`.

Test coverage: the account crate's own suites (tests/all/region_opt_in.rs, tests/all/region_opt_in_listing.rs) assert the opt-in only inside this service, and the DynamoDB gate is covered by core/router/tests/all/dynamodb_endpoint_honours_the_region_opt_in_ec2_publishes.rs; no test re-reads EC2's `DescribeRegions` opt-in status, or calls EC2 in the Region, after an `EnableRegion`, which is why the disagreement is unpinned.

## Steps to Reproduce

1. Boot an emulator mounting EC2, the Account API and DynamoDB over one shared engine, as core/router/src/lib.rs:134 does.
2. POST /enableRegion with {"RegionName": "af-south-1"} (an opt-in Region of REGION_CATALOG) — answers 200.
3. Wait past crate::state::REGION_OPT_TRANSITION (500 ms) and POST /getRegionOptStatus with {"RegionName": "af-south-1"} — answers RegionOptStatus "ENABLED".
4. Call EC2 DescribeRegions (ec2Query, signed for us-east-1) with AllRegions=true and RegionNames.1=af-south-1 — the row still reports OptInStatus "not-opted-in", because region_opt_in_status ignores the account store.
5. Send any EC2 action signed for af-south-1 — service.rs:region_refusal answers AuthFailure "AWS was not able to validate the provided access credentials", although the account has opted that Region in.
6. Send a DynamoDB request to af-south-1 — it is served, because region_opt_in.rs reads the account store. The three services now disagree about one fact.
