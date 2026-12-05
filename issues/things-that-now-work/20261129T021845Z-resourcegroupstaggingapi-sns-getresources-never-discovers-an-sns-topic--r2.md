Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one
Issue-Key: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one|_get_resources#14|Timeout|time.sleep(poll_s)
Issue-Commit: 16a7e211f4a184a7d811268beb50606b84db20bf

# resourcegroupstaggingapi__sns: GetResources never discovers an SNS topic by a tag written through SNS (CreateTopic Tags), so the tag-filter poll never matches

> _Note: this issue was identified against the code base at commit `16a7e211f4a184a7d811268beb50606b84db20bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetResources

## Description
Cause 1 of 1: tags written on an SNS topic through SNS's own tagging surface (CreateTopic with Tags, and by extension TagResource/UntagResource) are never indexed into the Resource Groups Tagging API, so GetResources with a matching TagFilters entry returns an empty ResourceTagMappingList forever. Failing check: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one.

AWS: GetResources is the account-wide tag index. Smithy (resourcegroupstaggingapi 2017-01-26): GetResources input TagFilters -> TagFilterList (@length 0..50), output ResourceTagMappingList, paginated {inputToken/outputToken: PaginationToken, items: ResourceTagMappingList, pageSize: ResourcesPerPage}; modeled errors InternalServiceException(500), InvalidParameterException(400), PaginationTokenExpiredException(400), ThrottledException(400) — none of which applies here, the call succeeds 200 with an empty list. Per AWS's documented behavior (https://docs.aws.amazon.com/sns/latest/dg/sns-tags.html), an SNS topic tagged through SNS is a tagged resource of the account: GetResources with TagFilters=[{Key: <key>, Values: [<value>]}] must, after the tag index converges, return a ResourceTagMappingList containing one mapping whose ResourceARN is the topic's own ARN (arn:aws:sns:<region>:<account>:<name>) and whose Tags include that Key/Value pair. A filter naming the same Key with a value the topic was never tagged with must NOT return the topic, and after the key is removed (SNS UntagResource) the topic must stop matching the original Key/Value filter.

Emulator: CreateTopic(Name=<name>, Tags=[{Key,Value}]) succeeds and mints the topic ARN, but GetResources paginated over TagFilters=[{Key: <key>, Values: [<value>]}] yields an empty ResourceTagMappingList on every page, repeatedly, for the check's whole 60 s convergence budget — the check never gets past its first poll loop and is killed with "Check timed out after 60.0s". The topic is therefore invisible to the tagging index: not a late-convergence effect but a tag that is never written to the index at all. Because the first poll never satisfies, the two downstream requirements of the same index (a different-value filter must not match, and SNS UntagResource must retract the mapping) are also unobservable.

Why: a client that uses the tagging API as the cross-service inventory — cost allocation, tag-based discovery, `aws resourcegroupstaggingapi get-resources --tag-filters`, tag-policy/compliance sweeps, and any IaC or cleanup tool that finds its own resources by tag — sees zero SNS topics no matter how they are tagged. It concludes the topics do not exist and either re-creates them (duplicate resources) or skips them during teardown (orphaned resources); nothing errors, so the wrong answer is silently trusted.

Fix: the cross-service tag index that backs resourcegroupstaggingapi GetResources, and the SNS tagging write path that must publish into it. SNS's CreateTopic Tags handling (and TagResource/UntagResource) must register/retract the topic ARN plus its tag map in the shared tag index that GetResources reads, with matching restricted to an exact Key and exact value membership in TagFilters[].Values, so an unrelated value does not match and an untagged key stops matching.

Traces: resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one (behavioral check; timed out after 60.0 s inside the first GetResources poll loop). Note: this is the same class of index gap already filed for other services — 20261117T150031Z-ec2-resourcegroupstaggingapi-3-causes-getresources-never-discovers-ec2.md (EC2) and 20261127T123834Z-resourcegroupstaggingapi-scheduler-tagresources-reports-no-failure-for-a.md (EventBridge Scheduler) — but neither covers SNS; this issue is the SNS surface.

## Evidence
Expected (AWS): sns.create_topic(Name=<name>, Tags=[{"Key": <key>, "Value": <value>}]) -> TopicArn arn:aws:sns:<region>:<account>:<name>. Then resourcegroupstaggingapi.get_resources(TagFilters=[{"Key": <key>, "Values": [<value>]}]) -> HTTP 200 with ResourceTagMappingList containing exactly one entry, ResourceARN == that TopicArn, Tags including {Key: <key>, Value: <value>}. get_resources with TagFilters=[{"Key": <key>, "Values": [<other_value>]}] -> the topic ARN absent. After sns.untag_resource(ResourceArn=<TopicArn>, TagKeys=[<key>]) -> the topic ARN absent from the original filter's results.

Actual (emulator): create_topic succeeds and returns a TopicArn, but every GetResources page for the matching TagFilters is HTTP 200 with ResourceTagMappingList == [] (no PaginationToken continuation produces the topic either). The check polls GetResources every 2 s for the full 60 s budget and the result set stays empty, so the harness aborts: "Error: Check timed out after 60.0s". The assertion that would have fired is "GetResources with TagFilters key=<key> value=<value> returned [], expected to include the topic <TopicArn>". The emulator never refuses the call — no InvalidParameterException, no ThrottledException — it answers an empty, wrong inventory. The negative-filter and post-UntagResource retraction requirements are consequently never reached.

## Steps to Reproduce
1. Boot the emulator and point botocore at it with clients for 'sns' and 'resourcegroupstaggingapi'.
2. key = unique string; value = unique string; name = unique topic name.
3. topic_arn = sns.create_topic(Name=name, Tags=[{"Key": key, "Value": value}])["TopicArn"].
4. Poll, with the paginator, rgta.get_resources(TagFilters=[{"Key": key, "Values": [value]}]) and union every page's ResourceTagMappingList[].ResourceARN. Observe the set stays empty indefinitely; AWS returns {topic_arn}.
5. (Blocked by step 4, but part of the same index requirement) rgta.get_resources(TagFilters=[{"Key": key, "Values": [other_value]}]) must not contain topic_arn; then sns.untag_resource(ResourceArn=topic_arn, TagKeys=[key]) and re-poll the original filter — topic_arn must no longer be returned.
6. Replay check resourcegroupstaggingapi__sns.get-resources-tag-filter-matches-an-sns-topic-by-value-not-a-different-one to confirm the fix.
