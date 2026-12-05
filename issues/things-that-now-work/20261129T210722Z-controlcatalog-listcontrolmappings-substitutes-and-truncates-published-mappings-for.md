Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-control-mappings
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-control-mappings
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControlMappings|2xx->2xx|$.ControlMappings[*]
Issue-Commit: bdfa7191688240d895a61e757eeaf0376dff1f1b

# controlcatalog ListControlMappings substitutes and truncates published mappings for nine control ARNs (9 causes)

> _Note: this issue was identified against the code base at commit `bdfa7191688240d895a61e757eeaf0376dff1f1b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

> _Resolution: the substitution and ordering causes are closed — the published rows this
> crate holds for the three controls the catalog publishes (causes 1, 2 and 3) are now
> served at the places the publication gives them, the 2013 Annex A edition of ISO/IEC
> 27001 is named under the designator the catalog publishes that edition under, and the
> CCCS cloud-control and ACSC ISM profiles the published rows name are published
> designators. What is NOT closed is still filed, under the same replay key, as
> `issues/things-that-do-not-work/20261205T000000Z-controlcatalog-listcontrolmappings-still-truncates-the-published-mapping-set.md`:
> the tail of each of those three sets past the rows this crate holds, and causes 4 to 9,
> whose ARNs name no control the catalog's control table publishes (that table is what
> `issues/things-that-do-not-work/20261130T100517Z-controlcatalog-getcontrol-returns-404-resourcenotfoundexception-for-every-published.md`
> covers). Read that report, not this one, for what remains._

## Operation
ListControlMappings

## Description
ListControlMappings answers 200 for a single-ARN ControlArns filter but the ControlMappings list it serves is not AWS's published mapping set for that control: entries are substituted for ones of a different MappingType, the published order is not reproduced, and the tail of the set is simply absent (in several cases the whole set). Nine causes, one per filtered control ARN, all in the same component.

AWS (common to all nine causes): Smithy: ListControlMappings (POST /list-control-mappings) output member ControlMappings is @required; ControlMapping requires ControlArn, MappingType (enum FRAMEWORK | COMMON_CONTROL | RELATED_CONTROL) and Mapping. ControlMappingFilter.ControlArns is a list of @length(min 1, max 1), so each recorded call asks for exactly one control's mappings, and the operation is @paginated (items ControlMappings, pageSize MaxResults range 1..1000) — a complete single page is expected for these sizes. The content of the published mapping set is recorded behavior only; the per-cause expectations below are what the recording shows for that ARN.

Why (common): the mapping set is how a client discovers which compliance frameworks, common controls and related controls a control satisfies. A short, re-ordered or substituted list makes a framework coverage report under-count silently — the call succeeds with 200, so nothing signals the omission — and a substituted entry attributes the control to a framework item it is not mapped to.

Fix (common): the controlcatalog crate's control-mapping catalog data plus the ListControlMappings handler's selection/ordering projection for a ControlArns filter (the component that materialises ControlMapping rows and the page it emits). The resolved issue 20261125T195946Z-controlcatalog-listcontrolmappings-serves-a-synthesized-mapping-set-for-ten published controls covered a different set of ARNs and does not cover these; no open issue carries these replay keys.

Cause 1 of 9 — control/1038h7d21e6g8i10g6v3xsssi (step task#1): AWS publishes 30 mappings; the emulator serves a page in which [6] is FRAMEWORK FedRAMP-r4 AC-3 where FRAMEWORK CCCS-Medium-Cloud-Control-May-2019 AC-12 is published, [8] is COMMON_CONTROL common-control/c07785c59b5622421b172680b where FRAMEWORK ISO-IEC-27001:2013-Annex-A A.9.4.1 is published, and [9]..[29] are absent (NIST-SP-800-171-r2 3.1.2, CIS-v7.1 14.6, CCCS AC-3, PCI-DSS-v4.0 8.3.3, FedRAMP-r5 AC-12 and the rest).

Cause 2 of 9 — control/1ks6hwrtiiia8t2djn1iys62x (step task#2): AWS publishes 42 mappings; [5] is served as FRAMEWORK CIS-v8.0 3.3 where COMMON_CONTROL common-control/1d01qjgc798y7qvapb22amb3a is published, and [6]..[41] are absent (CRI-Profile-v2.2 PR.DS-01.02/PR.DS-01.01, NIST-SP-800-53-r5 SC-7(3), AWS-WAF-v10 SEC05-BP02, CMMC-Level2 AC.L2-3.1.3, ACSC-ISM-02-Mar-2023 ISM-1182, the RELATED_CONTROL entries, and the rest).

Cause 3 of 9 — control/27lgd3oknluio5kzcl324kr0d (step task#3): the served entries are substituted and re-ordered rather than truncated: [1] is FRAMEWORK ISO-IEC-27001:2022-Annex-A 8.9 where COMMON_CONTROL common-control/be13otgkbmy60qc52qmdvq7ko is published; [3] is FRAMEWORK CRI-Profile-v2.2 PR.PS-04.02 where RELATED_CONTROL (control/ywt2dac1mdoeffk216hldg2q, COMPLEMENTARY) is published; [6] is an extra COMMON_CONTROL common-control/ez1ccu4xkxrmlekcvjqo3jk59 where FRAMEWORK ISO-IEC-27001:2022-Annex-A 8.15 is published; and the published ISO-IEC-27001:2022-Annex-A 8.16 entry is absent.

Cause 4 of 9 — control/39o509cq5imkyls30q7qc6ynd (step task#4): all 44 published mappings are absent — the page carries none of them (FedRAMP-r5 SC-7 (5), NIST-CSF-v1.1 PR.AC-5, CIS-AWS-Benchmark-v1.2 4.2, FedRAMP-r4 SC-7, PCI-DSS-v4.0 1.3.1, CIS-v8.0 12.2, FedRAMP-r5 AC-4, ... ).

Cause 5 of 9 — control/45du52gha9l59sznumimptmcj (step task#5): all 13 published mappings are absent (CRI-Profile-v2.2 PR.PS-04.01/04.03, NIST-CSF-v1.1 PR.IP-6, CIS-v8.0 3.4, CCCS SI-12, SSAE-18-SOC-2-Oct-2023 C1.1, PCI-DSS-v3.2.1 3.1, COMMON_CONTROL common-control/cka0tukunopu3vqts04wqfq2z, ...).

Cause 6 of 9 — control/55i15zi1ernedla1x1ymgz3gb (step task#6): all 6 published mappings are absent (CRI-Profile-v2.2 PR.IR-03.01 and PR.IR-04.02, RELATED_CONTROL control/keijcuz1a7n70grfn62tb2jj ALTERNATIVE, ACSC-ISM-02-Mar-2023 ISM-1579, ISO-IEC-27001:2013-Annex-A A.12.1.3, COMMON_CONTROL common-control/dchokxd0zjgz3nmih9mal12jw).

Cause 7 of 9 — control/5w9ie29h0nydz0kiqjaw8f5wg (step task#7): all 16 published mappings are absent (COMMON_CONTROL common-control/30mf4xxk2johagsi97ynxz8ae, CMMC-Level2 CM.L2-3.4.2, SSAE-18-SOC-2 A1.1, NIST-SP-800-171-r2 3.4.2, CCCS CM-6, NIST-CSF-v1.1 PR.IP-3, FedRAMP-r5 CM-6, COMMON_CONTROL common-control/ez1ccu4xkxrmlekcvjqo3jk59, ...).

Cause 8 of 9 — control/6m6ffltyr8ddio6ocdabw8xak (step task#8, same divergence replayed at task#10): all 18 published mappings are absent (AWS-WAF-v10 REL09-BP01, NIST-SP-800-53-r5 CP-10(2) and CP-9, FedRAMP-r5 CP-9, FedRAMP-r4 CP-9, CRI-Profile-v2.2 RC.RP-01.01, COMMON_CONTROL common-control/5nzyjix1vm9734750ghlfxew7 and .../69j1wukdrzz7wubby8863bwed, ...).

Cause 9 of 9 — control/7e2vbhsghm8rh3nveq0kft19u (step task#9): all 11 published mappings are absent (CRI-Profile-v2.2 PR.IR-04.02 and PR.IR-03.01, ACSC-ISM-02-Mar-2023 ISM-1580, NIST-SP-800-53-r5 SI-13(5), AWS-WAF-v10 REL13-BP05, RELATED_CONTROL control/dluqcbql2n5lgummqhdfjdntg ALTERNATIVE and control/22yu4cabtvco34emorco1lgiu COMPLEMENTARY, COMMON_CONTROL common-control/dchokxd0zjgz3nmih9mal12jw, ...).

Traces: controlcatalog-catalog-list-control-mappings#task#1 (cause 1), #task#2 (2), #task#3 (3), #task#4 (4), #task#5 (5), #task#6 (6), #task#7 (7), #task#8 (8, also task#10), #task#9 (9).

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture controlcatalog-catalog-list-control-mappings. Every cluster is verdict=mismatch with expected_status 200 and actual_status 200; the divergence is entirely in ControlMappings.

task#1: $.ControlMappings[6]: expected {MappingType FRAMEWORK, Mapping.Framework {Name 'CCCS-Medium-Cloud-Control-May-2019', Item 'AC-12'}}, got {MappingType FRAMEWORK, Mapping.Framework {Name 'FedRAMP-r4', Item 'AC-3'}}; [8]: expected FRAMEWORK ISO-IEC-27001:2013-Annex-A A.9.4.1, got COMMON_CONTROL common-control/c07785c59b5622421b172680b; [9]..[29]: missing ... got None.
task#2: [5]: expected COMMON_CONTROL common-control/1d01qjgc798y7qvapb22amb3a, got FRAMEWORK CIS-v8.0 3.3; [6]..[41]: missing ... got None.
task#3: [1]: expected COMMON_CONTROL common-control/be13otgkbmy60qc52qmdvq7ko, got FRAMEWORK ISO-IEC-27001:2022-Annex-A 8.9; [3]: expected RELATED_CONTROL control/ywt2dac1mdoeffk216hldg2q COMPLEMENTARY, got FRAMEWORK CRI-Profile-v2.2 PR.PS-04.02; [6]: extra — expected FRAMEWORK ISO-IEC-27001:2022-Annex-A 8.15, got COMMON_CONTROL common-control/ez1ccu4xkxrmlekcvjqo3jk59; [8]: missing (ISO-IEC-27001:2022-Annex-A 8.16).
task#4: [0]..[43] all missing ... got None.
task#5: [0]..[12] all missing.
task#6: [0]..[5] all missing.
task#7: [0]..[15] all missing.
task#8 (affected also task#10): [0]..[17] all missing.
task#9: [0]..[10] all missing.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Replay fixture controlcatalog-catalog-list-control-mappings, steps task#1 through task#9: each POSTs /list-control-mappings with Filter.ControlArns = [one published control ARN].
4. Diff the response's ControlMappings list against the recorded one, element by element: note the substituted entries (task#1, task#2, task#3), the extra entry (task#3) and the absent tail/whole set (task#1, task#2, task#4-task#9).
