Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-common-controls
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-common-controls
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/147a4168dfaa4b9bd40a04ba9"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/2299382d60b4093673739ddaf"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/47d7ab5b7aef779862989974f"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/4jj2lwgcq96fupk1uakercj4k"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/61c744071de4d1e0e19af1b71"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/7s3t061xlrf2pg0ku4uc9ies2"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/8bfc06e42a136d73c214243ad"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/djyqf4shcydocdojrlplpu7jj"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/f23qb01nmegwilcco67p4dv7k"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/v4vb6zir7567vnkcna9ioze"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/1330132235169efceea2f6c05"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/23cq38u90eg87yoc8ctsc25qv"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/44eolncpedpd3w78z60ick63v"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/541f8e48d256bcf472a9d0978"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/8c96bfe9d24e913712518ae18"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/909a20e35c1fde8993aa2e88f"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dchokxd0zjgz3nmih9mal12jw"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/0bf1c39b01c61c1ad4a9547a2"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/33696735fc23a8843fbf17014"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/3rcyajov1qp7dmyuxhty4la9z"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/4ac15bmhrj54hzbgrl8dq36go"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/5nzyjix1vm9734750ghlfxew7"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/be5d7806ea2e0e7e3b0310a75"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/f907975810a4867bfe8a98f64"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/1tejgq26c0djpzgskw31uscm4"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/ec1fxlvgtcxlf2nzremqcca7r"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/ec1fxlvgtcxlf2nzremqcca7r"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/eg1hxxu2e77a7w2wv79quwaxl"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/eg1hxxu2e77a7w2wv79quwaxl"].Name
Issue-Commit: bdfa7191688240d895a61e757eeaf0376dff1f1b

# controlcatalog ListCommonControls serves a locally-minted common-control set: published rows absent and text mis-keyed (4 causes)

