Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 77ebd325a3bd45e47ba9135ff434e01a99e7ca24

# After the 2009-04-15 DeleteDomain, ListExports refuses a domainName filter for exports it still lists unfiltered

_Filed: 2026-12-07T04:31:33Z_
_Operation: ListExports | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `77ebd325a3bd45e47ba9135ff434e01a99e7ca24`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListExports` resolves a `domainName` filter against the domain registry and answers `NoSuchDomainException` when the registry does not hold the name. Both the handler and the store document that this is safe because the registry always holds the domain of every stored export — "a domain this service ever exported is always resolvable" — which is what is supposed to keep the filter from refusing a domain whose summaries the same operation reports.

The crate breaks that invariant itself: the 2009-04-15 `DeleteDomain` this same endpoint serves removes the registry entry and consults nothing about stored exports, while the export records (and their `domain_name`) stay in the store forever. After `DeleteDomain("exported")`, an unfiltered `ListExports` still returns the summary whose `domainName` is `exported` and `GetExport` still reports that export, but `ListExports` with `domainName: "exported"` answers HTTP 400 `NoSuchDomainException` — exactly the "refusing a filter on a domain it reports summaries for" case the store's comment claims cannot happen.

## Evidence

The invariant the filter refusal rests on — services/service-com-amazonaws-simpledbv2-simpledbv2/src/ops/list_exports.rs:191-198:
```
        // A filter names a domain, so it is RESOLVED against the account's domain
        // registry before anything is enumerated: a name no domain of this account
        // carries is the modelled `NoSuchDomainException`, not an empty page ...
        // so a domain this service ever exported is always resolvable, while a domain
        // that exists with no exports still answers the empty list ...
```
and src/state.rs:561-564:
```
    /// The export's domain is recorded in the registry at the same time: an export can
    /// only be started for a domain that exists, so a stored record is itself evidence
    /// of its domain, and that is what keeps `ListExports` from refusing a filter on a
    /// domain it reports summaries for.
```
The code that breaks it — src/service/sdb_query_api/domains.rs:52-61:
```
    pub(super) fn delete_domain(&self, parameters: &QueryParameters, request_id: &str) -> Result<RtResponse, QueryApiError> {
        let domain_name = required_domain_name(parameters)?;
        let store = self.store()?;
        let _ = store.lock().delete_domain(domain_name);
```
and src/state/simpledb_domains.rs:280-282:
```
    pub fn delete_domain(&mut self, domain_name: &str) -> bool {
        self.domains.remove(domain_name).is_some()
    }
```
Nothing removes or re-registers the stored exports: `exports`/`export_order` are only ever pushed to (src/state.rs:565-579), and `has_domain` is a pure registry lookup (src/state.rs:459-461). Existing tests cover only never-created domains (tests/all/domain_existence.rs:210-225) and a held-but-unexported domain (tests/all/domain_existence.rs:264-289); no test exercises ListExports after DeleteDomain.

## Steps to Reproduce

1. Start the emulator and create a domain over the served 2009-04-15 query API: `POST /?Action=CreateDomain&DomainName=exported`.
2. Call StartDomainExport with `{"domainName":"exported","s3Bucket":"some-bucket"}` and keep the returned `exportArn`.
3. Call `POST /?Action=DeleteDomain&DomainName=exported` (served, always 200).
4. Call ListExports with no filter: the summary for the export of `exported` is still returned, and GetExport on the ARN still reports `domainName: exported`.
5. Call ListExports with `{"domainName":"exported"}`: HTTP 400 `NoSuchDomainException`, so the same operation refuses a filter on a domain it reports summaries for.
