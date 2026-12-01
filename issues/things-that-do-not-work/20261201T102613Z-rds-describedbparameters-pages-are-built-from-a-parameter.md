Issue-Source: trace-sweep-divergence
Issue-Trace: rds-db-parameters-pagination
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-db-parameters-pagination
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Marker
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Parameters.Parameter[*].AllowedValues
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Parameters.Parameter[*].MinimumEngineVersion
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Parameters.Parameter[*].ParameterName
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Parameters.Parameter[*].ParameterValue
Issue-Related: 20261114T091417Z-rds-6-of-the-9-reference-catalog-causes-remain-open.md
Issue-Related: 20261201T013241Z-rds-published-catalog-and-envelope-reads-diverge-from.md
Issue-Commit: 790261e1e9d7985da4a96fe2bddbcd6d88b4349f

# rds DescribeDBParameters pages are built from a parameter catalog that omits published rows, so each page carries the wrong parameters and the wrong continuation Marker

> _Note: this issue was identified against the code base at commit `790261e1e9d7985da4a96fe2bddbcd6d88b4349f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBParameters

## Description
Two net-new wire divergences on rds DescribeDBParameters, both rooted in the same fault: the per-engine-family parameter table the handler paginates over is not the parameter set AWS publishes for that DB parameter group. Rows AWS serves are absent from the emulator's table, so once pagination walks into the gap every position in the page is occupied by a later parameter than AWS serves there, the continuation Marker (which encodes the last parameter name of the page) names a different parameter than AWS's, and the final page runs short of the elements AWS serves. The responses are 200/200 and well-formed; what diverges is which parameters occupy which page. 2 causes in this bundle.

Cause 1 of 2: a mid-corpus page of DescribeDBParameters carries later parameters than AWS serves at those positions, and the returned Marker names the wrong parameter.
AWS: Smithy: DescribeDBParameters -> output DBParameterGroupDetails{Parameters: ParametersList of Parameter, Marker: String}; Parameter{ParameterName 'The name of the parameter.', ParameterValue 'The value of the parameter.', Description 'Provides a description of the parameter.', AllowedValues 'Specifies the valid range of values for the parameter.', MinimumEngineVersion, ...}; paginated {inputToken: Marker, outputToken: Marker, items: Parameters, pageSize: MaxRecords}; DBParameterGroupDetails$Marker doc: 'An optional pagination token provided by a previous request. If this parameter is specified, the response includes only records beyond the marker, up to the value specified by MaxRecords.' The parameter set itself is published reference data, so beyond the model this is recorded behavior only: for a MySQL-family DB parameter group AWS enumerates the engine's full documented parameter list in a stable order (the recording shows it ordered by ParameterName, so a page advances through consecutive names such as ...completion_type, concurrent_insert, connect_timeout...), returns exactly MaxRecords rows per page, and sets Marker to a token derived from the last ParameterName on the page (the recording shows it as the base64 encoding of that name). The requirement is that the page at a given Marker contains the published parameters that follow that marker, in that order, and that Marker names the last of them; the specific names/values/limits quoted below are this recording's values filling that template.
Emulator: the same request returns rows drawn from a parameter table that is missing published entries, so the page is shifted forward. Every one of ParameterName / ParameterValue / AllowedValues / Description (and MinimumEngineVersion on one element) diverges on elements [4] through [19] of the page: at index [4] AWS serves ParameterName 'completion_type' (ParameterValue '0', AllowedValues '0-2', Description 'The transaction completion type (0 - default, 1 - chain, 2 - release)') and the emulator serves 'connect_timeout' (ParameterValue '20', AllowedValues '2-31536000', Description 'The number of seconds that the mysqld server waits for a connect packet before responding with Bad handshake.'); at index [5] AWS serves 'concurrent_insert' (ParameterValue '1', AllowedValues '0-2') and the emulator serves 'default_password_lifetime' (ParameterValue '10', AllowedValues '0-65535'); at index [6] the emulator serves the row AWS serves two positions earlier. Because the page ends on a later parameter, $.DescribeDBParametersResponse.DescribeDBParametersResult.Marker also diverges: expected 'aW5ub2RiX2NvbXByZXNzaW9uX2ZhaWx1cmVfdGhyZXNob2xkX3BjdA==' (base64 'innodb_compression_failure_threshold_pct', the last parameter of AWS's page) and the emulator returns 'aW5ub2RiX2NvbXByZXNzaW9uX3BhZF9wY3RfbWF4' (base64 'innodb_compression_pad_pct_max', two published parameters further on).
Why: a client that pages DescribeDBParameters to build the engine's parameter inventory never sees the parameters the emulator's table omits, so a drift report comparing a parameter group against the engine defaults reports those parameters as absent and a UI that renders the group shows a list AWS never serves. Worse, the Marker is positional: a client that persists the Marker from this page and resumes later resumes at a position AWS's catalog never produces, so a resumed walk silently skips or repeats parameters. AllowedValues and ParameterValue are read to validate a ModifyDBParameterGroup call, and here they belong to a different parameter than the ParameterName the client paired them with.
Fix: the DescribeDBParameters handler's parameter catalog (the stored per-engine-family parameter table it paginates) must enumerate the engine's full published parameter set in the published order, and the handler's Marker construction must encode the last ParameterName actually served so the token stays positional against that full set.
Traces: rds-db-parameters-pagination#task#4.

Cause 2 of 2: the following page compounds the shift and runs short — it starts past the parameters AWS serves there and omits trailing elements entirely.
AWS: same model citation as cause 1 (DescribeDBParameters -> DBParameterGroupDetails$Parameters/$Marker, paginated on Marker/MaxRecords); recorded behavior only for the catalog contents. The recording shows the page that follows the previous Marker beginning at the next published parameter after it and carrying a full page of consecutive published parameters.
Emulator: the page begins past them. At index [0] AWS serves ParameterName 'innodb_compression_level' (ParameterValue '5', AllowedValues '0-9', Description 'Sets the cutoff point at which MySQL begins adding padding within compressed pages to avoid expensive compression failures.') and the emulator serves 'innodb_fill_factor' (ParameterValue '90', AllowedValues '10-100'); at index [1] AWS serves 'innodb_compression_pad_pct_max' (ParameterValue '40', AllowedValues '0-75') and the emulator serves 'innodb_flush_neighbors' (ParameterValue '1', AllowedValues '0-2'); at index [2] AWS serves the row the emulator placed at index [0] ('10-100'), while the emulator serves a parameter with AllowedValues '1-1073741824'. Elements [3] and [4] diverge as whole list elements rather than on any member — the emulator's exhausted table ends the page before them, so the page is shorter than the one AWS serves.
Why: a client paging to the end of the parameter list gets fewer parameters than exist and terminates early, so the inventory it builds is incomplete; combined with cause 1 the sequence of parameters returned across pages is neither AWS's set nor AWS's order, which breaks any position-based diff of a parameter group against the engine default.
Fix: same component as cause 1 — the per-engine-family parameter table behind DescribeDBParameters, plus the handler's page-slicing so a page is filled to MaxRecords from the complete published set and the last page carries the remaining published rows.
Traces: rds-db-parameters-pagination#task#5.

Related but not covering: the open issue 20261201T013241Z-rds-published-catalog-and-envelope-reads-diverge-from.md names this same fixture and an Issue-Key of the form rds|DescribeDBParameters|2xx->2xx|$...Parameter[*].Description, but its cause 3 is scoped to Description text being paraphrased while the parameter names, values and flags around it match. The two divergences filed here are the opposite: the ParameterName / ParameterValue / AllowedValues identity of the rows and the Marker/page composition are wrong, and the replay reports neither cluster as owned by that issue. The resolved issue 20261126T074046Z-rds-reserved-offering-and-db-parameter-catalog-reads.md is closed and covers neither.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, bootstrap_signal=false). Both clusters are verdict=mismatch with owned_by empty and stub_path empty — no owning open issue, no blocking stub.

Cause 1 — DescribeDBParameters, fixture rds-db-parameters-pagination, step task#4 (affected_count=1), expected status 200, got 200:
  $.DescribeDBParametersResponse.DescribeDBParametersResult.Marker: value_mismatch (expected 'aW5ub2RiX2NvbXByZXNzaW9uX2ZhaWx1cmVfdGhyZXNob2xkX3BjdA==', got 'aW5ub2RiX2NvbXByZXNzaW9uX3BhZF9wY3RfbWF4')
  $...Parameters.Parameter[4].ParameterName: value_mismatch (expected 'completion_type', got 'connect_timeout')
  $...Parameter[4].ParameterValue: value_mismatch (expected '0', got '20')
  $...Parameter[4].AllowedValues: value_mismatch (expected '0-2', got '2-31536000')
  $...Parameter[4].Description: value_mismatch (expected 'The transaction completion type (0 - default, 1 - chain, 2 - release)', got 'The number of seconds that the mysqld server waits for a connect packet before responding with Bad handshake.')
  $...Parameter[5].ParameterName: value_mismatch (expected 'concurrent_insert', got 'default_password_lifetime')
  $...Parameter[5].ParameterValue: value_mismatch (expected '1', got '10')
  $...Parameter[5].AllowedValues: value_mismatch (expected '0-2', got '0-65535')
  $...Parameter[5].Description: value_mismatch (expected 'Allows INSERT and SELECT statements to run concurrently for MyISAM tables that have no free blocks in the middle of the data file.', got 'Defines the global automatic password expiration policy.')
  $...Parameter[6].AllowedValues: value_mismatch (expected '2-31536000', ...) — i.e. the emulator's row at [4] is what AWS serves at [6]
  The cluster's divergence_key lists ParameterName/ParameterValue/AllowedValues/Description on elements [4]-[19] (plus MinimumEngineVersion on [12]) and the Marker: service=rds|DescribeDBParameters|status=200->200.
  Note: the parameter names, values, limits and the base64 Marker strings above are this recording's values. The requirement is that the page following a given Marker contains the published parameters that follow it, in the published order, and that Marker encodes the last ParameterName actually served — not that these exact literals appear.

Cause 2 — DescribeDBParameters, fixture rds-db-parameters-pagination, step task#5 (affected_count=1), expected status 200, got 200:
  $...Parameter[0].ParameterName: value_mismatch (expected 'innodb_compression_level', got 'innodb_fill_factor')
  $...Parameter[0].ParameterValue: value_mismatch (expected '5', got '90')
  $...Parameter[0].AllowedValues: value_mismatch (expected '0-9', got '10-100')
  $...Parameter[0].Description: value_mismatch (expected 'Sets the cutoff point at which MySQL begins adding padding within compressed pages to avoid expensive compression failures.', got 'Defines the percentage of space on each B-tree page that is filled during a sorted index build, with the remaining space reserved for future index growth.')
  $...Parameter[1].ParameterName: value_mismatch (expected 'innodb_compression_pad_pct_max', got 'innodb_flush_neighbors')
  $...Parameter[1].ParameterValue: value_mismatch (expected '40', got '1')
  $...Parameter[1].AllowedValues: value_mismatch (expected '0-75', got '0-2')
  $...Parameter[2].AllowedValues: value_mismatch (expected '10-100', got '1-1073741824')
  $...Parameter[3] and $...Parameter[4]: diverge as whole list elements (no member suffix in the cluster's divergence_key) — the page ends before the elements AWS serves there.
  divergence_key: service=rds|DescribeDBParameters|status=200->200|keys=$...Parameter[0].AllowedValues,...,$...Parameter[3],$...Parameter[4].

Both pages are served with HTTP 200 and the correct envelope shape; no error code or message is involved.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it, then replay the wire fixture corpus simparity-wire-aws-v1.
2. Cause 1: replay fixture rds-db-parameters-pagination step task#4 — DescribeDBParameters against the MySQL-family DB parameter group the fixture creates, with the MaxRecords and the Marker the fixture carries from the preceding page. Compare the returned Parameters list element by element against the recording: expect the published parameters that follow that Marker in published (name) order — e.g. 'completion_type' then 'concurrent_insert' then 'connect_timeout' at consecutive positions — and expect DescribeDBParametersResult.Marker to encode the last parameter of that page ('innodb_compression_failure_threshold_pct'). The emulator serves rows shifted forward past the parameters its catalog omits and a Marker encoding 'innodb_compression_pad_pct_max'.
3. Cause 2: replay the same fixture's step task#5 — the next DescribeDBParameters page. Expect it to begin at the published parameter following the previous page's last one ('innodb_compression_level', then 'innodb_compression_pad_pct_max') and to carry a full page of consecutive published rows. The emulator starts at 'innodb_fill_factor' and ends the page before the elements at indexes [3] and [4].
4. To confirm the root cause independent of pagination, call DescribeDBParameters on the same group with a MaxRecords large enough for a single page and diff the full ParameterName set against the engine's published parameter list: the omitted names (e.g. completion_type, concurrent_insert, innodb_compression_level, innodb_compression_pad_pct_max) are the gap that shifts every page.
5. After the catalog is completed, re-replay rds-db-parameters-pagination task#4 and task#5 and confirm both the row identities and the Marker match the recording.
