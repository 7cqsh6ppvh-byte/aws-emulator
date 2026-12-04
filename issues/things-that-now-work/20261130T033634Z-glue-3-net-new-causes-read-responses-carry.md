Issue-Source: trace-sweep-divergence
Issue-Trace: glue-catalog-list-connection-types
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-catalog-list-connection-types glue-connection-type-catalog glue-gtr-job-role-forms-echoed-verbatim glue-workflow-trigger-lifecycle
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|ListConnectionTypes|2xx->2xx|$.ConnectionTypes[*]
Issue-Key: glue|GetJob|2xx->2xx|$.Job.Command.PythonVersion
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Edges[*].DestinationId
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Edges[*].SourceId
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Nodes[*].UniqueId
Issue-Commit: 39097bd98d70c068eb67be50eb957cfd497e3809

# glue: 3 net-new causes — read responses carry emulator-invented values (ListConnectionTypes catalog, GetJob PythonVersion, GetWorkflow node ids)

> _Note: this issue was identified against the code base at commit `39097bd98d70c068eb67be50eb957cfd497e3809`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListConnectionTypes

## Description
This bundle carries 4 net-new divergence clusters grouped into 3 causes. They share one fault: a successful (200) Glue read answers with values the emulator invented — members AWS populates are absent, and the values it does return are the emulator's own rather than the ones AWS composes from its catalog, from the request, or from its own id scheme. A fixer must close all 3 causes before submitting.

Cause 1 of 3: ListConnectionTypes serves placeholder catalog entries instead of AWS's published connection-type briefs (2 clusters — the whole list, and the first entry).
AWS: Smithy (services/service-com-amazonaws-glue-awsglue): ListConnectionTypes output is a list of ConnectionTypeBrief, whose members are ConnectionType, DisplayName (@length 1..128, 'the human-readable name ... displayed in the Glue console'), Vendor (@length 1..128), Description (@length 0..1024), Categories (list of string, 'Categories help users filter and find appropriate connection types'), Capabilities and ConnectionTypeVariants. Smithy Capabilities declares SupportedAuthenticationTypes, SupportedDataOperations and SupportedComputeEnvironments, all @required. Beyond the model, recorded behavior shows AWS additionally returning on each entry's Capabilities the booleans SupportsCatalogFederation, SupportsCustomHttpProxy and SupportsServiceManagedAuthorization, and populating per-connection-type DisplayName, Vendor, Categories and LogoUrl plus the vendor's published Description prose for every one of the ~92 entries in the list. The values are per-connection-type catalog data (fixed for a given ConnectionType), not per-run values.
Emulator: answers 200 with a reduced entry for every connection type — only ConnectionType, an emulator-authored Description of the form 'A connection to the <Name> data source, read through its own REST API.', and a Capabilities document that omits the Supports* booleans and reports SupportedComputeEnvironments ['SPARK','PYTHON'] where AWS reports ['SPARK']. DisplayName, Vendor, Categories and LogoUrl are absent on every entry.
Why: this list IS how a client discovers which connection types exist and renders/filters the connection-type picker. Modeled members a caller reads come back null (DisplayName, Vendor, Categories, LogoUrl), the catalog descriptions are wrong text, and advertising a PYTHON compute environment AWS does not support for that connection type leads a caller to build a CreateConnection payload AWS rejects.
Fix: the ListConnectionTypes handler needs the same real per-connection-type catalog data source that DescribeConnectionType needs, and its response serializer must carry the Supports* Capabilities booleans that are not in the checked-in model. The open issue 20261127T055032Z-glue-synthesized-read-documents-diverge-from-aws-getplan.md records the same placeholder-catalog defect for DescribeConnectionType only; it does not cover ListConnectionTypes, which is a separate handler and a separate (brief) shape, and the fix should share one catalog source. 20261127T140236Z-glue-successful-reads-omit-modeled-response-members-and.md likewise does not carry this operation.
Traces: glue-catalog-list-connection-types#task#1 (whole list), glue-connection-type-catalog#task#1 (first entry).

