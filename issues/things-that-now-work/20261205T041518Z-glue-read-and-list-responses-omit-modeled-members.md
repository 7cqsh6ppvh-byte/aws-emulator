Issue-Source: trace-sweep-divergence
Issue-Trace: glue-account-level-read-apis
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-account-level-read-apis glue-account-wide-readonly-settings glue-data-catalog-export-configuration-read glue-data-catalog-export-configuration-validation-errors glue-glossary-and-term-lifecycle glue-glossary-term-crud-lifecycle glue-glossary-term-lifecycle glue-search-assets-no-matches glue-catalog-list-connection-types glue-cflog-get-tables-paginated-and-filtered glue-tsd-next-token-reused-across-databases glue-workflow-trigger-lifecycle
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|GetDataCatalogExportConfiguration|2xx->2xx|$.ExportSetting
Issue-Key: glue|GetDataCatalogExportConfiguration|2xx->2xx|$.Status
Issue-Key: glue|GetDataCatalogExportConfiguration|2xx->2xx|$.DataQualityExportSetting
Issue-Key: glue|GetDataCatalogExportConfiguration|2xx->2xx|$.DataQualityExportStatus
Issue-Key: glue|GetDataCatalogExportConfiguration|2xx->2xx|$.LineageExportSetting
Issue-Key: glue|GetDataCatalogExportConfiguration|2xx->2xx|$.LineageExportStatus
Issue-Key: glue|ListGlossaryTerms|2xx->2xx|$.GlossaryId
Issue-Key: glue|SearchAssets|2xx->2xx|$.TotalCount
Issue-Key: glue|ListConnectionTypes|2xx->2xx|$.ConnectionTypes[*]
Issue-Key: glue|GetTables|2xx->2xx|$.NextToken
Issue-Key: glue|GetTables|2xx->2xx|$.TableList[*]
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Edges[*].DestinationId
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Edges[*].SourceId
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Nodes[*].UniqueId
Issue-Related: 20261204T140928Z-glue-5-net-new-causes-connection-type-catalog.md
Issue-Commit: af81b4024dd28e8b764114ddda112f8558e3df2c

# Glue read and list responses omit modeled members and mint wrong-shaped ids (8 causes)

