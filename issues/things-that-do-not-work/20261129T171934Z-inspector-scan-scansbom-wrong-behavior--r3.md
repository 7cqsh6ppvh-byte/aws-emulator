Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: da2975cde305cc29851a838d9ff131fdc048420b

# The recorded ScanRecord.finding_ids contradicts its own documented contract for INSPECTOR_ALT: wrong order and one entry per match where the response lists one node per advisory

_Filed: 2026-11-29T17:19:34Z_
_Operation: ScanSbom | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `da2975cde305cc29851a838d9ff131fdc048420b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ScanRecord.finding_ids` is documented as "The vulnerability ids reported, in the order the response lists them". The handler fills it from the `findings` vector for EVERY output format, i.e. one entry per MATCH (component x advisory) in component-position order. That holds for `INSPECTOR` and `CYCLONE_DX_1_5`, whose `vulnerabilities[]` is exactly `findings.iter().map(..)`, but it is false for `INSPECTOR_ALT`, where the same handler deliberately builds a different list:

1. ORDER: the `INSPECTOR_ALT` nodes are produced from a `BTreeMap` keyed `(cve_id, package_type, distribution, package_name)`, and the handler's own comment says "The key also orders the nodes (by id, then by the package)". So the response enumerates advisories by id while `finding_ids` enumerates them by the affected component's position in the document walk. Two components whose advisory ids sort the opposite way round from their positions produce a record whose order is the reverse of the response's.
2. MULTIPLICITY: `INSPECTOR_ALT` collapses every match of one advisory into ONE node (`inspector_alt_vulnerability(matches)` -> one node carrying `vulnerablePackages[]` for all of them), so a document with two components affected by the same advisory is answered one node while the record stores the same id twice. The crate already knows about the collapse and says so for the sibling field — `findingCount` "counts MATCHES ... which is the `vulnerabilities` length in the `INSPECTOR` form and at least it in `INSPECTOR_ALT`, where the matches of one advisory share a node" — but the record's field, which claims to mirror the response, was not given the same treatment.

The grouping and the node order of `INSPECTOR_ALT` are pinned as correct by the suite (tests/all/scan_report_order.rs:357-358 and :495+), so the broken side is the audit record: it is the one place in the crate that claims to describe what the response listed and does not for one of the three modeled `outputFormat` values. The record is public crate state (`pub finding_ids`, read through `scans()`), so a consumer of the audit store is told a different finding list from the one the caller received.

## Evidence

The contract the record states — services/service-com-amazonaws-inspectorscan-inspectorscan/src/state.rs:103-105:
```
    pub sbom_serial_number: Option<String>,
    /// The vulnerability ids reported, in the order the response lists them.
    pub finding_ids: Vec<String>,
```

What the handler actually stores, for every format — src/ops/scan_sbom.rs:2260-2271:
```
            store.record_scan(ScanRecord {
                scan_id: scan_id.clone(),
                received_at,
                output_format,
                component_count: parsed.components.len(),
                sbom_serial_number: serial_number,
                finding_ids: findings
                    .iter()
                    .map(|f| f.advisory.cve_id.clone())
                    .collect(),
                sbom_digest: digest.clone(),
            });
```
and the order `findings` is in — src/ops/scan_sbom.rs:2235-2242:
```
            findings.sort_by(|a, b| {
                (a.component.position, &a.advisory.cve_id)
                    .cmp(&(b.component.position, &b.advisory.cve_id))
            });
```

The list the `INSPECTOR_ALT` response actually carries — src/ops/scan_sbom.rs:2051-2080 (note the stated ordering):
```
        InspectorForm::PerAdvisory => {
            ...
            // vulnerability affecting two packages reports one node rather than
            // one node naming whichever came first. ... The key also orders the nodes (by
            // id, then by the package), so a repeat of this `@idempotent` scan
            // answers the identical list.
            let mut by_advisory: BTreeMap<(&str, &str, &str, &str), Vec<&Finding>> =
                BTreeMap::new();
            ...
            by_advisory
                .values()
                .filter_map(|matches| inspector_alt_vulnerability(matches))
                .collect()
        }
```
and the collapse of several matches into one node — src/ops/scan_sbom.rs:1926-1938:
```
fn inspector_alt_vulnerability(matches: &[&Finding]) -> Option<Value> {
    let primary = matches.first()?;
    let mut node = inspector_finding(primary);
    if let Value::Object(members) = &mut node {
        members.insert(
            "vulnerablePackages".to_string(),
            Value::Array(
                matches
                    .iter()
                    .map(|finding| inspector_vulnerable_package(finding))
```

