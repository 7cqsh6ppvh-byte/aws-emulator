Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: customer-profiles.cp-update-domain-advances-lastupdatedat-and-preserves-createdat
Issue-Shape-Id: com.amazonaws.customerprofiles#CustomerProfiles_20200815
Issue-Key: customer-profiles.cp-update-domain-advances-lastupdatedat-and-preserves-createdat|run#7|AssertionError|assert updated["LastUpdatedAt"] > before["LastUpdatedAt"], (
Issue-Commit: 75acf95849dbf51ab5840566d83c642f1f2bd4a4

# UpdateDomain leaves LastUpdatedAt unchanged when the update lands in the same whole second as the previous write (whole-second timestamp truncation collapses the advance)

> _Note: this issue was identified against the code base at commit `75acf95849dbf51ab5840566d83c642f1f2bd4a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateDomain

## Description
THIS ISSUE HAS 1 CAUSE; it must be fixed before the issue is closed.

Cause 1 of 1: UpdateDomain's LastUpdatedAt does not advance past the value the domain already reported, because every `timestamp` member of this service is serialized at whole-second granularity, so a write that lands in the same second as the preceding one is indistinguishable from it.

AWS: Smithy UpdateDomain -> http {method: PUT, uri: /domains/{DomainName}, code: 200}; output UpdateDomainResponse declares CreatedAt and LastUpdatedAt as **required** members targeting the service's `timestamp` shape, documented as "The timestamp of when the domain was created" and "The timestamp of when the domain was most recently edited". On AWS each successful UpdateDomain re-stamps LastUpdatedAt to the instant of that edit and never moves CreatedAt, and the value a client reads back is strictly later than the LastUpdatedAt the domain reported before the edit — that is exactly what the recorded behavior shows: the check (recorded against live customer-profiles) creates a domain, reads GetDomain, calls UpdateDomain(DefaultExpirationDays=500) and observes updated["LastUpdatedAt"] > before["LastUpdatedAt"] with updated["CreatedAt"] == before["CreatedAt"], then confirms it in a follow-up GetDomain. Both calls are consecutive API calls, so AWS's reported LastUpdatedAt moves forward for them. The `timestamp` shape carries no @timestampFormat, so restJson1 serializes it as epoch seconds (recorded behavior only for the granularity of that number).

Emulator: status 200 and DefaultExpirationDays/CreatedAt are correct, but the returned LastUpdatedAt equals the pre-update value — replay reports "UpdateDomain left LastUpdatedAt at datetime.datetime(2026, 12, 1, 23, 27, 10, tzinfo=tzlocal()), not later than datetime.datetime(2026, 12, 1, 23, 27, 10, tzinfo=tzlocal())" (the date/time shown is this run's clock reading and is not a requirement; the requirement is that the two values are not equal). The handler does write the new instant (services/service-com-amazonaws-customerprofiles-customerprofiles-20200815/src/ops/update_domain.rs:242 `let now = SystemTime::now();` and :295 `domain.last_updated_at = now;`), but the value is rendered through crate::state::to_date_time (services/.../src/state.rs:2629-2634), which drops the sub-second part entirely via `DateTime::from_secs(as_epoch_seconds(since_epoch.as_secs()))`. In the emulator the create and the update complete inside one wall-clock second, so the truncated LastUpdatedAt is byte-identical to the one the create reported and the edit is invisible. The same truncation applies to the LastUpdatedAt GetDomain serves afterwards.

Why: a client that uses LastUpdatedAt to detect that its write landed, to order concurrent edits, to invalidate a cache, or as an optimistic-concurrency/ETag-like token sees an unchanged "most recently edited" timestamp after a successful UpdateDomain. Against AWS the value moves forward on every edit, so such a client concludes its update was lost (or re-applies it, or keeps serving a stale domain configuration) even though the configuration did change — DefaultExpirationDays really is 500 while the domain claims it was never edited.

Fix: the service's timestamp representation and the domain record behind it — crate::state::to_date_time in services/service-com-amazonaws-customerprofiles-customerprofiles-20200815/src/state.rs plus the `last_updated_at` write in src/ops/update_domain.rs. The reported LastUpdatedAt of a successful edit must be observably later than the value the domain reported before that edit (either by serving the instant at a granularity that preserves the ordering of consecutive writes, or by advancing the stored instant to at least one reported tick past the value already published for that domain). Note the interaction with the already-FIXED issue 20261127T100509Z-customer-profiles-read-responses-serialize-timestamps-with-sub, which is what introduced whole-second truncation for every `timestamp` member of this service: whatever granularity is served, two consecutive writes must not collapse onto the same reported value. This is not a refusal — the call answers 200 — so it is a new behavioral defect, not a reopening of that issue.

Traces: customer-profiles.cp-update-domain-advances-lastupdatedat-and-preserves-createdat (behavioral suite simparity-behavioral-aws-v1).

## Evidence
Behavioral suite simparity-behavioral-aws-v1, emulator up (61/68 checks passed).

### customer-profiles
#### [mismatch] customer-profiles.cp-update-domain-advances-lastupdatedat-and-preserves-createdat
  File "check_customer_profiles_cp_update_domain_advances_lastupdatedat_and_preserves_createdat.py", line 41, in run
    assert updated["LastUpdatedAt"] > before["LastUpdatedAt"]
  AssertionError: UpdateDomain left LastUpdatedAt at datetime.datetime(2026, 12, 1, 23, 27, 10, tzinfo=tzlocal()), not later than datetime.datetime(2026, 12, 1, 23, 27, 10, tzinfo=tzlocal())

The check's earlier assertions passed: UpdateDomain echoed DefaultExpirationDays 500 and CreatedAt unchanged. Only the strict advance of LastUpdatedAt failed. (The 2026-12-01T23:27:10 reading is this run's clock; the divergence is that the two values are EQUAL, not the instant itself.)

Model evidence: smithy_query query=operation operation=UpdateDomain,GetDomain on services/service-com-amazonaws-customerprofiles-customerprofiles-20200815/smithy-model/com-amazonaws-customerprofiles-customerprofiles-20200815.json — UpdateDomainResponse/GetDomainResponse both declare CreatedAt and LastUpdatedAt as required `timestamp` members (no @timestampFormat -> restJson1 epoch seconds); UpdateDomain is PUT /domains/{DomainName} with success code 200.

Code evidence: src/ops/update_domain.rs:242,295 stamp `domain.last_updated_at = SystemTime::now()`; src/state.rs:2629-2634 `to_date_time` renders it as `DateTime::from_secs(as_epoch_seconds(since_epoch.as_secs()))`, discarding the sub-second component, so two writes inside one second report the same LastUpdatedAt.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Run the behavioral suite (simparity-behavioral-aws-v1) and replay check customer-profiles.cp-update-domain-advances-lastupdatedat-and-preserves-createdat.
3. Equivalent manual reproduction against the emulator:
   a. cp.create_domain(DomainName=<name>, DefaultExpirationDays=366)
   b. before = cp.get_domain(DomainName=<name>)
   c. updated = cp.update_domain(DomainName=<name>, DefaultExpirationDays=500)  # issue it immediately, within the same wall-clock second
   d. assert updated["CreatedAt"] == before["CreatedAt"]  (passes today)
   e. assert updated["LastUpdatedAt"] > before["LastUpdatedAt"]  -> FAILS today: the two values are identical.
   f. after = cp.get_domain(DomainName=<name>); after["LastUpdatedAt"] must equal updated["LastUpdatedAt"] and still be later than before["LastUpdatedAt"].
4. The fix is confirmed when step (e) holds without inserting any sleep between (b) and (c), and (d)/(f) still hold.
