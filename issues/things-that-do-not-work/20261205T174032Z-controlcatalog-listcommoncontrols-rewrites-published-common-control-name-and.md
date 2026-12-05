Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-common-controls
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-common-controls
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/4jj2lwgcq96fupk1uakercj4k"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/4jj2lwgcq96fupk1uakercj4k"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/7s3t061xlrf2pg0ku4uc9ies2"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/djyqf4shcydocdojrlplpu7jj"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/f23qb01nmegwilcco67p4dv7k"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/f23qb01nmegwilcco67p4dv7k"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/v4vb6zir7567vnkcna9ioze"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/23cq38u90eg87yoc8ctsc25qv"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/44eolncpedpd3w78z60ick63v"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dchokxd0zjgz3nmih9mal12jw"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/3rcyajov1qp7dmyuxhty4la9z"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/4ac15bmhrj54hzbgrl8dq36go"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/5nzyjix1vm9734750ghlfxew7"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/5nzyjix1vm9734750ghlfxew7"].Name
Issue-Commit: 431d72cc0e8911bf313ed107390b1b61b6b93bb6

# controlcatalog ListCommonControls rewrites published common-control Name and Description text

> _Note: this issue was identified against the code base at commit `431d72cc0e8911bf313ed107390b1b61b6b93bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCommonControls

## Description
This bundle has THREE causes. In each, ListCommonControls returns 200 with the right common-control ARNs but serves emulator-authored Name and Description prose in place of the catalog's text, so the rows read as different controls. The open issue 20261204T184959Z-controlcatalog-listcommoncontrols-serves-emulator-authored-rows-for-the.md reports the same fault for the data-protection objectives and owns only that cluster; the three clusters below are reported with no owner by the replay, so they are filed here.

AWS (applies to all three causes): Smithy: ListCommonControls (POST /common-controls, 200) -> ListCommonControlsResponse.CommonControls (@required, list of CommonControlSummary). CommonControlSummary requires Arn (CommonControlArn, @length min 41 max 2048, @pattern ^arn:(aws(?:[-a-z]*)?):controlcatalog:::common-control/[0-9a-z]+$), Name ('The name of the common control'), Description ('The description of the common control'), Domain, Objective, CreateTime and LastUpdateTime. Name and Description are @required catalog properties of the identified common control: for a given common-control ARN the service must return that control's own name and description text. Recorded behavior shows the catalog's exact prose for each ARN (for example the control at .../common-control/f23qb01nmegwilcco67p4dv7k is named 'Crisis management planning' and described in terms of crisis plans, notification procedures, communication protocols, periodic testing and stakeholder/authority notification).

Emulator (applies to all three causes): status 200 with the correct ARNs, Domain and Objective, but Description - and for two causes Name - replaced by locally written prose that paraphrases or re-scopes the control (e.g. the crisis-management control is renamed 'Emergency evacuation and standby operation' and described as 'Provide for evacuating a facility and for operating critical systems while it is unavailable'). Replay reports these as value_mismatch on $.CommonControls[Arn=...].Name / .Description.

Why: Name and Description are the only human-readable identity a common control has; clients render them in compliance consoles, embed them in generated audit evidence, and diff them to detect catalog changes. Serving different text under the same ARN makes a client attribute the wrong requirement to a control (a crisis-management requirement presented as an evacuation requirement), and makes every catalog-diff run report spurious churn.

Fix: The ListCommonControls state/seed data - the Name and Description for each common-control ARN must be carried from the published catalog rather than authored in the emulator; the serializer already emits the members correctly.

Cause 1 of 3: the emergency-preparedness objective. Five rows diverge, including Name on .../common-control/f23qb01nmegwilcco67p4dv7k (expected 'Crisis management planning') and Description on .../7s3t061xlrf2pg0ku4uc9ies2, .../v4vb6zir7567vnkcna9ioze, .../djyqf4shcydocdojrlplpu7jj and .../4jj2lwgcq96fupk1uakercj4k. Trace: controlcatalog-catalog-list-common-controls#task#5.
Cause 2 of 3: the resilience/disaster-recovery objective. Description diverges on .../44eolncpedpd3w78z60ick63v (expected the 'Create and test disaster recovery plans...' text), .../23cq38u90eg87yoc8ctsc25qv and .../dchokxd0zjgz3nmih9mal12jw. Trace: controlcatalog-catalog-list-common-controls#task#25.
Cause 3 of 3: the business-continuity objective. Description diverges on .../3rcyajov1qp7dmyuxhty4la9z, .../4ac15bmhrj54hzbgrl8dq36go and .../5nzyjix1vm9734750ghlfxew7, and Name on .../5nzyjix1vm9734750ghlfxew7 (expected 'Backup and recovery procedures and testing', got 'Backup and recovery procedures'). Trace: controlcatalog-catalog-list-common-controls#task#30.

## Evidence
All three clusters: verdict mismatch, expected_status 200, actual_status 200; divergence_key service=controlcatalog|ListCommonControls|status=200->200|keys=$.CommonControls[Arn="..."].Description / .Name.
Cause 1 (task#5): $.CommonControls[Arn=".../f23qb01nmegwilcco67p4dv7k"].Name expected 'Crisis management planning', got 'Emergency evacuation and standby operation'; .Description expected 'Develop and implement crisis management plans detailing notification procedures and communication protocols. Regularly test procedures for effectiveness and update procedures. Notify and communicate with stakeholders and authorities during crises following established procedures.', got 'Provide for evacuating a facility and for operating critical systems while it is unavailable.' Four further Description mismatches on .../7s3t061xlrf2pg0ku4uc9ies2, .../v4vb6zir7567vnkcna9ioze, .../djyqf4shcydocdojrlplpu7jj, .../4jj2lwgcq96fupk1uakercj4k.
Cause 2 (task#25): .../44eolncpedpd3w78z60ick63v .Description expected 'Create and test disaster recovery plans to restore critical systems and data. Include communication procedures to notify stakeholders and authorities in the event of a disaster.', got 'Develop, document, and test plans for recovering critical information resources after a natural disaster, a security event or incident, or a system outage.'; plus .../23cq38u90eg87yoc8ctsc25qv and .../dchokxd0zjgz3nmih9mal12jw.
Cause 3 (task#30): .../5nzyjix1vm9734750ghlfxew7 .Name expected 'Backup and recovery procedures and testing', got 'Backup and recovery procedures'; .Description mismatches also on .../3rcyajov1qp7dmyuxhty4la9z and .../4ac15bmhrj54hzbgrl8dq36go.
The ARNs are the identities being looked up (stable catalog values), not per-run ids.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-common-controls.
3. At step task#5 (cause 1) read $.CommonControls and compare Name/Description for the ARNs listed in the evidence against the recorded page - they are emulator-authored paraphrases.
4. Repeat at step task#25 (cause 2) and step task#30 (cause 3).
