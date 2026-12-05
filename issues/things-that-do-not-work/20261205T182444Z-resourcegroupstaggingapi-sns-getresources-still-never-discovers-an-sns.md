Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one
Issue-Key: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one|_get_resources#14|Timeout|time.sleep(poll_s)
Issue-Commit: ddf165213b4b61ef9835fa35d29c74b5927477b6

# resourcegroupstaggingapi__sns: GetResources still never discovers an SNS topic by a tag written through SNS (CreateTopic Tags) — the tag-filter poll matches nothing and the check reaches no verdict

> _Note: this issue was identified against the code base at commit `ddf165213b4b61ef9835fa35d29c74b5927477b6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetResources

## Description
Cause 1 of 1: tags written on an SNS topic through SNS's own tagging surface (CreateTopic with Tags, and by extension SNS TagResource/UntagResource) are never published into the cross-service tag index that resourcegroupstaggingapi GetResources reads, so GetResources with a matching TagFilters entry answers HTTP 200 with an empty ResourceTagMappingList indefinitely. The check polls that filter every 2 s for its whole convergence budget, never matches, and is cut at the harness ceiling, so neither the positive match nor the two downstream requirements of the same index (a different value must NOT match; SNS UntagResource must retract the mapping) is observable. Failing check: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one.

RECURRENCE, not a new defect class: fixed issue 20261129T021845Z-resourcegroupstaggingapi-sns-getresources-never-discovers-an-sns-topic--r2.md carries this exact check id and replay key and claimed this was closed; the same check fails the same way on this replay, so that fix did not close it. Earlier fixed issues 20261127T235209Z-resourcegroupstaggingapi-sns-getresources-never-returns-an-sns-topic.md and 20261125T164803Z-resourcegroupstaggingapi-sns-getresources-never-discovers-an-sns-topic.md are the same SNS-side index gap. The failure here is NOT a refusal — the call succeeds with a wrong (empty) inventory — so it is filed as a live divergence rather than as a refusal reopen.

AWS:      Smithy (com.amazonaws.resourcegroupstaggingapi, 2017-01-26): GetResources input TagFilters -> TagFilterList (@length 0..50), ResourceTypeFilters, ResourceARNList (@length 1..100), PaginationToken (@length 0..2048); output ResourceTagMappingList + PaginationToken; paginated {inputToken/outputToken: PaginationToken, items: ResourceTagMappingList, pageSize: ResourcesPerPage}; modeled errors InternalServiceException (500), InvalidParameterException (400), PaginationTokenExpiredException (400), ThrottledException (400). None of those applies to a well-formed tag filter: the call is a 200. GetResources is the account-wide tag index, and per AWS's documented SNS tagging behavior (https://docs.aws.amazon.com/sns/latest/dg/sns-tags.html) a topic tagged through SNS is a tagged resource of the account. So, after the index converges, GetResources with TagFilters=[{Key: <key>, Values: [<value>]}] must return a ResourceTagMappingList containing one mapping whose ResourceARN is that topic's ARN (arn:aws:sns:<region>:<account>:<name>, minted by the emulator — never a literal from a recording) and whose Tags include that Key/Value; a filter naming the same Key with a value the topic was never tagged with must not return it; after SNS UntagResource removes the key, the topic must stop matching the original Key/Value filter. Matching is on the exact Key and exact membership of the value in TagFilters[].Values.
Emulator: CreateTopic(Name=<name>, Tags=[{Key,Value}]) succeeds and mints the ARN, but every GetResources page for the matching TagFilters is HTTP 200 with ResourceTagMappingList == [] (and no PaginationToken continuation that yields the topic). This is not slow convergence: the set stays empty for the entire poll. The replay reports, for resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one (verdict mismatch): `Error: Check timed out after 60.0s`, inside the first GetResources poll loop. The assertion that would have fired is "GetResources with TagFilters key=<key> value=<value> returned [], expected to include the topic <TopicArn>". The 60 s figure is the harness ceiling, not a requirement; the defect is the permanently empty inventory.
Why:      a client that uses the tagging API as its cross-service inventory — cost allocation, `aws resourcegroupstaggingapi get-resources --tag-filters`, tag-policy and compliance sweeps, IaC and cleanup tools that find their own resources by tag — sees zero SNS topics however they are tagged. Nothing errors, so the wrong answer is silently trusted: the tool either re-creates topics it believes absent (duplicates) or skips them at teardown (orphans). The negative-filter guarantee (an unrelated value must not match) is also unverifiable, so over-matching could not be detected either.
Fix:      the shared cross-service tag index behind resourcegroupstaggingapi GetResources, and the SNS tagging write path that must publish into it: SNS CreateTopic's Tags handling plus TagResource/UntagResource must register and retract the topic ARN with its tag map in the index GetResources reads, and GetResources' filter evaluation must match on exact Key with exact value membership in TagFilters[].Values.
Traces:   resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one.

## Evidence
Failing check (verdict mismatch) under the suite heading ### resourcegroupstaggingapi__sns:

  [mismatch] resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one
  Error: Check timed out after 60.0s

The replayed check body (abridged):
  topic_arn = sns.create_topic(Name=name, Tags=[{"Key": key, "Value": value}])["TopicArn"]
  matching  = _get_resources(rgta, key, value)          # paginate GetResources(TagFilters=[{Key: key, Values: [value]}]), poll 2 s up to 60 s
  assert topic_arn in matching, "... returned [...], expected to include the topic ..."
  mismatched = _get_resources(rgta, key, other_value, budget_s=10.0)
  assert topic_arn not in mismatched
  sns.untag_resource(ResourceArn=topic_arn, TagKeys=[key])
  removed = _get_resources(rgta, key, value, budget_s=60.0)
  assert topic_arn not in removed

Expected (AWS): CreateTopic returns arn:aws:sns:<region>:<account>:<name>; GetResources with TagFilters=[{Key: key, Values: [value]}] answers HTTP 200 with a ResourceTagMappingList containing exactly that ResourceARN, Tags including {Key: key, Value: value}; the same Key with a value never applied returns the topic nowhere; after SNS UntagResource(TagKeys=[key]) the original filter no longer returns it.

Actual (emulator): CreateTopic succeeds, then every GetResources page for the matching filter is HTTP 200 with ResourceTagMappingList == [] — no error code, no error message, just an empty and wrong inventory — so the poll never satisfies and the check is cut with 'Check timed out after 60.0s' having asserted nothing. The negative-filter and post-UntagResource retraction requirements are never reached.

## Steps to Reproduce
1. Build and boot the emulator from this checkout; point botocore at it with clients for 'sns' and 'resourcegroupstaggingapi'.
2. Pick a unique key, a unique value, and a unique topic name.
3. topic_arn = sns.create_topic(Name=name, Tags=[{"Key": key, "Value": value}])["TopicArn"] — note the minted ARN.
4. Poll, through the get_resources paginator, rgta.get_resources(TagFilters=[{"Key": key, "Values": [value]}]) and union every page's ResourceTagMappingList[].ResourceARN. Against AWS the set becomes {topic_arn}; against the emulator it stays empty indefinitely (HTTP 200, empty list, no error).
5. (Blocked by step 4, same index requirement) rgta.get_resources(TagFilters=[{"Key": key, "Values": [some_other_value]}]) must NOT contain topic_arn.
6. sns.untag_resource(ResourceArn=topic_arn, TagKeys=[key]) and re-poll the step-4 filter: topic_arn must no longer be returned.
7. Or replay the check id in trace_ids.