The crate acknowledging the collapse for the neighbouring count but not for the record — src/ops/scan_sbom.rs:2033-2037:
```
/// `sbomSpecVersion`, `componentCount`, `findingCount`) are this emulator's
/// choice. `findingCount` counts MATCHES — one component against one advisory —
/// which is the `vulnerabilities` length in the `INSPECTOR` form and at least it
/// in `INSPECTOR_ALT`, where the matches of one advisory share a node.
```

The `INSPECTOR_ALT` node grouping/order is pinned as intended, so the record is the side that is wrong — tests/all/scan_report_order.rs:357-358:
```
    // CycloneDX document. `INSPECTOR_ALT` groups its nodes by advisory and is pinned below.
    for format in ["INSPECTOR", "CYCLONE_DX_1_5"] {
```

Test coverage: the only assertion on `finding_ids` is the degenerate one-component/one-finding scan in the DEFAULT (`INSPECTOR`) format, where all three orderings coincide — tests/all/scan_sbom.rs:883-890 and :910-915:
```
    let first = json!({
        "sbom": bom(vec![component(
            "ref-lodash",
            "lodash",
            "4.17.20",
            "pkg:npm/lodash@4.17.20",
        )]),
    });
...
        assert_eq!(
            scans[0].finding_ids,
            vec!["CVE-2021-23337".to_string()],
            "the recorded scan lists the findings it reported, got {:?}",
            scans[0]
        );
```
No test reads `scans()` after an `INSPECTOR_ALT` scan.

The seeded advisories used in the reproduction: src/state.rs:683-704 (`cve_id: "CVE-2021-33503"`, `package_name: "urllib3"`, `package_type: "pypi"`, affected before 1.26.5) and src/state.rs:706-727 (`cve_id: "CVE-2020-14343"`, `package_name: "pyyaml"`, `package_type: "pypi"`, affected before 5.4.0), plus src/state.rs:637-660 (`cve_id: "CVE-2021-23337"`, `package_name: "lodash"`, affected before 4.17.21).

## Steps to Reproduce

1. POST /scan/sbom with {"outputFormat":"INSPECTOR_ALT","sbom":{"bomFormat":"CycloneDX","specVersion":"1.5","version":1,"components":[{"type":"library","bom-ref":"a","name":"urllib3","version":"1.26.4","purl":"pkg:pypi/urllib3@1.26.4"},{"type":"library","bom-ref":"b","name":"pyyaml","version":"5.3","purl":"pkg:pypi/pyyaml@5.3"}]}}
2. Read the 200 body: sbom.vulnerabilities[0].id is CVE-2020-14343 and [1].id is CVE-2021-33503 (the BTreeMap orders the nodes by advisory id, src/ops/scan_sbom.rs:2062-2079)
3. Read the audit record the same request wrote (state().lock().scans()[0].finding_ids): it is ["CVE-2021-33503", "CVE-2020-14343"] — component-position order, the reverse of "the order the response lists them" its own doc claims (src/state.rs:104)
4. Now POST the same outputFormat with two components that share one advisory: components [{"type":"library","bom-ref":"a","name":"lodash","version":"4.17.20","purl":"pkg:npm/lodash@4.17.20"},{"type":"library","bom-ref":"b","name":"lodash","version":"4.17.19","purl":"pkg:npm/lodash@4.17.19"}]
5. Read the 200 body: sbom.vulnerabilities holds ONE node for CVE-2021-23337 with two vulnerablePackages entries; read the record: finding_ids holds "CVE-2021-23337" TWICE, so the record does not list "the vulnerability ids reported" either
6. Repeat step 1 with "outputFormat":"INSPECTOR" (or omit it) and observe that the record and the response agree there — the divergence is specific to the form whose node list the handler builds differently
