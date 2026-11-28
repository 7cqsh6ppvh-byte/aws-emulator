Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__glue__lakeformation.deploy-cfn-lakeformation-datacellsfilter-missing-row-filter-rolled-back
Issue-Key: lakeformation|ListDataCellsFilter|InvalidInputException
Issue-Commit: c3798ea055fa242ca487bfc5ef2debd6f1bc32f4

# Lake Formation ListDataCellsFilter refuses a call that omits the optional Table filter with InvalidInputException "CatalogId should not be null or empty" instead of listing the caller's filters

> _Note: this issue was identified against the code base at commit `c3798ea055fa242ca487bfc5ef2debd6f1bc32f4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDataCellsFilter

## Description
This is ONE issue with ONE cause. A fixer must close that one cause before submitting.

Cause 1 of 1: ListDataCellsFilter is refused 400 when the request carries no Table member.
AWS: Smithy com.amazonaws.lakeformation#AWSLakeFormation — ListDataCellsFilterRequest has members Table (target TableResource), NextToken and MaxResults, and NONE of them is @required; the operation is @paginated (inputToken NextToken, outputToken NextToken, items DataCellsFilters) and answers HTTP 200 with POST /ListDataCellsFilter. Table is a filter, not a key: omitting it lists every data cells filter visible to the caller in the region. Inside TableResource only DatabaseName is @required, and CatalogId is documented as "The identifier for the Data Catalog. By default, it is the account ID of the caller" — so a CatalogId is never something the caller must supply; it defaults to the caller's account. The operation models InvalidInputException (errorKind client, httpError 400) for input that is actually invalid; a request with no Table is not.
Emulator: the same unfiltered call is refused with HTTP 400 InvalidInputException and the message "CatalogId should not be null or empty" — the whole body of that message is emulator-authored text about a member the request was never required to carry, and it is raised from the absence of the optional Table rather than from any invalid input. The paginator therefore raises on the first page and no listing is possible.
Why: any client enumerating the account's data cells filters (an audit, a drift or cleanup pass, "is the filter this stack created gone after rollback?") must either pass a Table it does not know or cannot call the operation at all. Here it breaks a CloudFormation rollback-absence check: after an AWS::LakeFormation::DataCellsFilter stack rolls back, the unfiltered ListDataCellsFilter that must answer `DataCellsFilters: []` instead raises, so the client sees a 400 where AWS returns an empty, successful page.
Fix: the lakeformation ListDataCellsFilter handler's input validation — treat Table (and TableResource.CatalogId within it) as optional, defaulting the catalog to the caller's account, and list the caller's filters when no Table is given; reserve InvalidInputException for input the model or the service actually rejects.
No open issue covers this operation: the open Lake Formation issues concern ListPermissions (20261125T031909Z), GetDataLakeSettings (20261128T003912Z), AWS::LakeFormation::Resource RoleArn (20261109T153356Z) and AWS::LakeFormation::DataLakeSettings (20261117T120854Z).
Traces: cloudformation__glue__lakeformation.deploy-cfn-lakeformation-datacellsfilter-missing-row-filter-rolled-back

## Evidence
Check cloudformation__glue__lakeformation.deploy-cfn-lakeformation-datacellsfilter-missing-row-filter-rolled-back, verdict [error]:
  botocore.errorfactory.InvalidInputException: An error occurred (InvalidInputException) when calling the ListDataCellsFilter operation: CatalogId should not be null or empty

The call that raised is the unfiltered listing the check makes after the rejected stack reaches ROLLBACK_COMPLETE:
  paginate(lf, "list_data_cells_filter", "DataCellsFilters")   # no Table argument
Expected: HTTP 200 and a page carrying DataCellsFilters (empty once the rolled-back stack's filter is gone), i.e. the check's `listed == []`.
Actual: HTTP 400 InvalidInputException with message "CatalogId should not be null or empty".
Everything before it passes: the rejected stack reaches ROLLBACK_COMPLETE and the Filter row's handler reason matches AWS's. The later filtered call in the same check, paginate(..., Table={"CatalogId": <account>, "DatabaseName": <db>, "Name": <table>}), is never reached.

## Steps to Reproduce
1. Call lakeformation ListDataCellsFilter with an empty request body (no Table, no NextToken, no MaxResults) — e.g. `aws lakeformation list-data-cells-filter` or `lf.get_paginator("list_data_cells_filter").paginate()`.
2. Expect: HTTP 200 with DataCellsFilters listing the data cells filters visible to the caller in the region (an empty list when there are none).
3. Observed: HTTP 400 InvalidInputException "CatalogId should not be null or empty".
4. Full path: CreateStack with AWS::Glue::Database + AWS::Glue::Table + an AWS::LakeFormation::DataCellsFilter that omits RowFilter, wait for ROLLBACK_COMPLETE, then run the unfiltered ListDataCellsFilter to confirm the filter is absent.
5. Or replay the check id in trace_ids.
