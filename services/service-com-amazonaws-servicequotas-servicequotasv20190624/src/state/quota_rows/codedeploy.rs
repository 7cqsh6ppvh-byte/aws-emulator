// SPDX-License-Identifier: CC0-1.0

//! AWS CodeDeploy's published default-quota catalog.

use super::*;

/// One CodeDeploy quota description: the service states its limits as `Maximum number of
/// <what the quota counts>`, with no trailing full stop and no sentence about the account
/// around it.
///
/// SOURCE: the recorded default-quota listing of `codedeploy`, which carries exactly this
/// form on the rows this catalog can cite it for (the event-notification-trigger and the
/// ECS traffic-route listener rows), so every row of the service is described through this
/// one function rather than in a voice written per row.
fn maximum_number_of(counted: &str) -> String {
    format!("Maximum number of {counted}")
}

/// The same form for a limit CodeDeploy states as a SHARE of something rather than as a
/// count of it: the traffic a deployment may shift is published as a maximum percentage.
///
/// SOURCE: the recorded default-quota listing of `codedeploy`, which words the
/// traffic-shifting row this way; what a row counts is a published fact of it, so the
/// service's one count voice is not stretched over a percentage.
fn maximum_percentage_of(shared: &str) -> String {
    format!("Maximum percentage of {shared}")
}

/// One CodeDeploy quota of a SPAN: the minutes or hours something may take.
///
/// CodeDeploy publishes a span as a plain COUNT — the recorded listing reports `Unit` `None`
/// on the lifecycle-event start timeout, whose minutes are named by the quota's own text —
/// so the span's unit is named in the row's name and sentence and no row of the class states
/// a measured unit. One constructor fills the class so two spans cannot drift apart.
fn span(code: &str, quota_name: &str, value: f64, counted: &str) -> QuotaRow {
    quota(quota_name, value)
        .code(code)
        .describe(&maximum_number_of(counted))
}

