Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation.estimate-template-cost-returns-url cloudformation.op-contract-estimateTemplateCost cloudformation.concurrent-resources-limit-exceeded
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation.estimate-template-cost-returns-url|_assert_estimate_url#5|AssertionError|assert (parts is not None and parts.scheme == "https" and labels[0] == "calculator"
Issue-Key: cloudformation.op-contract-estimateTemplateCost|_assert_estimate_url#4|AssertionError|assert (parts is not None and parts.scheme == "https" and labels[0] == "calculator"
Issue-Key: cloudformation.concurrent-resources-limit-exceeded|run#21|AssertionError|assert restored.get("StatusReason") == "Template complete", restored.get("StatusReason")
Issue-Commit: 55d07398abe58481f2ca297a72acc65ba284e769

# cloudformation: 2 net-new causes — EstimateTemplateCost returns a presigned emulator URL instead of a pricing-calculator estimate URL, and a COMPLETE generated template's StatusReason is "All resources complete"

> _Note: this issue was identified against the code base at commit `55d07398abe58481f2ca297a72acc65ba284e769`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
EstimateTemplateCost

## Description
2 net-new causes on the CloudFormation control surface.

Cause 1 of 2: EstimateTemplateCost's Url is not an estimate URL at all.
AWS: EstimateTemplateCost (Smithy: cloudformation EstimateTemplateCost, output member `Url`, documented as "An Amazon Web Services Simple Monthly Calculator URL with a query string that describes the resources required to run the template"; the operation models no errors) answers, for a valid template, a URL of the fixed form `https://calculator.<domain>/#/estimate?id=cloudformation/<40 lowercase hex>`: scheme https, the leading host label `calculator` followed by at least one more label, path exactly `/`, no query string, and the estimate carried in the fragment `#/estimate?id=cloudformation/<id>`. The id is minted fresh on every call, so two byte-identical calls return two different URLs. Fixed text: the `calculator` label, the `/` path, the `/estimate?id=cloudformation/` fragment prefix and the 40-char lowercase-hex id shape; variable parts: the domain and the id.
Emulator: the Url is an emulator-local presigned object URL — path `/estimate`, no fragment, and a SigV4 query string (`?id=cloudformation%2F<40 hex>&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=...&X-Amz-Date=...&X-Amz-Expires=604800&X-Amz-SignedHeaders=host&X-Amz-Signature=...`), with no `calculator` host label. The host and port themselves are environment values and are not the defect: the path, the absent fragment, the added query string and the missing `calculator` label are.
Why: a client that opens or parses the returned Url (the only output this operation has) cannot reach a cost estimate and cannot extract the estimate id from the documented fragment; code that splits on `#/estimate?id=` gets nothing.
Fix: the EstimateTemplateCost handler's Url construction (its response serializer / the state that mints the estimate id) — build the calculator URL form and keep minting a distinct id per call, instead of presigning a local path.
Traces: cloudformation.estimate-template-cost-returns-url, cloudformation.op-contract-estimateTemplateCost.

Cause 2 of 2: DescribeGeneratedTemplate's StatusReason for a finished generation is the wrong sentence.
AWS: recorded behavior only — once a generated template reaches Status COMPLETE, DescribeGeneratedTemplate (Smithy: cloudformation DescribeGeneratedTemplate, output `StatusReason` @length 1..256, documented only as "The reason for the current template generation status") reports StatusReason exactly `Template complete`. The sentence is fixed text with no variable part.
Emulator: the same read reports `All resources complete` for a COMPLETE generated template; the Status itself is correct.
Why: a client that branches on, logs or asserts the terminal reason of a template generation sees a sentence AWS never sends, so completion detection and golden comparisons on this field fail.
Fix: the generated-template state's status-reason text for the COMPLETE terminal state (the value DescribeGeneratedTemplate serializes). Distinct from the open issue 20261110T090000Z-cloudformation-generated-template-concurrency-limit-wording.md, which is about the ConcurrentResourcesLimitExceeded refusal message, not this success reason.
Traces: cloudformation.concurrent-resources-limit-exceeded (the check's final leg, after the concurrency burst, reads back the restored generated template).

## Evidence
Cause 1 — checks estimate-template-cost-returns-url and op-contract-estimateTemplateCost: `AssertionError: expected https://calculator.<domain>/#/estimate?id=cloudformation/<40 lowercase hex>, got 'https://<host>:<port>/estimate?id=cloudformation%2F<40 hex>&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=...&X-Amz-Expires=604800&X-Amz-Signature=...'`. Host, port, credential, date and signature are per-run values; the URL's shape is the requirement.
Cause 2 — check concurrent-resources-limit-exceeded: `AssertionError: All resources complete` on `assert restored.get("StatusReason") == "Template complete"` after DescribeGeneratedTemplate reported Status COMPLETE.

## Steps to Reproduce
Cause 1: call EstimateTemplateCost with a valid TemplateBody (e.g. one AWS::S3::Bucket) and inspect `Url`: its scheme/host-label/path/query/fragment, then call it twice with identical input and compare the two ids.
Cause 2: CreateGeneratedTemplate against an existing stack, poll DescribeGeneratedTemplate until Status is COMPLETE, and read StatusReason.
