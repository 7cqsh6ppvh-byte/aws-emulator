Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/al4qqb9eufjozqgn8bbxxwg1p"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/c9bc987f789b67152bac0ed73"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/205c1d296b34c730312195472"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/cbjkljv39xm9pnuitpntsm4xd"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/8yfgv1as4flg600mdijhjyq69"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e8ab0281659702c4291f7165d"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/da2e1fa37be064f63dea22e4a"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/elhhqhejew66ubuqpf8ankj1n"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/bdf4f385a3aff3e7d12309332"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e7iqv7b0qx6hcpw912qqrmadf"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/edfeda960c9b956d95efaaab2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/jl8cyw64jfpl9cal11yzd2j7"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/8a6f8b92c4d167d7d5707fff0"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/9g7y84m2v4q22ws0op5jqspup"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/br8f3rbgtez3tn85jjem3nom"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/ffc5363a7df0224adf9e23e7c"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/4umpryrg5l61yhv1ixcdou0ma"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/f21ddb3230adc4f12f1ae9b17"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/91sn66egshnk7jeyn0k6p5z8q"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/cdd74164fa138834d7a3aefcf"]
Issue-Commit: 6023709c53023837027d933f256c97e8f94df97a

# controlcatalog ListControls mints synthetic control ARNs and drops Aliases for published Config controls