> _Note: this issue was identified against the code base at commit `bdfa7191688240d895a61e757eeaf0376dff1f1b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCommonControls

## Description
ListCommonControls answers 200 with a CommonControls page whose membership and text are authored by the emulator instead of AWS's published common-control catalog. Four distinct causes, all in the common-control catalog data and the ListCommonControls projection. The open issue 20261030T021409Z-controlcatalog-listcommoncontrols-returns-an-empty-commoncontrols-list-for-every--r2.md covers the pages that come back wholly EMPTY for an objective filter; it does not cover these four, which come back populated but with the wrong rows or the wrong text, so they are filed here and must be closed separately.

Cause 1 of 4 — filtered page omits published common controls and substitutes locally derived ARNs (fixture controlcatalog-catalog-list-common-controls, step task#5).
AWS: Smithy: ListCommonControls output member CommonControls (target CommonControlSummaryList) is @required; CommonControlSummary requires Arn (pattern ^arn:(aws(?:[-a-z]*)?):controlcatalog:::common-control/[0-9a-z]+$), Name, Description, Domain, Objective, CreateTime, LastUpdateTime. The identity of the catalog rows themselves is recorded behavior only: the recording shows the crisis/emergency-management objective answering rows under the published ARNs arn:aws:controlcatalog:::common-control/7s3t061xlrf2pg0ku4uc9ies2 ("Emergency planning"), .../v4vb6zir7567vnkcna9ioze ("Emergency communications systems") and .../djyqf4shcydocdojrlplpu7jj ("Emergency training"), each carrying the published Domain/Objective summary pair.
Emulator: those rows are absent from the page (every one reported "missing ... got None"), and the page instead carries rows under ARNs this project derives locally (e.g. .../147a4168dfaa4b9bd40a04ba9, .../2299382d60b4093673739ddaf, .../47d7ab5b7aef779862989974f, .../61c744071de4d1e0e19af1b71, .../8bfc06e42a136d73c214243ad) that AWS does not publish.
Why: a client enumerating common controls and then joining them by Arn (to a control mapping, a domain or an objective) finds none of the identifiers AWS returns, so every downstream join fails and a catalog walk silently reports a different inventory.
Fix: the controlcatalog crate's common-control catalog seed data plus the ListCommonControls handler's filter/projection that selects rows for an objective or domain filter.
Traces: controlcatalog-catalog-list-common-controls#task#5.

Cause 2 of 4 — the disaster-recovery objective page omits its published rows (step task#25).
AWS: recorded behavior only — the page for that objective contains arn:aws:controlcatalog:::common-control/44eolncpedpd3w78z60ick63v ("Disaster recovery and planning"), .../23cq38u90eg87yoc8ctsc25qv ("High availability architecture") and .../dchokxd0zjgz3nmih9mal12jw ("Fault tolerance and redundancy"), all under Domain "Business continuity and recovery" / Objective "Disaster recovery".
Emulator: all three published rows are missing; the page is filled with locally derived ARNs (.../1330132235169efceea2f6c05, .../541f8e48d256bcf472a9d0978, .../8c96bfe9d24e913712518ae18, .../909a20e35c1fde8993aa2e88f).
Why: same as cause 1 — the row set a client reads for an objective is not the row set AWS publishes.
Fix: as cause 1.
Traces: controlcatalog-catalog-list-common-controls#task#25.

Cause 3 of 4 — the business-continuity objective page omits its published rows (step task#30).
AWS: recorded behavior only — the page contains arn:aws:controlcatalog:::common-control/3rcyajov1qp7dmyuxhty4la9z ("Business continuity and planning"), .../4ac15bmhrj54hzbgrl8dq36go ("Business impact analysis") and .../5nzyjix1vm9734750ghlfxew7 (backup and recovery procedures).
Emulator: those rows are missing and the page carries locally derived ARNs instead (.../0bf1c39b01c61c1ad4a9547a2, .../33696735fc23a8843fbf17014, .../be5d7806ea2e0e7e3b0310a75, .../f907975810a4867bfe8a98f64).
Why: as cause 1; additionally a control mapping of type COMMON_CONTROL that names .../5nzyjix1vm9734750ghlfxew7 cannot be resolved to any row this service lists.
Fix: as cause 1.
Traces: controlcatalog-catalog-list-common-controls#task#30.

Cause 4 of 4 — rows served under published ARNs carry another row's Name/Description (step task#35).
AWS: Smithy: CommonControlSummary.Name and .Description are @required members describing THAT common control. Recorded behavior: .../1tejgq26c0djpzgskw31uscm4 is "Asset inventory analysis and reporting"; .../eg1hxxu2e77a7w2wv79quwaxl is "Asset ownership" with description "Define asset owners, including who has responsibility for managing each asset."; .../ec1fxlvgtcxlf2nzremqcca7r is "Asset status tracking" with description "Track and monitor asset status, including whether they are operational, in maintenance, or out of service."
Emulator: the same ARNs answer emulator-authored text belonging to different controls — "Asset analysis and reporting"; "Software inventory management" / "Maintain an inventory of the software installed on the assets the inventory holds."; "Asset decommissioning and inventory removal" / "Remove an asset from the inventory when it is decommissioned, and record when it left service."
Why: a client that reads a common control by ARN (for a compliance report, or to display the control behind a mapping) shows the wrong control's name and description, so the catalog text is unusable as a source of record.
Fix: the controlcatalog crate's common-control catalog seed data — the Name/Description payload keyed per published ARN — and the projection that emits CommonControlSummary.
Traces: controlcatalog-catalog-list-common-controls#task#35.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up; /__admin/health 200). All four clusters are verdict=mismatch with expected_status 200 and actual_status 200 — the divergence is in the body, not the status.

Cause 1 (controlcatalog-catalog-list-common-controls#task#5): $.CommonControls[Arn="arn:aws:controlcatalog:::common-control/7s3t061xlrf2pg0ku4uc9ies2"]: missing (expected the "Emergency planning" summary, got None); likewise .../v4vb6zir7567vnkcna9ioze and .../djyqf4shcydocdojrlplpu7jj. The cluster key also lists the served-but-unpublished ARNs .../147a4168dfaa4b9bd40a04ba9, .../2299382d60b4093673739ddaf, .../47d7ab5b7aef779862989974f, .../61c744071de4d1e0e19af1b71, .../8bfc06e42a136d73c214243ad, .../f23qb01nmegwilcco67p4dv7k.

Cause 2 (#task#25): missing .../44eolncpedpd3w78z60ick63v, .../23cq38u90eg87yoc8ctsc25qv, .../dchokxd0zjgz3nmih9mal12jw; substitutes .../1330132235169efceea2f6c05, .../541f8e48d256bcf472a9d0978, .../8c96bfe9d24e913712518ae18, .../909a20e35c1fde8993aa2e88f.

Cause 3 (#task#30): missing .../3rcyajov1qp7dmyuxhty4la9z, .../4ac15bmhrj54hzbgrl8dq36go, .../5nzyjix1vm9734750ghlfxew7; substitutes .../0bf1c39b01c61c1ad4a9547a2, .../33696735fc23a8843fbf17014, .../be5d7806ea2e0e7e3b0310a75, .../f907975810a4867bfe8a98f64.

Cause 4 (#task#35): value_mismatch on .../1tejgq26c0djpzgskw31uscm4.Name (expected 'Asset inventory analysis and reporting', got 'Asset analysis and reporting'); .../eg1hxxu2e77a7w2wv79quwaxl.Name (expected 'Asset ownership', got 'Software inventory management') and .Description (expected 'Define asset owners, including who has responsibility for managing each asset.', got 'Maintain an inventory of the software installed on the assets the inventory holds.'); .../ec1fxlvgtcxlf2nzremqcca7r.Name (expected 'Asset status tracking', got 'Asset decommissioning and inventory removal') and .Description (expected 'Track and monitor asset status, including whether they are operational, in maintenance, or out of service.', got 'Remove an asset from the inventory when it is decommissioned, and record when it left service.').

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Replay fixture controlcatalog-catalog-list-common-controls and inspect steps task#5, task#25, task#30 and task#35: each POSTs /common-controls with a CommonControlFilter narrowing to one objective/domain.
4. Compare the response's CommonControls[].Arn set against the recorded one (causes 1-3) and the Name/Description served under the published ARNs (cause 4).