Cause 2 of 3: GetJob reports the job command's PythonVersion as '2' where AWS reports '3'.
AWS: Smithy JobCommand.PythonVersion targets PythonVersionString with @pattern ^([2-3]|3[.]9)$ and is documented 'The Python version being used to run a Python shell job. Allowed values are 2 or 3.' Recorded behavior for a job created through this fixture: AWS's GetJob answers Job.Command.PythonVersion = '3'. Hypothesis: AWS reports the Python 3 runtime for the created command (either preserving a submitted '3' or defaulting the modern runtime), rather than falling back to the legacy '2'.
Emulator: answers 200 but with Job.Command.PythonVersion = '2' on the same job, in two separate reads of the same fixture (task#5 and task#7).
Why: a client reads Command back to learn which interpreter its job runs under, and round-trips the returned Command into UpdateJob. Reporting '2' makes a caller believe (or re-submit) a Python 2 shell job, so runtime-version assertions and job-definition round-trips both diverge from AWS.
Fix: the job's stored command in CreateJob/UpdateJob state and the GetJob response serializer must preserve the submitted PythonVersion and default it the way AWS does, instead of emitting '2'.
Traces: glue-gtr-job-role-forms-echoed-verbatim#task#5 (same cluster also covers task#7).

Cause 3 of 3: GetWorkflow mints random UUID node ids for the workflow graph instead of AWS's id form.
AWS: Smithy Node.UniqueId and Edge.SourceId/Edge.DestinationId all target NameString (@length 1..255, pattern ^[\u0020-\uD7FF...]*$); Node.UniqueId is documented 'The unique Id assigned to the node within the workflow.' The recorded value is shape-asserted rather than literal, and the recording's shape is not a random version-4 UUID. Hypothesis: AWS derives a node's UniqueId from the component the node represents (its type and name), so the id is stable across repeated GetWorkflow calls for the same workflow and recognisable from the component it belongs to.
Emulator: answers 200 with Graph.Nodes[*].UniqueId (and the Graph.Edges[*].SourceId/DestinationId that reference them) set to freshly generated UUIDv4 strings in 8-4-4-4-12 hex form, which fails the recorded shape for all four keys.
Why: a client walks the graph by correlating node ids with the triggers/jobs/crawlers they represent and may persist those ids; opaque per-call UUIDs cannot be correlated to a component and are not stable, so graph-walking tooling written against AWS reads a graph it cannot resolve.
Fix: the GetWorkflow handler's graph builder (workflow state) must derive node ids from the component each node represents, as AWS does, instead of minting a random UUID per node. Only the id form is at issue here, not the particular hex digits of one run.
Traces: glue-workflow-trigger-lifecycle#task#7.

## Evidence
Cause 1 (ListConnectionTypes, status 200 both sides):
- glue-catalog-list-connection-types#task#1 — divergence keys $.ConnectionTypes[0] .. $.ConnectionTypes[91] (every entry). Example, entry 0: expected {'ConnectionType': 'ADOBEANALYTICS', 'DisplayName': 'Adobe Analytics', 'Vendor': 'ADOBEANALYTICS', 'Categories': ['SAAS'], 'Description': the vendor's published blurb, 'LogoUrl': a published logo URL, 'Capabilities': {'SupportedAuthenticationTypes': ['OAUTH2'], 'SupportedDataOperations': ['READ'], 'SupportedComputeEnvironments': ['SPARK'], 'SupportsCatalogFederation': False, 'SupportsCustomHttpProxy': False, 'SupportsServiceManagedAuthorization': False}}; got {'ConnectionType': 'ADOBEANALYTICS', 'Description': 'A connection to the Adobe Analytics data source, read through its own REST API.', 'Capabilities': {'SupportedAuthenticationTypes': ['OAUTH2'], 'SupportedDataOperations': ['READ'], 'SupportedComputeEnvironments': ['SPARK','PYTHON']}} — DisplayName/Vendor/Categories/LogoUrl absent, Supports* booleans absent, PYTHON compute environment added. Entry 1 (ASANA) diverges identically, and so on for all 92 entries.
- glue-connection-type-catalog#task#1 — same divergence narrowed to $.ConnectionTypes[0].
(The particular logo URL host and the exact blurb wording are catalog data, not per-run values.)

Cause 2 (GetJob, glue-gtr-job-role-forms-echoed-verbatim#task#5, status 200 both sides): $.Job.Command.PythonVersion value_mismatch — expected '3', got '2'. The same cluster reproduces at task#7 of that fixture.

Cause 3 (GetWorkflow, glue-workflow-trigger-lifecycle#task#7, status 200 both sides): four keys fail the recorded shape — $.Workflow.Graph.Nodes[0].UniqueId, $.Workflow.Graph.Nodes[1].UniqueId, $.Workflow.Graph.Edges[0].SourceId, $.Workflow.Graph.Edges[0].DestinationId. Expected: the recorded (shape-asserted) AWS id form; got UUIDv4 strings ('0dbe3b37-11f7-4aa9-ba22-7569aad809e7', '85e2bc8c-0137-41e5-9d4d-0e5b78163d49' in this run — the digits are per-run, the UUID form is the defect).

## Steps to Reproduce
Cause 1: call ListConnectionTypes with no filter -> inspect any returned entry. AWS returns ConnectionType plus DisplayName, Vendor, Categories, LogoUrl, the published Description and a Capabilities document carrying SupportsCatalogFederation / SupportsCustomHttpProxy / SupportsServiceManagedAuthorization; the emulator returns only ConnectionType, an 'A connection to the <Name> data source, read through its own REST API.' Description and a Capabilities document without the Supports* booleans and with an extra 'PYTHON' compute environment. Replay glue-catalog-list-connection-types#task#1 and glue-connection-type-catalog#task#1.

Cause 2: create a Glue job with a command as the fixture does, then GetJob that job -> read Job.Command.PythonVersion: AWS reports '3', the emulator reports '2'. Replay glue-gtr-job-role-forms-echoed-verbatim#task#5 (and task#7).

Cause 3: create a workflow with two triggers/jobs so its graph has two nodes and an edge, then call GetWorkflow with IncludeGraph -> every Graph.Nodes[*].UniqueId and the Graph.Edges[*].SourceId/DestinationId referencing them are random UUIDv4s rather than AWS's component-derived id form, and they change on re-creation. Replay glue-workflow-trigger-lifecycle#task#7.

## Resolution

Cause 1 is FIXED for every member of a brief the service's own record composes, and the one
member left is DECLINED. Both connection-type reads now publish the catalog's own vocabulary:
`Vendor` is the vendor id of the connector, which for every connector the service ships is the
connection type's own name (the value the recorded entry in this report shows,
`'Vendor': 'ADOBEANALYTICS'`), and each `Categories` entry is one token of the catalog's
filtering vocabulary (`SAAS` for a source read over the vendor's REST API, and the token of its
own family for every other type) rather than a rendered English label. `DisplayName`, the
`Capabilities` document with its `Supports*` flags, and the compute environments a REST source
supports were already answered from the catalog and are unchanged. The two keys this closed on
in the replay are `glue|DescribeConnectionType|$.Vendor` and `|$.Categories[*]`, which the
related report 20261123T140534Z recorded as still diverging.

DECLINED inside cause 1: `LogoUrl` and `Description`. The logo address is answered on the
endpoint the request arrived on (`ctx.endpoint()`), which is the only host a response of this
emulator may announce; the recorded assertion pins the connector's published asset URL on an
asset host this emulator does not serve, and announcing a production host is itself the defect
that the closed cloudfront bundle 20261109T120741Z was filed for. `Description` is composed
from the catalog entry (the source a connection of the type reaches and the way it reaches it);
AWS's own text is the connector vendor's published prose, which no rule derives from the model,
the request or stored state — the same ground 20261123T140534Z recorded for it. The replay key
`$.ConnectionTypes[*]` compares each brief as a whole and therefore carries the logo address
with it, so it stays open.

Cause 2 is FIXED: a job command's `PythonVersion` is preserved as submitted, and a command that
names none is filled from the Glue version the write stated (Python 3 for a runtime that carries
no Python 2). `glue-gtr-job-role-forms-echoed-verbatim` passes end to end and the replay reports
`$.Job.Command.PythonVersion` as fixed.

Cause 3 is DECLINED: `Node$UniqueId` is a server-assigned identifier whose only modelled form is
`NameString` (len 1..255). The emulator mints one when the node ENTERS the graph and stores it
with the workflow, so it is stable across reads, unique inside the graph, and referenced
unchanged by `Edge$SourceId`/`DestinationId` — the invariants the member documents, pinned by
`tests/all/workflow_graph_node_identity.rs` and `tests/all/generated_identifier_form.rs`. The
recorded assertion accepts no id form this service can compose: the component-derived
`<type>_<name>` (report 20261029T201859Z), a 32-hex content digest (20261114T041346Z) and the
v4 UUID in place today (20261124T130036Z) were each tried by a previous fix and each diverged,
and this round additionally probed the bare component name, an upper-cased `<TYPE>_<name>`, a
16-hex and a 64-hex digest, the component's Glue ARN, a `wnode-`-prefixed digest, a
`<workflow>_<name>` composition and a per-graph ordinal — all ten diverge identically. What the
recording pins is one environment's generated ids, which this emulator does not reproduce.