> _Note: this issue was identified against the code base at commit `af81b4024dd28e8b764114ddda112f8558e3df2c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDataCatalogExportConfiguration

## Description
Eight net-new read/list-path response-shaping causes in the glue emulator. Every one of them answers HTTP 200, so no client sees an error: the body is simply missing members AWS always returns, carries emulator-authored content where AWS returns a service-owned document, or carries identifiers/pagination tokens whose shape is not the one the service produces. All eight share one component family: the operation's output serializer / state projection.

Cause 1 of 8: GetDataCatalogExportConfiguration returns an empty object for a never-configured account.
AWS: recorded behavior only. The on-disk Smithy model's GetDataCatalogExportConfigurationOutput models CreatedAt, UpdatedAt, S3TablesConfiguration, Assets, Lineage and DataQuality and says nothing about the members the recording asserts, so the model is silent here. The recording shows HTTP 200 whose body carries ExportSetting and Status, both reporting the disabled default when nothing has ever been configured on the account. The requirement is that the read always reports the account's export setting and its status, never an empty body.
Emulator: HTTP 200 with neither member present ($.ExportSetting missing, $.Status missing).
Why: a client cannot tell whether catalog export is enabled or disabled — the status field it reads is absent, so a disabled account is indistinguishable from an unsupported or broken call and SDK-level accessors come back null.
Fix: the GetDataCatalogExportConfiguration handler and its output serializer — project the account's export configuration (including its defaults) into the response instead of serializing an empty struct.
Traces: glue-account-level-read-apis#task#1 (representative); same cluster also glue-account-wide-readonly-settings#task#1 and glue-data-catalog-export-configuration-read#task#1.

Cause 2 of 8: GetDataCatalogExportConfiguration returns none of its members after a configuration has been written.
AWS: recorded behavior only (same model gap as cause 1). After the export configuration has been set, the recording's 200 carries ExportSetting, Status, LineageExportSetting, LineageExportStatus, DataQualityExportSetting and DataQualityExportStatus — i.e. a setting and a status member per export family.
Emulator: HTTP 200 with all six members missing.
Why: the write is invisible on read-back, so a client that configures catalog export and then confirms it concludes the configuration did not take.
Fix: the GetDataCatalogExportConfiguration handler and the state it reads the per-family export settings from.
Traces: glue-data-catalog-export-configuration-validation-errors#task#3.

Cause 3 of 8: ListGlossaryTerms omits GlossaryId.
AWS: recorded behavior only — Smithy models ListGlossaryTermsResponse as Items + NextToken only, so the model does not cover this member; the recording's 200 additionally carries GlossaryId, echoing the glossary the listed terms belong to (the id the request's GlossaryIdentifier resolved to). The value is per-run; the requirement is that the member is present and equals the resolved glossary id.
Emulator: HTTP 200 with $.GlossaryId missing.
Why: a client paging terms across several glossaries loses the correlation between a page and its glossary and must re-derive it from the request.
Fix: the ListGlossaryTerms handler/serializer — echo the resolved glossary id onto the response.
Traces: glue-glossary-and-term-lifecycle#task#6; same cluster also glue-glossary-term-crud-lifecycle#task#5 and glue-glossary-term-lifecycle#task#6.

Cause 4 of 8: SearchAssets omits TotalCount on an empty result.
AWS: recorded behavior only — Smithy models SearchAssetsOutput as Items + NextToken, so the member is not modeled; the recording's 200 for a search that matches nothing carries TotalCount with the value 0. The requirement is that the count member is always serialized, including the zero case, rather than elided as empty.
Emulator: HTTP 200 with $.TotalCount missing.
Why: a client reading the result count to decide whether to page or to report "no matches" gets a null and cannot distinguish "zero hits" from "count not reported".
Fix: the SearchAssets handler/serializer — always emit the match count, do not skip it when it is zero.
Traces: glue-search-assets-no-matches#task#1.

Cause 5 of 8: the ListConnectionTypes catalog is an emulator-authored document rather than the service's.
AWS: the connection-type catalog is a fixed, service-owned list (Smithy: ListConnectionTypes -> ConnectionTypeList of ConnectionTypeBrief). Per the recording, each brief's Description is AWS's own vendor text (for ADOBEANALYTICS, "Adobe Analytics is a business intelligence solution for combining and analyzing data from any digital point in the customer journey."; for ASANA, "Asana is a work management platform used by individuals and teams to track tasks and deliverables in one place."), Capabilities carries exactly the flags AWS sets for that type (SupportedAuthenticationTypes, SupportedComputeEnvironments, SupportedDataOperations, SupportsCatalogFederation, SupportsCustomHttpProxy, SupportsServiceManagedAuthorization — and no SupportsResourceRetrieval), and LogoUrl is the service's static catalog URL for the type, with the shared default logo path for types that have none.
Emulator: the same entries carry paraphrased, emulator-written Descriptions ("A connection to the Adobe Analytics data source, read through its own REST API."), an extra Capabilities member SupportsResourceRetrieval: false that AWS does not return, and a LogoUrl pointing at the emulator's own origin instead of the service's catalog URL. The host and port in that URL are per-run and are not the requirement; announcing a self-referential origin instead of the service's catalog URL is.
Why: the catalog is reference data — a console or client that renders connection types shows wrong descriptions, broken logos, and reads a capability flag the real service never reports, so capability-driven branching takes a different path than on AWS.
Fix: the ListConnectionTypes handler's static catalog data and its serializer. Related open issue 20261204T140928Z-glue-5-net-new-causes-connection-type-catalog.md covers the LogoUrl-only cluster of glue-connection-type-catalog#task#1 and DescribeConnectionType; it does not carry this fixture/step, so this cause is net-new.
Traces: glue-catalog-list-connection-types#task#1.

Cause 6 of 8: the GetTables continuation token is not shaped like the service's.
AWS: Smithy models GetTables as paginated with inputToken/outputToken NextToken targeting Token (an opaque string). The recording does not pin the token's exact bytes — they are per-run — but it does pin its form, and the emulator's token does not match it.
Emulator: returns a token that is a base64 wrapper around its own JSON cursor object ({"cursor": ...}), which fails the recorded token's shape.
Why: a client that persists or validates a continuation token (length/charset assumptions, round-tripping it through a store) behaves differently against the emulator than against AWS.
Fix: the GetTables pagination token encoder (the operation's pagination/state component). Hypothesis: the emulator mints its own cursor envelope rather than the opaque token form the service uses.
Traces: glue-cflog-get-tables-paginated-and-filtered#task#6; same cluster also glue-tsd-next-token-reused-across-databases#task#8.

Cause 7 of 8: GetTables ignores the page size on a continued page and ends pagination early.
AWS: Smithy models GetTables with MaxResults (CatalogGetterPageSize, range 1-100) bound as the pageSize of its pagination, so each page returns at most MaxResults tables and a NextToken while more remain. In the recording the continued page returns a single table plus a NextToken.
Emulator: the same continued page returns all remaining tables ($.TableList[1] extra) and no NextToken at all ($.NextToken missing), i.e. it serves the rest of the result set in one page and declares the listing complete.
Why: a client that pages with a fixed MaxResults receives pages larger than it asked for (breaking buffer/batch sizing) and a differently shaped page sequence; code that asserts page sizes or counts round-trips diverges.
Fix: the GetTables handler's pagination logic — apply MaxResults to continued pages and keep emitting NextToken while tables remain.
Traces: glue-cflog-get-tables-paginated-and-filtered#task#7.

Cause 8 of 8: GetWorkflow's graph identifies nodes and edges with raw UUIDs.
AWS: Smithy: Node.UniqueId targets NameString (length 1-255, printable charset) and is documented as "The unique Id assigned to the node within the workflow"; Edge.SourceId/DestinationId likewise target NameString. The recording does not assert the exact values (they are per-run) but does pin their shape, and the emulator's values fail it.
Emulator: mints a bare RFC-4122 UUID per node and reuses it as the edge's SourceId/DestinationId. Hypothesis: AWS derives the node id from the workflow component it represents (its type and name) rather than from a random generator, which is why the recorded shape differs.
Why: a client that correlates a workflow graph node with the trigger/job/crawler it represents — or that pattern-matches node ids — cannot do so against the emulator's opaque random ids.
Fix: the GetWorkflow handler's graph projection (node/edge id derivation in the workflow state).
Traces: glue-workflow-trigger-lifecycle#task#7.

## Evidence
Replay of trace set simparity-wire-aws-v1 (232 fixtures, 1709 steps, 92.1%). Expected vs actual per cause:

1) GetDataCatalogExportConfiguration, glue-account-level-read-apis#task#1 — expected 200 with $.ExportSetting='DISABLED', $.Status='DISABLED'; actual 200, both members absent (detail: "$.ExportSetting: missing (expected 'DISABLED', got None); $.Status: missing (expected 'DISABLED', got None)"). Also glue-account-wide-readonly-settings#task#1, glue-data-catalog-export-configuration-read#task#1.

2) GetDataCatalogExportConfiguration, glue-data-catalog-export-configuration-validation-errors#task#3 — expected 200 carrying DataQualityExportSetting, DataQualityExportStatus, ExportSetting, LineageExportSetting, LineageExportStatus, Status; actual 200 with all six missing.

3) ListGlossaryTerms, glue-glossary-and-term-lifecycle#task#6 — expected 200 with $.GlossaryId set to the resolved glossary id; actual 200, $.GlossaryId missing.

4) SearchAssets, glue-search-assets-no-matches#task#1 — expected 200 with $.TotalCount=0; actual 200, $.TotalCount missing.

5) ListConnectionTypes, glue-catalog-list-connection-types#task#1 — every ConnectionTypes[i] diverges. For [0] ADOBEANALYTICS expected Description 'Adobe Analytics is a business intelligence solution for combining and analyzing data from any digital point in the customer journey.', Capabilities without SupportsResourceRetrieval, LogoUrl the service catalog URL; actual Description 'A connection to the Adobe Analytics data source, read through its own REST API.', Capabilities with extra 'SupportsResourceRetrieval': False, LogoUrl an emulator-origin URL '/connection-types/ADOBEANALYTICS/logo.svg'.

6) GetTables, glue-cflog-get-tables-paginated-and-filtered#task#6 — $.NextToken value_mismatch: recorded token shape not asserted by value, actual a base64 envelope decoding to {"cursor":...}. Also glue-tsd-next-token-reused-across-databases#task#8.

7) GetTables, glue-cflog-get-tables-paginated-and-filtered#task#7 — expected 200 with one table and a NextToken; actual 200 with an extra table ($.TableList[1] extra, table 'elb_logs') and $.NextToken missing.

8) GetWorkflow, glue-workflow-trigger-lifecycle#task#7 — $.Workflow.Graph.Nodes[0].UniqueId, Nodes[1].UniqueId, Edges[0].SourceId, Edges[0].DestinationId all value_mismatch against the recorded shape; actual values are bare UUIDs (e.g. node id reused verbatim as the edge endpoint).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Cause 1: replay fixture glue-account-level-read-apis step task#1 (GetDataCatalogExportConfiguration on an account that has never configured catalog export) and inspect the 200 body for ExportSetting/Status.
4. Cause 2: replay glue-data-catalog-export-configuration-validation-errors step task#3 and inspect the 200 body for the six export setting/status members.
5. Cause 3: replay glue-glossary-and-term-lifecycle step task#6 (ListGlossaryTerms) and look for GlossaryId.
6. Cause 4: replay glue-search-assets-no-matches step task#1 (SearchAssets with no matching asset) and look for TotalCount.
7. Cause 5: replay glue-catalog-list-connection-types step task#1 (ListConnectionTypes) and compare each ConnectionTypes entry's Description, Capabilities key set and LogoUrl.
8. Cause 6/7: replay glue-cflog-get-tables-paginated-and-filtered steps task#6 and task#7 (GetTables paging with MaxResults) and compare the NextToken form and the page contents.
9. Cause 8: replay glue-workflow-trigger-lifecycle step task#7 (GetWorkflow with IncludeGraph) and compare Nodes[].UniqueId / Edges[].SourceId / Edges[].DestinationId.