> _Note: this issue was identified against the code base at commit `6023709c53023837027d933f256c97e8f94df97a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
TEN causes. In each one ListControls omits the published ControlSummary and returns instead a locally minted substitute carrying a generated hex-style control ARN, an empty Aliases list, a different CreateTime and (in most cases) a rewritten Name/Description. Severity is correct in this bundle; the identity members are not. Controls are named by Implementation.Identifier below because that is the only member the substitute preserves.

AWS (applies to all ten causes): Smithy com.amazonaws.controlcatalog#ListControls (POST /list-controls) returns ControlSummary elements. ControlSummary.Arn is @required with pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$ and is the control's stable, published identity; Aliases is documented as "a list of alternative identifiers for the control. These are human-readable designators, such as SH.S3.1"; Name and Description are @required and are "the display name of the control" and "a description of the control, as it may appear in the console"; CreateTime is the control's release time. The concrete ARN, alias string, release time and console text AWS publishes per control are recorded behavior only - the fixture records them. The requirement is that each published control appears under its published Arn with its published Aliases, Name, Description and CreateTime.

Emulator (applies to all ten causes): HTTP 200, but the published element is reported `missing` and an `extra` element with a different, locally generated ARN suffix, `Aliases: []`, an unrelated CreateTime and older console wording appears. Hypothesis: the catalog rows are authored in the emulator and their ARNs are hashed/generated locally instead of being the published ones.

Why (applies to all ten causes): the ARN is the control's identity. A client that lists controls and then calls GetControl / Control Tower EnableControl with the returned Arn works against the emulator but not against AWS, and conversely an ARN captured from AWS resolves to nothing here. Empty Aliases breaks the common pattern of mapping a Security Hub / Config designator (CONFIG.ELASTICLOADBALANCING.DT.8, AWS-GR_*) onto a control. The rewritten Name/Description means console-facing text and any text matching a caller does on it is wrong, and the wrong CreateTime breaks "controls released after date X" reporting.

Fix (applies to all ten causes): the controlcatalog control-catalog seed data and the ListControls handler/serializer that pages over it (services/service-com-amazonaws-controlcatalog-controlcatalog) - the Arn, Aliases, Name, Description and CreateTime must be taken from the published catalog entry rather than generated.

Cause 1 of 10 - ALB_HTTP_TO_HTTPS_REDIRECTION_CHECK. Expected Arn .../control/al4qqb9eufjozqgn8bbxxwg1p, Aliases ['CONFIG.ELASTICLOADBALANCING.DT.8'], CreateTime 1559520000; emulator served Arn .../control/c9bc987f789b67152bac0ed73, Aliases [], CreateTime 1580342400 and a reworded Name/Description. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#8.

Cause 2 of 10 - ALB_WAF_ENABLED. Expected Arn .../control/cbjkljv39xm9pnuitpntsm4xd, Aliases ['CONFIG.ELASTICLOADBALANCING.DT.1'], Name 'Checks if AWS WAF is enabled on Application Load Balancers (ALBs)', CreateTime 1594166400; emulator served Arn .../control/205c1d296b34c730312195472, Aliases [], Name 'Checks if Web Application Firewall (WAF) is enabled on Application Load Balancers (ALBs)', CreateTime 1535155200. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#12.

Cause 3 of 10 - API_GW_CACHE_ENABLED_AND_ENCRYPTED. Expected Arn .../control/8yfgv1as4flg600mdijhjyq69, Aliases ['API_GW_CACHE_ENABLED_AND_ENCRYPTED'], CreateTime 1575936000; emulator served Arn .../control/e8ab0281659702c4291f7165d, Aliases [], CreateTime 1569369600. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#34.

Cause 4 of 10 - API_GW_SSL_ENABLED. Expected Arn .../control/elhhqhejew66ubuqpf8ankj1n, Aliases ['CONFIG.APIGATEWAY.DT.4'], CreateTime 1594771200; emulator served Arn .../control/da2e1fa37be064f63dea22e4a, Aliases [], CreateTime 1700524800. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#37.

Cause 5 of 10 - CLOUDFRONT_ACCESSLOGS_ENABLED. Expected Arn .../control/e7iqv7b0qx6hcpw912qqrmadf, Aliases ['CONFIG.CLOUDFRONT.DT.13'], Name 'Checks if Amazon CloudFront distributions are configured to deliver access logs to an Amazon S3 bucket using standard logging (legacy)', CreateTime 1592179200; emulator served Arn .../control/bdf4f385a3aff3e7d12309332, Aliases [], the superseded S3-server-access-log wording and CreateTime 1584316800. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#129.

Cause 6 of 10 - CLOUDFRONT_DEFAULT_ROOT_OBJECT_CONFIGURED. Expected Arn .../control/jl8cyw64jfpl9cal11yzd2j7, Aliases ['CONFIG.CLOUDFRONT.DT.2'], CreateTime 1594166400; emulator served Arn .../control/edfeda960c9b956d95efaaab2, Aliases [], CreateTime 1532649600. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#132.

Cause 7 of 10 - CLOUDFRONT_VIEWER_POLICY_HTTPS. Expected Arn .../control/9g7y84m2v4q22ws0op5jqspup, Aliases ['CONFIG.CLOUDFRONT.DT.10'], CreateTime 1563408000; emulator served Arn .../control/8a6f8b92c4d167d7d5707fff0, Aliases [], CreateTime 1700438400 and a Description that spells the cache-behavior fields differently. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#143.

Cause 8 of 10 - CW_LOGGROUP_RETENTION_PERIOD_CHECK. Expected Arn .../control/br8f3rbgtez3tn85jjem3nom, Aliases ['CONFIG.LOGS.DT.2'], Name 'Checks if an Amazon CloudWatch LogGroup retention period is set to greater than 365 days or else a specified retention period', CreateTime 1594166400; emulator served Arn .../control/ffc5363a7df0224adf9e23e7c, Aliases [], the older 'set to specific number of days' wording and CreateTime 1579910400. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#192.

Cause 9 of 10 - EC2_INSTANCE_MANAGED_BY_SSM. Expected Arn .../control/4umpryrg5l61yhv1ixcdou0ma, Aliases ['CONFIG.EC2.DT.25'], CreateTime 1534809600; emulator served Arn .../control/f21ddb3230adc4f12f1ae9b17, Aliases [], CreateTime 1546128000 and reworded text. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#248.

Cause 10 of 10 - EIP_ATTACHED. Expected Arn .../control/91sn66egshnk7jeyn0k6p5z8q, Aliases ['CONFIG.EC2.DT.18'], CreateTime 1451606400; emulator served Arn .../control/cdd74164fa138834d7a3aefcf, Aliases [], CreateTime 1613606400. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#320.

No open issue covers ListControls; the existing controlcatalog issues cover ListCommonControls, ListControlMappings, GetControl, ListDomains and ListObjectives.

## Evidence
All ten steps are verdict mismatch on fixture controlcatalog-catalog-list-controls-aws-config-configrule, expected status 200 / actual status 200, each reporting one `missing` published ControlSummary and one `extra` locally minted ControlSummary with the same Implementation.Identifier.

Representative (task#8):
Expected $.Controls[Arn="arn:aws:controlcatalog:::control/al4qqb9eufjozqgn8bbxxwg1p"] = {'Aliases': ['CONFIG.ELASTICLOADBALANCING.DT.8'], 'Behavior': 'DETECTIVE', 'CreateTime': 1559520000.0, 'GovernedProviders': ['AWS'], 'GovernedResources': ['AWS::ElasticLoadBalancingV2::LoadBalancer'], 'Implementation': {'Identifier': 'ALB_HTTP_TO_HTTPS_REDIRECTION_CHECK', 'Type': 'AWS::Config::ConfigRule'}, 'ParameterRequirementSummary': 'NONE', 'Severity': 'MEDIUM'} - reported missing.
Actual extra $.Controls[Arn="arn:aws:controlcatalog:::control/c9bc987f789b67152bac0ed73"] = same Implementation.Identifier, 'Aliases': [], 'CreateTime': 1580342400, Description reworded ('an Application Load Balancer' vs 'Application Load Balancer').

Every other cause in the bundle has the identical shape: published ARN absent, generated 25-hex-character ARN present, Aliases emptied, CreateTime unrelated to the published release date.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule.
3. Inspect steps task#8, task#12, task#34, task#37, task#129, task#132, task#143, task#192, task#248 and task#320. In each, locate the returned ControlSummary with the Implementation.Identifier named in the cause and compare its Arn, Aliases, Name, Description and CreateTime with the recorded response.