/// AWS CodeDeploy's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `codedeploy` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code codedeploy` reports, which
/// is the "CodeDeploy quotas" page of the AWS CodeDeploy User Guide), and the recorded
/// default-quota listing of that code for which `QuotaCode` names which quota, for the
/// wording its rows carry ([`maximum_number_of`]) and for each row's unit and adjustability.
/// CodeDeploy counts its planes per ACCOUNT, per APPLICATION, per DEPLOYMENT GROUP and per
/// DEPLOYMENT, and publishes time limits beside those counts, so a row names the plane it is
/// counted on.
///
/// The recorded listing names the quota published under four codes this catalog had bound to
/// other planes: the account's GitHub connection tokens (`L-B0CB7B38`), the seconds a
/// lifecycle event has to complete in (`L-BB837EF6`, in SECONDS), the hours a blue/green
/// deployment waits before traffic shifts to the replacement instances (`L-B8C6A115`) and
/// the size of a tag KEY (`L-696A9A65`). Each is published under its own code with the
/// members that listing states for it, and each published member it does not state is the
/// code's own — a code's sourced adjustability holds whichever plane the row carries.
///
/// The code the GitHub-token plane vacated (`L-DC0E5D95`) carries the plane that binding
/// displaced, the deployments in progress to one instance; the lifecycle-event hooks of a
/// deployment, the deployment groups an on-premises instance may be in and the EC2 tag
/// filters of a deployment group the other three bindings displaced name no code any source
/// available here states, so they are published under no row rather than under another
/// quota's code.
pub(in crate::state) fn codedeploy_quotas() -> Vec<QuotaRow> {
    vec![
        // UNSOURCED BINDING: no source names the quota CodeDeploy publishes under
        // `L-0CB3C26F`, so the code goes on answering the row it has answered rather than
        // resolving to nothing.
        quota("Applications in an AWS account", 1000.0)
            .code("L-0CB3C26F")
            .fixed()
            .describe(&maximum_number_of("applications in an AWS account")),
        // The batch read of on-premises instances: the API action's own page size, which is
        // what a caller sizes a batch of instance ids against.
        quota(
            "Number of instances that can be passed to the BatchGetOnPremisesInstances API \
             action",
            100.0,
        )
        .code("L-31E782CD")
        .fixed()
        .describe(&maximum_number_of(
            "instances that can be passed to the BatchGetOnPremisesInstances API action",
        )),
        quota("Concurrent deployments in an AWS account", 1000.0)
            .code("L-3F19B6A5")
            .describe(&maximum_number_of("concurrent deployments in an AWS account")),
        quota(
            "Number of instances used by concurrent deployments that are in progress per \
             account",
            1000.0,
        )
        .code("L-464411D9")
        .describe(&maximum_number_of(
            "instances that can be used by concurrent deployments that are in progress and \
             associated with one account",
        )),
        // UNSOURCED BINDING: no source names the quota CodeDeploy publishes under
        // `L-5AD34096`, so the code carries the plane the sourced `L-69184564` binding
        // displaced — the tags an on-premises instance may hold — rather than resolving to
        // nothing. It is replaced the moment this code's own quota can be sourced.
        quota("Tags in an on-premises instance", 10.0)
            .code("L-5AD34096")
            .fixed()
            .describe(&maximum_number_of("tags in an on-premises instance")),
        // The traffic an AWS Lambda deployment may shift at once, which CodeDeploy
        // publishes as a PERCENTAGE of the function's traffic rather than as a count: the
        // whole of it cannot be shifted in one increment, so the limit is 99 percent.
        quota(
            "Traffic that can be shifted in one increment during an AWS Lambda deployment",
            99.0,
        )
        .code("L-5FB5F09F")
        .fixed()
        .describe(&maximum_percentage_of(
            "traffic that can be shifted in one increment during an AWS Lambda deployment",
        )),
        quota("On-premises instances registered in an AWS account", 1000.0)
            .code("L-604B54B8")
            .fixed()
            .describe(&maximum_number_of(
                "on-premises instances registered in an AWS account",
            )),
        // The blue/green termination wait: the minutes such a deployment may wait after a
        // successful deployment before the instances of the original deployment are
        // terminated. The recorded listing publishes it under this code.
        quota(
            "Minutes a blue/green deployment can wait after a successful deployment before \
             terminating instances from the original deployment",
            2800.0,
        )
        .code("L-69184564")
        .fixed()
        .describe(&maximum_number_of(
            "minutes a blue/green deployment can wait after a successful deployment before \
             terminating instances from the original deployment",
        )),
        // The size of a tag KEY, which the recorded listing publishes under THIS code and
        // counts in CHARACTERS the way the deployment-group name length below is counted, so
        // the row states no measured unit. Its own published figure is not among the data
        // available here, so it carries the limit this service publishes the CLASS at — the
        // sourced `Size of deployment group name` row's hundred characters — and it is
        // replaced the moment its own figure is sourced. The EC2 tag filters of a deployment
        // group this code had carried name no code any source available here states, so they
        // are published under no row (see the catalog header).
        quota("Size of tag key", 100.0)
            .code("L-696A9A65")
            .fixed()
            .describe(&maximum_number_of("characters in a tag key")),
        // The instances ONE deployment may take in, which CodeDeploy publishes per
        // deployment rather than per deployment group, and publishes as raisable. The
        // Auto-Scaling-groups plane a hand-keyed table had given this code is left with no
        // code of its own and is published under no row.
        quota("Instances count per deployment", 2000.0)
            .code("L-6BCCFC85")
            .describe(&maximum_number_of("instances in a single deployment")),
        quota("Amazon ECS services in a deployment group", 1.0)
            .code("L-6DACB4EE")
            .describe(&maximum_number_of(
                "Amazon ECS services in a deployment group",
            )),
        quota("Lambda functions in a deployment group", 1.0)
            .code("L-826E27D8")
            .fixed()
            .describe(&maximum_number_of(
                "AWS Lambda functions in a deployment group",
            )),
        span(
            "L-86A1A2E1",
            "Minutes a deployment lifecycle event can run",
            60.0,
            "minutes a deployment lifecycle event can run",
        )
        .fixed(),
        quota("Event notification triggers in a deployment group", 10.0)
            .code("L-877B748B")
            .describe(&maximum_number_of(
                "event notification triggers in a deployment group",
            )),
        // The lifecycle-event start timeout, published as a COUNT like every other span of
        // this service, with the two events the timeout is counted FROM in its sentence.
        quota(
            "Minutes until a deployment fails if a lifecycle event doesn't start",
            5.0,
        )
        .code("L-9231961D")
        .fixed()
        .describe(&maximum_number_of(
            "minutes until a deployment fails if a lifecycle event doesn't start after (1) a \
             deployment is triggered by using the console or the AWS CLI create-deployment \
             command, or (2) the previous lifecycle event is completed.",
        )),
        quota(
            "Target groups for a traffic route during an Amazon ECS deployment",
            2.0,
        )
        .code("L-9F835576")
        .describe(&maximum_number_of(
            "target groups for a traffic route during an Amazon ECS deployment",
        )),
        quota("Alarms in a deployment group", 10.0)
            .code("L-A58C473C")
            .fixed()
            .describe(&maximum_number_of("alarms in a deployment group")),
        // The per-deployment-group concurrency ceiling, whose published sentence states
        // what the limit is FOR beside the count itself.
        quota("Concurrent deployments per deployment group", 1.0)
            .code("L-A8B8B32B")
            .fixed()
            .describe(&maximum_number_of(
                "concurrent deployments to a deployment group. This limit prevents \
                 concurrent deployments of the same application to the same deployment \
                 group.",
            )),
        span(
            "L-AB125F0B",
            "Hours a deployment can run",
            8.0,
            "hours a deployment can run",
        ),
        // The account's GitHub connection tokens, which the recorded listing publishes under
        // THIS code, at its published default and under the name it states for the plane.
        quota("GitHub connection tokens per account", 25.0)
            .code("L-B0CB7B38")
            .fixed()
            .describe(&maximum_number_of(
                "GitHub connection tokens per account",
            )),
        span(
            "L-B2AEFF5A",
            "Hours original instances are kept after a blue/green deployment",
            48.0,
            "hours original instances are kept after a blue/green deployment",
        )
        .fixed(),
        // The wait between a revision's deployment and the traffic shift to the replacement
        // instances of an EC2/On-Premises blue/green deployment, which the recorded listing
        // publishes under THIS code in HOURS — a span published as a plain count, like every
        // other span of this service ([`span`]). The lifecycle-event hooks of a deployment
        // this code had carried name no code any source available here states, so they are
        // published under no row (see the catalog header).
        span(
            "L-B8C6A115",
            "Hours between the deployment of a revision and when traffic shifts to the \
             replacement instances during an EC2/On-Premises blue/green deployment",
            48.0,
            "hours between the deployment of a revision and when traffic shifts to the \
             replacement instances during an EC2/On-Premises blue/green deployment",
        )
        .fixed(),
        // The span a deployment lifecycle event has to complete in, which the recorded
        // listing publishes under THIS code and measures in SECONDS — the one span of this
        // service published with a measured unit rather than as a plain count. The
        // deployment groups an on-premises instance may be in, which this code had carried,
        // name no code any source available here states, so they are published under no row
        // (see the catalog header).
        quota(
            "Seconds until a deployment lifecycle event fails if not completed",
            3600.0,
        )
        .code("L-BB837EF6")
        .unit("Seconds")
        .fixed()
        .describe(&maximum_number_of(
            "seconds until a deployment lifecycle event fails if not completed",
        )),
        quota(
            "Number of listeners for a traffic route during an Amazon ECS deployment",
            1.0,
        )
        .code("L-C77AFF36")
        .fixed()
        .describe(&maximum_number_of(
            "listeners for a traffic route during an Amazon ECS deployment",
        )),
        quota("Size of deployment group name", 100.0)
            .code("L-D4ED2A8C")
            .fixed()
            .describe(&maximum_number_of(
                "characters in a deployment group name",
            )),
        quota("Deployment groups associated with a single application", 1000.0)
            .code("L-D9088B77")
            .describe(&maximum_number_of(
                "deployment groups associated with a single application",
            )),
        // UNSOURCED BINDING: no source names the quota CodeDeploy publishes under
        // `L-DC0E5D95` — the GitHub connection tokens it had carried are published under
        // `L-B0CB7B38` — so the code carries the plane that binding displaced, the
        // deployments in progress to a single instance, rather than resolving to nothing.
        quota("Deployments in progress to a single instance", 1.0)
            .code("L-DC0E5D95")
            .fixed()
            .describe(&maximum_number_of(
                "deployments in progress to a single instance",
            )),
        quota("Revisions kept for an application", 1000.0)
            .code("L-F0A94AA0")
            .fixed()
            .describe(&maximum_number_of("revisions kept for an application")),
    ]
}
