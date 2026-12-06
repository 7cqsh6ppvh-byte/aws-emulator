Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-common-controls
Issue-Step: task#39
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-common-controls
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/5yzdn1jhn60588yu7iqnu8x1r"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/b2a425a0509a26e4267d894cb"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/c4712e491d01d8eebe0809e15"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dvee4q3r972gq3dj8tt4r4c42"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dvuethdn6sc68qllzn7bi1ngz"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/32yq7wk3um50mmjw839j9hcbj"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/6tf0qav5855yz3g2lqn9dajnp"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/epec2gl08tc9h34eje10vywyo"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/epec2gl08tc9h34eje10vywyo"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/k4b8tmnadiv915jzngfb56ck"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/k4b8tmnadiv915jzngfb56ck"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/065417f3ce68e85e9587d5259"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/2x8lnap9dmj8q5mw1d7eig0d1"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/cka0tukunopu3vqts04wqfq2z"]
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/e182d9636f87205d63f0bb2e8"]
Issue-Commit: 1cb538dc3b74ae7a474de26e0ebedff741a35db1

# controlcatalog ListCommonControls serves emulator-authored rows for the data-protection objectives

> _Note: this issue was identified against the code base at commit `1cb538dc3b74ae7a474de26e0ebedff741a35db1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCommonControls

## Description
ListCommonControls answers 200, but for the data-protection domain's objectives the page it serves is authored by the emulator instead of being AWS's published common-control catalog: published rows are absent, rows the emulator mints locally take their place, and rows that DO appear under a published ARN carry rewritten Name/Description text.

Three distinct causes, all in the controlcatalog common-control catalog data and the ListCommonControls filter/projection. The open issue 20261129T210722Z-controlcatalog-listcommoncontrols-serves-a-locally-minted-common-control.md reports the same family of fault for the crisis-management, disaster-recovery, business-continuity and asset-management objectives (steps task#5/#25/#30/#35) and the open issue 20261030T021409Z-controlcatalog-listcommoncontrols-returns-an-empty-commoncontrols-list-for-every--r2.md covers pages that come back wholly EMPTY. NEITHER covers the three steps below — those are different objective filters with their own populated-but-wrong pages — so they are filed here and must each be closed separately.

Cause 1 of 3 — the data-integrity objective page omits its published rows and substitutes locally minted ARNs (fixture controlcatalog-catalog-list-common-controls, step task#39).
AWS: Smithy: ListCommonControls output member CommonControls (target CommonControlSummaryList) is @required; CommonControlSummary requires Arn (target CommonControlArn, @length 41-2048, @pattern ^arn:(aws(?:[-a-z]*)?):controlcatalog:::common-control/[0-9a-z]+$), Name, Description, Domain, Objective, CreateTime, LastUpdateTime. Which rows the catalog contains is recorded behavior only: for the objective arn:aws:controlcatalog:::objective/b25jm3r1yz5pci8y4xkc95aeu ("Data integrity") under domain arn:aws:controlcatalog:::domain/884eyhr622uy73h6i1mjb9lfb ("Data protection"), the recording returns rows under the published ARNs .../common-control/dvuethdn6sc68qllzn7bi1ngz ("Data error checking and correction"), .../5yzdn1jhn60588yu7iqnu8x1r ("Data version control") and .../dvee4q3r972gq3dj8tt4r4c42 ("Data integrity and non-repudiation"), each carrying the published Domain/Objective summary pair.
Emulator: all three published rows are reported missing (expected the summary, got None), and the page instead carries rows under ARNs this project derives locally — e.g. .../common-control/b2a425a0509a26e4267d894cb and .../c4712e491d01d8eebe0809e15 — which AWS does not publish. Note the shape of the minted identifiers: a 25-character lowercase base-32-style id in AWS, a hex digest in the emulator, so the substitution is recognisable independently of any one recording's values.
Why: a client that enumerates common controls and then joins them by Arn — to a control mapping of type COMMON_CONTROL, to a domain, or to an objective — finds none of the identifiers AWS returns, so every downstream join fails and a catalog walk silently reports a different inventory than the real service.
Fix: the controlcatalog crate's common-control catalog seed data, plus the ListCommonControls handler's CommonControlFilter selection/projection that chooses the rows for an objective or domain filter.
Traces: controlcatalog-catalog-list-common-controls#task#39.

Cause 2 of 3 — rows served under published ARNs carry rewritten Name/Description text (step task#44).
AWS: Smithy: CommonControlSummary.Name and .Description are @required members that describe THAT common control. Recorded behavior for the data-classification/handling objective: .../common-control/32yq7wk3um50mmjw839j9hcbj has Description "Implement data classification mechanisms that categorize information based on type, sensitivity, and value to the organization should it be modified, stolen, or destroyed. Catalog the location of data to ensure protection mechanisms are in place based on the classification of the data."; .../6tf0qav5855yz3g2lqn9dajnp has Description "Implement data loss prevention solutions to automatically monitor for and remove or isolate sensitive data stored without authorization or transmitted insecurely. This may include monitoring files, databases, hard disks, and other storage as well as emails, web traffic, and communication channels."; .../epec2gl08tc9h34eje10vywyo has Name "Control access to data" and Description "Implement access control measures to limit access to and view of data to only authorized individuals with a need to know anywhere data is stored or in transmitted."; .../k4b8tmnadiv915jzngfb56ck has its own published Name and Description for secure data-handling procedures.
Emulator: the same published ARNs answer short emulator-authored paraphrases instead — "Label data with its classification, so that handling rules can be applied to it." for 32yq7wk3um50mmjw839j9hcbj, "Monitor where sensitive data is held and how it is handled, and report handling that departs from its classification." for 6tf0qav5855yz3g2lqn9dajnp, and Name "Data access control" / Description "Limit access to data to the parties authorized for the classification it carries." for epec2gl08tc9h34eje10vywyo; k4b8tmnadiv915jzngfb56ck diverges on both Name and Description the same way.
Why: the ARN resolves, so a client believes it has read the control, but the name and description it displays or stores are not AWS's catalog text. Compliance reporting, control-mapping UIs and any text search over the catalog produce results that cannot be reconciled with the real service.
Fix: the controlcatalog crate's common-control catalog seed data — the Name/Description payload keyed per published ARN — and the projection that emits CommonControlSummary.
Traces: controlcatalog-catalog-list-common-controls#task#44.

Cause 3 of 3 — the data-retention-and-disposal objective page drops published rows and adds a minted one (step task#47).
AWS: recorded behavior only — for objective arn:aws:controlcatalog:::objective/dn3wq6cvz5qfa1wjmjmtq6daq ("Data retention and disposal") under domain "Data protection", the page contains .../common-control/cka0tukunopu3vqts04wqfq2z ("Data retention and records management policies") and .../2x8lnap9dmj8q5mw1d7eig0d1 ("Secure disposal of data"), each with the published Domain/Objective pair and CreateTime/LastUpdateTime.
Emulator: both published rows are missing, and the page carries extra rows under locally derived ARNs that AWS does not publish — .../common-control/065417f3ce68e85e9587d5259 (emulator Name "Data retention enforcement") and .../e182d9636f87205d63f0bb2e8.
Why: as cause 1 — a page that is populated but whose membership is invented is worse than an empty one, because the client cannot tell the inventory is wrong; ARN joins against mappings and objectives fail and the retention/disposal controls AWS publishes are unreachable.
Fix: as cause 1 — the common-control catalog seed data for this objective plus the ListCommonControls filter/projection.
Traces: controlcatalog-catalog-list-common-controls#task#47.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true; /__admin/health answered 200). All three clusters are verdict=mismatch with expected_status 200 and actual_status 200 — the divergence is entirely in the response body, not in the HTTP status, and no error code or error message is involved.

Cause 1 (controlcatalog-catalog-list-common-controls#task#39, affected_count 1):
  $.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dvuethdn6sc68qllzn7bi1ngz"]: missing (expected {'Arn': ..., 'CreateTime': 1710288000.0, 'Description': 'Detect and correct errors in data.', 'Domain': {'Arn': 'arn:aws:controlcatalog:::domain/884eyhr622uy73h6i1mjb9lfb', 'Name': 'Data protection'}, 'LastUpdateTime': 1710288000.0, 'Name': 'Data error checking and correction', 'Objective': {'Arn': 'arn:aws:controlcatalog:::objective/b25jm3r1yz5pci8y4xkc95aeu', 'Name': 'Data integrity'}}, got None)
  $.CommonControls[Arn="arn:aws:controlcatalog:::common-control/5yzdn1jhn60588yu7iqnu8x1r"]: missing (expected the 'Data version control' summary, got None)
  $.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dvee4q3r972gq3dj8tt4r4c42"]: missing (expected the 'Data integrity and non-repudiation' summary, got None)
  Cluster key additionally lists the served-but-unpublished ARNs .../b2a425a0509a26e4267d894cb and .../c4712e491d01d8eebe0809e15.
  divergence_key: service=controlcatalog|ListCommonControls|status=200->200|keys=$.CommonControls[Arn=...]

Cause 2 (#task#44, affected_count 1), all verdict value_mismatch:
  $.CommonControls[Arn=".../32yq7wk3um50mmjw839j9hcbj"].Description: expected 'Implement data classification mechanisms that categorize information based on type, sensitivity, and value to the organization should it be modified, stolen, or destroyed. Catalog the location of data to ensure protection mechanisms are in place based on the classification of the data.', got 'Label data with its classification, so that handling rules can be applied to it.'
  $.CommonControls[Arn=".../6tf0qav5855yz3g2lqn9dajnp"].Description: expected 'Implement data loss prevention solutions to automatically monitor for and remove or isolate sensitive data stored without authorization or transmitted insecurely. This may include monitoring files, databases, hard disks, and other storage as well as emails, web traffic, and communication channels.', got 'Monitor where sensitive data is held and how it is handled, and report handling that departs from its classification.'
  $.CommonControls[Arn=".../epec2gl08tc9h34eje10vywyo"].Description: expected 'Implement access control measures to limit access to and view of data to only authorized individuals with a need to know anywhere data is stored or in transmitted.', got 'Limit access to data to the parties authorized for the classification it carries.'
  $.CommonControls[Arn=".../epec2gl08tc9h34eje10vywyo"].Name: expected 'Control access to data', got 'Data access control'
  $.CommonControls[Arn=".../k4b8tmnadiv915jzngfb56ck"].Name and .Description: value_mismatch (same pattern — published text replaced by an emulator paraphrase)

Cause 3 (#task#47, affected_count 1):
  $.CommonControls[Arn=".../cka0tukunopu3vqts04wqfq2z"]: missing (expected the 'Data retention and records management policies' summary under Objective 'Data retention and disposal', got None)
  $.CommonControls[Arn=".../2x8lnap9dmj8q5mw1d7eig0d1"]: missing (expected the 'Secure disposal of data' summary, got None)
  $.CommonControls[Arn=".../065417f3ce68e85e9587d5259"]: extra (expected None, got {'Arn': ..., 'Name': 'Data retention enforcement', 'Description': 'Retain each class of data for the period ...'})
  $.CommonControls[Arn=".../e182d9636f87205d63f0bb2e8"]: extra

None of the three clusters carries a stub_path (nothing is unimplemented: the replay summary reports not_implemented=0) and none carries an owned_by, so no already-filed issue holds their replay keys.

## Steps to Reproduce
1. git clone the repository and boot the emulator built from that checkout.
2. Replay the wire fixture corpus for trace set simparity-wire-aws-v1.
3. Replay fixture controlcatalog-catalog-list-common-controls and inspect steps task#39, task#44 and task#47. Each POSTs /common-controls with a CommonControlFilter narrowing to one objective in the 'Data protection' domain (data integrity; data classification/handling; data retention and disposal).
4. For task#39 and task#47, compare the set of CommonControls[].Arn in the response against the recorded set: the published 25-character base-32-style ARNs are absent and hex-digest ARNs the emulator derives locally appear in their place.
5. For task#44, look up the published ARNs that ARE present and compare CommonControls[].Name / .Description against the recorded values: the emulator serves short rewritten text rather than AWS's catalog text.

## Resolution

The catalog's seed table (`src/state/published_ontology.rs`) now records the published
identity of the three data-protection objectives' common-control sets, so the listing
projects them out of state as it always did:

- the `Data integrity` objective publishes exactly `common-control/dvuethdn6sc68qllzn7bi1ngz`
  ("Data error checking and correction", with the paragraph this report quotes),
  `.../5yzdn1jhn60588yu7iqnu8x1r` ("Data version control") and
  `.../dvee4q3r972gq3dj8tt4r4c42` ("Data integrity and non-repudiation"); the two records
  this project had minted for it are gone;
- the `Data retention and disposal` objective publishes exactly
  `.../cka0tukunopu3vqts04wqfq2z` ("Data retention and records management policies") and
  `.../2x8lnap9dmj8q5mw1d7eig0d1` ("Secure disposal of data");
- `.../32yq7wk3um50mmjw839j9hcbj`, `.../6tf0qav5855yz3g2lqn9dajnp` and
  `.../epec2gl08tc9h34eje10vywyo` carry the names and the paragraphs this report quotes in
  full, the last under the name "Control access to data".

NOT fixed by this resolution, because it is Amazon Web Services-published text that no part
of this repository quotes and that cannot be written without inventing it: the name and the
paragraph of `.../k4b8tmnadiv915jzngfb56ck`, which this report identifies by subject only
(secure data handling procedures) without quoting either value, and the paragraphs of
`.../5yzdn1jhn60588yu7iqnu8x1r`, `.../dvee4q3r972gq3dj8tt4r4c42`,
`.../cka0tukunopu3vqts04wqfq2z` and `.../2x8lnap9dmj8q5mw1d7eig0d1`, which it names without
quoting. Those records are served under their published identity with their subject in the
seed table's own voice, as that table's header records for an entry whose published wording
this crate does not have.
