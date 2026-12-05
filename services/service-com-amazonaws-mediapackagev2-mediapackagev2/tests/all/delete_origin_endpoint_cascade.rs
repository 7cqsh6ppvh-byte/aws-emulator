// SPDX-License-Identifier: CC0-1.0

//! What the origin-endpoint delete removes, and which levels of this hierarchy refuse a
//! delete while children remain — driven over HTTP through the same router the emulator
//! boots.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded
//! request:
//!
//! 1. The origin-endpoint delete is UNCONDITIONAL and idempotent: whatever the endpoint
//!    holds when the call arrives — no harvest job, one, several, a job the caller named,
//!    one the service named, a cancelled job, a job whose scheduled window has already
//!    opened, an attached endpoint policy — it answers its modelled 200 with an empty
//!    structure, and a repeat answers 200 too. It has no children-attached refusal to make:
//!    the model declares `AccessDeniedException`, `InternalServerException`,
//!    `ThrottlingException`
//!    and `ValidationException` for it and NO `ConflictException`
//!    (`smithy_query(query="operation", operation="DeleteOriginEndpoint")`), while the two
//!    deletes above it — `DeleteChannel` and `DeleteChannelGroup` — do declare it, which is
//!    the 409 they answer while children remain.
//! 2. What the delete removes is exactly the endpoint and the records persisted ON it: its
//!    policy and its harvest jobs. Afterwards the endpoint, its policy and each of its jobs
//!    answer 404 naming `ORIGIN_ENDPOINT` — the level of the address that is missing — the
//!    group's own harvest-job list reports none of them, and an endpoint created again
//!    under the same name starts with no policy and no harvest job. Everything beside it is
//!    untouched: the channel, the group, and a sibling endpoint with its own jobs.
//! 3. The children-attached 409 is the rule of the two levels that model it: while the
//!    endpoint is stored, `DeleteChannel` and `DeleteChannelGroup` are refused 409 /
//!    `RESOURCE_IN_USE` and leave their resource stored; once the endpoint delete has run,
//!    both succeed.
//! 4. Because it DESTROYS harvest jobs, the delete first carries out what the clock had
//!    already made due for each of them: a job whose scheduled window has ended owes its
//!    manifests to the S3 destination its submission named, and that export is owed from the
//!    instant the window ended whether or not anybody looked at the job. So what a
//!    destination holds is decided by the clock alone, never by whether some caller reported
//!    the job before the delete. The last section of this file states that rule and the
//!    inputs it is driven over.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_mediapackagev2_mediapackagev2::state;
use smithy_server_runtime::MultiServiceRouter;

// The crate's shared test harness: the control-plane client, its error-envelope reader and
// the smallest acceptable `CreateOriginEndpoint` body (`channel_lifecycle`); the
// `CreateHarvestJob` body with its schedule clock and the endpoint-policy document
// (`rejection_rule_and_negative_paths`); the tagging client, which is how a harvest job is
// addressed by the ARN the service minted for it (`resource_tags`).
use crate::channel_lifecycle::{error_type, minimal_endpoint, Emulator};
use crate::rejection_rule_and_negative_paths::{
    epoch_seconds_from_now, grant_policy, harvest_body,
};

/// The one manifest [`minimal_endpoint`] publishes, and therefore the only one a harvest
/// job on one of this suite's endpoints may harvest.
const MANIFEST: &str = "index";

/// The `ResourceTypeNotFound` value a 404 carries when the ORIGIN ENDPOINT of the address
/// is what is missing (model shape `ResourceTypeNotFound`).
const ORIGIN_ENDPOINT_MISSING: &str = "ORIGIN_ENDPOINT";

/// The names of the hierarchy a case builds, all matching the model's `ResourceName`
/// pattern `^[a-zA-Z0-9_-]+$`.
fn names(suffix: &str) -> (String, String, String) {
    (
        format!("doe-group-{suffix}"),
        format!("doe-channel-{suffix}"),
        format!("doe-endpoint-{suffix}"),
    )
}

/// The origin endpoint's own path — what `DeleteOriginEndpoint` and `GetOriginEndpoint`
/// bind, and the prefix of its policy and harvest-job collections.
fn endpoint_path(group: &str, channel: &str, endpoint: &str) -> String {
    format!("/channelGroup/{group}/channel/{channel}/originEndpoint/{endpoint}")
}

/// A harvest job stored on an endpoint: the name it is addressed by under its endpoint, and
/// the ARN the service minted for it (what the tagging operations take).
struct Job {
    name: String,
    arn: String,
}

/// One level of the hierarchy, as this suite addresses it.
struct Hierarchy {
    group: String,
    channel: String,
    endpoint: String,
}

impl Hierarchy {
    /// Build channel group -> channel -> origin endpoint under `suffix`.
    async fn create(emulator: &Emulator, case: &str, suffix: &str) -> Self {
        let (group, channel, endpoint) = names(suffix);
        let (status, body) = emulator.create_group(&group, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateChannelGroup expected 200, got {status} {body}"
        );
        let (status, body) = emulator.create_channel(&group, &channel, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateChannel expected 200, got {status} {body}"
        );
        let hierarchy = Self {
            group,
            channel,
            endpoint,
        };
        hierarchy.create_endpoint(emulator, case, None).await;
        hierarchy
    }

    /// `CreateOriginEndpoint` on this hierarchy's endpoint, or on `named` when a case needs
    /// a SIBLING endpoint under the same channel.
    async fn create_endpoint(&self, emulator: &Emulator, case: &str, named: Option<&str>) {
        let endpoint = named.unwrap_or(&self.endpoint);
        let (status, body) = emulator
            .create_endpoint(&self.group, &self.channel, endpoint, minimal_endpoint("TS"))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateOriginEndpoint expected 200, got {status} {body}"
        );
    }

    /// The path of `endpoint` under this hierarchy's channel.
    fn path(&self, endpoint: &str) -> String {
        endpoint_path(&self.group, &self.channel, endpoint)
    }

    /// `CreateHarvestJob` on `endpoint`, harvesting the one manifest it publishes.
    ///
    /// `name` is `None` for a job the SERVICE names, which the model allows
    /// (`CreateHarvestJobRequest$HarvestJobName` is optional). `window_already_open` picks a
    /// schedule whose start is in the past rather than a minute ahead, so a row can hold a
    /// job the clock has already taken out of `QUEUED`.
    async fn create_job(
        &self,
        emulator: &Emulator,
        case: &str,
        endpoint: &str,
        name: Option<&str>,
        window_already_open: bool,
    ) -> Job {
        let start = epoch_seconds_from_now(if window_already_open { -600.0 } else { 60.0 });
        let mut request = harvest_body(start, start + 3600.0, &[MANIFEST]);
        if let Some(name) = name {
            request["HarvestJobName"] = json!(name);
        }
        let (status, created) = emulator
            .call(
                "POST",
                &format!("{}/harvestJob", self.path(endpoint)),
                Some(request),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateHarvestJob expected 200, got {status} {created}"
        );
        let name = created["HarvestJobName"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: a create must report HarvestJobName: {created}")
            })
            .to_string();
        let arn = created["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a create must report Arn: {created}"))
            .to_string();
        Job { name, arn }
    }

    /// `PutOriginEndpointPolicy` on `endpoint`.
    async fn attach_policy(&self, emulator: &Emulator, case: &str, endpoint: &str) {
        let (status, body) = emulator
            .call(
                "POST",
                &format!("{}/policy", self.path(endpoint)),
                Some(json!({"Policy": grant_policy("mediapackagev2:GetObject")})),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutOriginEndpointPolicy expected 200, got {status} {body}"
        );
    }

    /// `GetOriginEndpointPolicy` on `endpoint`.
    async fn read_policy(&self, emulator: &Emulator, endpoint: &str) -> (u16, Value) {
        emulator
            .call("GET", &format!("{}/policy", self.path(endpoint)), None)
            .await
    }

    /// `DeleteOriginEndpoint` on `endpoint`.
    async fn delete_endpoint(&self, emulator: &Emulator, endpoint: &str) -> (u16, Value) {
        emulator.call("DELETE", &self.path(endpoint), None).await
    }

    /// `GetHarvestJob` on a job of `endpoint`.
    async fn read_job(&self, emulator: &Emulator, endpoint: &str, job: &str) -> (u16, Value) {
        emulator
            .call("GET", &format!("{}/harvestJob/{job}", self.path(endpoint)), None)
            .await
    }

    /// `ListHarvestJobs` over the whole channel group — the group-scoped collection the
    /// model binds (`GET /channelGroup/{ChannelGroupName}/harvestJob`), read at the biggest
    /// page the model allows so one page holds everything a case created.
    async fn list_jobs(&self, emulator: &Emulator, query: &str) -> (u16, Value) {
        emulator
            .call(
                "GET",
                &format!(
                    "/channelGroup/{}/harvestJob?maxResults=100{query}",
                    self.group
                ),
                None,
            )
            .await
    }
}

/// The `HarvestJobName`s a `ListHarvestJobs` page reports, in the order it reported them.
fn listed_job_names(case: &str, body: &Value) -> Vec<String> {
    body.get("Items")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: a list reports Items, got {body}"))
        .iter()
        .map(|item| {
            item.get("HarvestJobName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every listed job names itself, got {item}")
                })
                .to_string()
        })
        .collect()
}

/// One row of the delete table: what the endpoint holds when the delete arrives.
struct Case {
    label: &'static str,
    /// How many harvest jobs the endpoint holds.
    jobs: usize,
    /// Whether the caller names the jobs, or the service does.
    caller_named: bool,
    /// Whether the first job is cancelled before the delete, so the row carries a job in a
    /// TERMINAL status (`CANCELLED`) beside the live ones.
    cancel_first: bool,
    /// Whether the jobs are scheduled for a window that is already open, so the row carries
    /// a job the clock has taken past `QUEUED` rather than one still waiting.
    window_already_open: bool,
    /// Whether an endpoint policy is attached — the sub-resource persisted on the endpoint
    /// beside its harvest jobs.
    policy: bool,
}

/// The table: rows differ in how many harvest jobs the endpoint holds, who named them, what
/// status they are in, whether their scheduled window has opened, and whether the endpoint
/// also carries a policy. Rule 1 holds for every one of them.
const CASES: &[Case] = &[
    Case {
        label: "an endpoint holding nothing",
        jobs: 0,
        caller_named: true,
        cancel_first: false,
        window_already_open: false,
        policy: false,
    },
    Case {
        label: "an endpoint holding only a policy",
        jobs: 0,
        caller_named: true,
        cancel_first: false,
        window_already_open: false,
        policy: true,
    },
    Case {
        label: "one caller-named queued harvest job",
        jobs: 1,
        caller_named: true,
        cancel_first: false,
        window_already_open: false,
        policy: false,
    },
    Case {
        label: "one service-named harvest job",
        jobs: 1,
        caller_named: false,
        cancel_first: false,
        window_already_open: false,
        policy: false,
    },
    Case {
        label: "one harvest job whose scheduled window is already open",
        jobs: 1,
        caller_named: true,
        cancel_first: false,
        window_already_open: true,
        policy: false,
    },
    Case {
        label: "three harvest jobs, one of them cancelled",
        jobs: 3,
        caller_named: true,
        cancel_first: true,
        window_already_open: false,
        policy: false,
    },
    Case {
        label: "two harvest jobs and a policy",
        jobs: 2,
        caller_named: true,
        cancel_first: false,
        window_already_open: false,
        policy: true,
    },
    Case {
        label: "five harvest jobs the service named, and a policy",
        jobs: 5,
        caller_named: false,
        cancel_first: false,
        window_already_open: false,
        policy: true,
    },
];

/// RULE 1 and RULE 2 — the delete answers 200 whatever the endpoint holds, and takes the
/// endpoint and the records persisted on it with it.
#[tokio::test]
async fn the_endpoint_delete_answers_two_hundred_whatever_the_endpoint_holds() {
    let emulator = Emulator::new();
    for (index, case) in CASES.iter().enumerate() {
        let label = case.label;
        let hierarchy = Hierarchy::create(&emulator, label, &index.to_string()).await;
        let endpoint = hierarchy.endpoint.clone();

        let mut jobs = Vec::new();
        for job in 0..case.jobs {
            let chosen = format!("doe-job-{index}-{job}");
            let name = case.caller_named.then_some(chosen.as_str());
            jobs.push(
                hierarchy
                    .create_job(&emulator, label, &endpoint, name, case.window_already_open)
                    .await,
            );
        }
        if case.cancel_first {
            let job = &jobs[0].name;
            let (status, body) = emulator
                .call(
                    "PUT",
                    &format!("{}/harvestJob/{job}", hierarchy.path(&endpoint)),
                    None,
                )
                .await;
            assert_eq!(
                status, 200,
                "case {label:?}: CancelHarvestJob expected 200, got {status} {body}"
            );
            let (_, read) = hierarchy.read_job(&emulator, &endpoint, job).await;
            assert_eq!(
                read["Status"].as_str(),
                Some("CANCELLED"),
                "case {label:?}: the cancelled job must report CANCELLED, got {read}"
            );
        }
        if case.policy {
            hierarchy.attach_policy(&emulator, label, &endpoint).await;
            let (status, body) = hierarchy.read_policy(&emulator, &endpoint).await;
            assert_eq!(
                status, 200,
                "case {label:?}: the attached policy must be readable before the delete, got \
                 {status} {body}"
            );
        }

        // The group's harvest-job list holds exactly what this row created, so the "none
        // left" assertion below is measured against a known starting set.
        let (status, listed) = hierarchy.list_jobs(&emulator, "").await;
        assert_eq!(
            status, 200,
            "case {label:?}: ListHarvestJobs expected 200, got {status} {listed}"
        );
        assert_eq!(
            listed_job_names(label, &listed).len(),
            case.jobs,
            "case {label:?}: the group must list the {} jobs the row created, got {listed}",
            case.jobs
        );

        // RULE 1 — the delete is answered, not refused, and answers with an empty structure.
        let (status, body) = hierarchy.delete_endpoint(&emulator, &endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: DeleteOriginEndpoint expected its modelled 200, got {status} {body}"
        );
        assert_eq!(
            body,
            json!({}),
            "case {label:?}: DeleteOriginEndpointResponse carries no member, so the answer is an \
             empty structure, got {body}"
        );
        // `@idempotent`: the endpoint is gone, so the same call again is already that state.
        let (status, body) = hierarchy.delete_endpoint(&emulator, &endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: a repeated DeleteOriginEndpoint expected 200, got {status} {body}"
        );

        // RULE 2 — the endpoint, its policy and its harvest jobs are gone, and the 404 names
        // the ORIGIN ENDPOINT as the level of the address that is missing.
        let (status, body) = emulator
            .get_endpoint(&hierarchy.group, &hierarchy.channel, &endpoint)
            .await;
        assert_eq!(
            status, 404,
            "case {label:?}: GetOriginEndpoint expected 404 after the delete, got {status} {body}"
        );
        assert_eq!(
            error_type(&body),
            "ResourceNotFoundException",
            "case {label:?}: expected a ResourceNotFoundException envelope, got {body}"
        );
        assert_eq!(
            body["ResourceTypeNotFound"].as_str(),
            Some(ORIGIN_ENDPOINT_MISSING),
            "case {label:?}: expected ResourceTypeNotFound {ORIGIN_ENDPOINT_MISSING}, got {body}"
        );

        let (status, body) = hierarchy.read_policy(&emulator, &endpoint).await;
        assert_eq!(
            status, 404,
            "case {label:?}: GetOriginEndpointPolicy expected 404 after the delete, got {status} \
             {body}"
        );
        assert_eq!(
            body["ResourceTypeNotFound"].as_str(),
            Some(ORIGIN_ENDPOINT_MISSING),
            "case {label:?}: the policy's 404 must name the missing endpoint, got {body}"
        );

        for job in &jobs {
            let (status, body) = hierarchy.read_job(&emulator, &endpoint, &job.name).await;
            assert_eq!(
                status, 404,
                "case {label:?}: GetHarvestJob on {:?} expected 404 after the delete, got {status} \
                 {body}",
                job.name
            );
            assert_eq!(
                body["ResourceTypeNotFound"].as_str(),
                Some(ORIGIN_ENDPOINT_MISSING),
                "case {label:?}: the job's 404 must name the missing endpoint, got {body}"
            );
            // The job is no longer addressable by the ARN the service minted for it either.
            let (status, body) = emulator.list_tags(&job.arn).await;
            assert_eq!(
                status, 404,
                "case {label:?}: ListTagsForResource on {:?} expected 404 after the delete, got \
                 {status} {body}",
                job.arn
            );
            assert_eq!(
                error_type(&body),
                "NotFoundException",
                "case {label:?}: expected the tagging front end's not-found class, got {body}"
            );
        }

        let (status, listed) = hierarchy.list_jobs(&emulator, "").await;
        assert_eq!(
            status, 200,
            "case {label:?}: ListHarvestJobs expected 200 after the delete, got {status} {listed}"
        );
        assert_eq!(
            listed_job_names(label, &listed),
            Vec::<String>::new(),
            "case {label:?}: the group must list no job of the deleted endpoint, got {listed}"
        );

        // Everything beside the endpoint is untouched.
        let (status, body) = emulator.get_channel(&hierarchy.group, &hierarchy.channel).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the channel must survive the endpoint's delete, got {status} {body}"
        );
        let (status, body) = emulator.get_group(&hierarchy.group).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the group must survive the endpoint's delete, got {status} {body}"
        );

        // Nothing of the deleted endpoint lingers for the next endpoint of that name: it
        // starts with no policy — a 404 that names no resource type, the one absence no
        // value names — and with no harvest job.
        hierarchy.create_endpoint(&emulator, label, None).await;
        let (status, body) = hierarchy.read_policy(&emulator, &endpoint).await;
        assert_eq!(
            status, 404,
            "case {label:?}: the re-created endpoint must carry no policy, got {status} {body}"
        );
        assert_eq!(
            body["ResourceTypeNotFound"].as_str(),
            None,
            "case {label:?}: the endpoint is present, so only the policy is missing, got {body}"
        );
        let (status, listed) = hierarchy
            .list_jobs(&emulator, &format!("&originEndpointName={endpoint}"))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: ListHarvestJobs expected 200 for the re-created endpoint, got \
             {status} {listed}"
        );
        assert_eq!(
            listed_job_names(label, &listed),
            Vec::<String>::new(),
            "case {label:?}: the re-created endpoint must hold no harvest job, got {listed}"
        );
    }
}

/// RULE 2 — the delete removes exactly the endpoint it names: a SIBLING endpoint under the
/// same channel keeps its harvest jobs and its policy, which is what makes the removal a
/// containment rule rather than a sweep of the channel.
#[tokio::test]
async fn a_sibling_endpoint_keeps_its_harvest_jobs_and_policy() {
    let emulator = Emulator::new();
    let case = "a sibling endpoint";
    let hierarchy = Hierarchy::create(&emulator, case, "siblings").await;
    let doomed = hierarchy.endpoint.clone();
    let kept = format!("{doomed}-kept");
    hierarchy
        .create_endpoint(&emulator, case, Some(&kept))
        .await;

    let doomed_job = hierarchy
        .create_job(&emulator, case, &doomed, Some("doomed-job"), false)
        .await;
    let kept_job = hierarchy
        .create_job(&emulator, case, &kept, Some("kept-job"), false)
        .await;
    hierarchy.attach_policy(&emulator, case, &kept).await;

    let (status, body) = hierarchy.delete_endpoint(&emulator, &doomed).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteOriginEndpoint expected 200, got {status} {body}"
    );

    // The deleted endpoint's job is gone; the sibling's reads back unchanged.
    let (status, body) = hierarchy
        .read_job(&emulator, &doomed, &doomed_job.name)
        .await;
    assert_eq!(
        status, 404,
        "case {case:?}: the deleted endpoint's job expected 404, got {status} {body}"
    );
    let (status, body) = hierarchy.read_job(&emulator, &kept, &kept_job.name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the sibling's job must survive, got {status} {body}"
    );
    assert_eq!(
        body["Arn"].as_str(),
        Some(kept_job.arn.as_str()),
        "case {case:?}: the surviving job must keep the ARN its create minted, got {body}"
    );
    assert_eq!(
        body["OriginEndpointName"].as_str(),
        Some(kept.as_str()),
        "case {case:?}: the surviving job must still name its endpoint, got {body}"
    );
    let (status, body) = hierarchy.read_policy(&emulator, &kept).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the sibling's policy must survive, got {status} {body}"
    );

    // The group's list is the other reader of the same store, and it agrees.
    let (status, listed) = hierarchy.list_jobs(&emulator, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListHarvestJobs expected 200, got {status} {listed}"
    );
    assert_eq!(
        listed_job_names(case, &listed),
        vec![kept_job.name.clone()],
        "case {case:?}: the group must list exactly the surviving job, got {listed}"
    );
}

/// One row of the refusal table: a delete, and whether the level it addresses refuses while
/// the level below it is stored.
struct DeleteLevel {
    label: &'static str,
    /// The child kind the refusal has to name, for the levels that refuse.
    children: Option<&'static str>,
}

/// The three deletes of this hierarchy, outermost first. `DeleteChannelGroup` and
/// `DeleteChannel` declare `ConflictException` and refuse while children remain;
/// `DeleteOriginEndpoint` declares none and never refuses
/// (`smithy_query(query="operation", operation="DeleteChannelGroup,DeleteChannel,\
/// DeleteOriginEndpoint")`).
const DELETE_LEVELS: &[DeleteLevel] = &[
    DeleteLevel {
        label: "DeleteChannelGroup",
        children: Some("channels"),
    },
    DeleteLevel {
        label: "DeleteChannel",
        children: Some("origin endpoints"),
    },
    DeleteLevel {
        label: "DeleteOriginEndpoint",
        children: None,
    },
];

/// RULE 3 — the children-attached 409 is the rule of the levels that model it, and the
/// endpoint delete is the level that answers instead of refusing.
#[tokio::test]
async fn only_the_levels_that_model_a_conflict_refuse_a_delete_with_children() {
    let emulator = Emulator::new();
    let case = "a full hierarchy with a harvest job";
    let hierarchy = Hierarchy::create(&emulator, case, "levels").await;
    let endpoint = hierarchy.endpoint.clone();
    let job = hierarchy
        .create_job(&emulator, case, &endpoint, Some("levels-job"), false)
        .await;

    for level in DELETE_LEVELS {
        let label = level.label;
        let (status, body) = match label {
            "DeleteChannelGroup" => emulator.delete_group(&hierarchy.group).await,
            "DeleteChannel" => {
                emulator
                    .delete_channel(&hierarchy.group, &hierarchy.channel)
                    .await
            }
            _ => hierarchy.delete_endpoint(&emulator, &endpoint).await,
        };
        match level.children {
            Some(children) => {
                assert_eq!(
                    status, 409,
                    "case {label:?}: a delete with {children} attached expected 409, got {status} \
                     {body}"
                );
                assert_eq!(
                    error_type(&body),
                    "ConflictException",
                    "case {label:?}: expected a ConflictException envelope, got {body}"
                );
                assert_eq!(
                    body["ConflictExceptionType"].as_str(),
                    Some("RESOURCE_IN_USE"),
                    "case {label:?}: expected ConflictExceptionType RESOURCE_IN_USE, got {body}"
                );
                assert!(
                    body["Message"].as_str().unwrap_or_default().contains(children),
                    "case {label:?}: the refusal must name the {children} that have to go first, \
                     got {body}"
                );
            }
            None => assert_eq!(
                status, 200,
                "case {label:?}: the endpoint delete models no conflict, so it expected 200, got \
                 {status} {body}"
            ),
        }
    }

    // The two refusals stored nothing: the resources they named are still there, and the
    // harvest job is gone with the endpoint that held it.
    let (status, body) = emulator.get_channel(&hierarchy.group, &hierarchy.channel).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a refused DeleteChannel must leave the channel stored, got {status} {body}"
    );
    let (status, body) = hierarchy.read_job(&emulator, &endpoint, &job.name).await;
    assert_eq!(
        status, 404,
        "case {case:?}: the deleted endpoint's job expected 404, got {status} {body}"
    );

    // With the endpoint gone, each level above it deletes in turn — the same two calls that
    // were refused while a child was left.
    let (status, body) = emulator
        .delete_channel(&hierarchy.group, &hierarchy.channel)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteChannel expected 200 once no endpoint is left, got {status} {body}"
    );
    let (status, body) = emulator.delete_group(&hierarchy.group).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteChannelGroup expected 200 once no channel is left, got {status} \
         {body}"
    );
    let (status, body) = emulator.get_group(&hierarchy.group).await;
    assert_eq!(
        status, 404,
        "case {case:?}: the deleted group expected 404, got {status} {body}"
    );
}

// ---------------------------------------------------------------------------------------
// RULE 4 — what a delete that DESTROYS harvest jobs owes their destinations.
//
// A harvest job exports the manifests it names to the S3 destination its submission carried
// (`CreateHarvestJob` "Creates a new harvest job to export content from a MediaPackage v2
// channel to an S3 bucket"; `S3DestinationConfig$BucketName` is "The name of an S3 bucket
// within which harvested content will be exported" and its `DestinationPath` "The path
// within the specified S3 bucket where the harvested content will be placed" —
// `smithy_query(query="shape",shape="com.amazonaws.mediapackagev2#S3DestinationConfig")`),
// and that export is owed from the instant the window the job was scheduled for ends. What a
// destination holds is therefore decided by the CLOCK alone: every operation that reaches a
// harvest job carries out what was already owed when it arrived, whether it reports the job
// or destroys it, so no destination's contents depend on whether some caller looked first.
// `DeleteOriginEndpoint` is the only operation that destroys harvest jobs — the deletes above
// it refuse while a child is left (RULE 3) — so it is the one path on which an owed export
// could be dropped. It still answers its modelled 200 and still takes the jobs with it.
//
// The rows below differ along what the rule generalises over: the harvested family (HLS,
// low-latency HLS, DASH, several at once), how many jobs one endpoint holds, how many names
// one job harvests, the form of the destination path (nested, bare, trailing separator,
// absolute-looking), which bucket it is in, and whether the scheduled window has CLOSED (the
// export is owed) or is still OPEN (it is not). The second test is the SCOPE of that pass: a
// delete settles the jobs of the endpoint it addressed, and a sibling endpoint's owed export
// is left owed rather than lost.
//
// This section drives its own router, because an export is carried out through Amazon S3's
// own front door: the two services are registered on ONE shared engine, the way the
// assembled emulator runs them, so each destination bucket is created with a real
// `CreateBucket` and each harvested manifest is read back with a real `GetObject`.
// ---------------------------------------------------------------------------------------

/// The Region the settlement cases sign for, and the one their buckets are created in.
const SETTLE_REGION: &str = "us-west-2";

/// The channel group and channel every endpoint of this section hangs off, matching the
/// model's `ResourceName` pattern `^[a-zA-Z0-9_-]+$`.
const SETTLE_GROUP: &str = "settle-group";
/// See [`SETTLE_GROUP`].
const SETTLE_CHANNEL: &str = "settle-channel";

/// The buckets this section's destinations name, differing in the form of their names.
const SETTLE_BUCKET: &str = "settle-harvests";
/// See [`SETTLE_BUCKET`].
const SETTLE_DOTTED_BUCKET: &str = "settle.harvests.two";

/// The media types a harvested manifest is stored under, as the service writes them.
const HLS_MEDIA_TYPE: &str = "application/vnd.apple.mpegurl";
/// See [`HLS_MEDIA_TYPE`].
const DASH_MEDIA_TYPE: &str = "application/dash+xml";

/// `HarvestJobStatus` values this section reads, from the model's enum.
const QUEUED: &str = "QUEUED";
/// See [`QUEUED`].
const COMPLETED: &str = "COMPLETED";

/// How often a case looks for the condition it waits on, and how long it keeps looking.
///
/// The deadline is generous: it bounds a condition an idle machine reaches in a few seconds,
/// so a loaded or slower host only polls more times. What a case waits for is the CONDITION
/// — the instant the clock owes an export — and nothing below asserts on elapsed time.
const SETTLE_POLL_INTERVAL: Duration = Duration::from_millis(25);
/// See [`SETTLE_POLL_INTERVAL`].
const SETTLE_POLL_DEADLINE: Duration = Duration::from_secs(120);

/// What one request to a service's front door answered: the status, the `Content-Type` it
/// was served with, and the body bytes.
struct Answer {
    status: u16,
    media_type: String,
    body: Vec<u8>,
}

/// This service and Amazon S3 on a single shared engine behind the production router. The
/// engine is kept so a case can read this service's PERSISTED store, which is where the
/// instant the clock owes a job's export is recorded.
struct SettleEmulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl SettleEmulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // This section signs nothing: it exercises handler behaviour, not authentication.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_mediapackagev2_mediapackagev2::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router, engine }
    }

    /// One request to the front door of `signing_name`, signed for [`SETTLE_REGION`].
    async fn send(&self, method: &str, signing_name: &str, path: &str, body: &[u8]) -> Answer {
        let host = format!("{signing_name}.{SETTLE_REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", &host)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{SETTLE_REGION}/\
                     {signing_name}/aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
                ),
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::copy_from_slice(body))
            .expect("a well-formed test request");
        let response = self.router.dispatch(request).await;
        Answer {
            status: response.status().as_u16(),
            media_type: response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string(),
            body: response.body().to_vec(),
        }
    }

    /// One MediaPackageV2 control-plane request, with the body parsed as JSON.
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let payload = body.map(|value| value.to_string()).unwrap_or_default();
        let answered = self
            .send(method, "mediapackagev2", path, payload.as_bytes())
            .await;
        let parsed = if answered.body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&answered.body).unwrap_or(Value::Null)
        };
        (answered.status, parsed)
    }

    /// `PUT /<bucket>` — `CreateBucket` through Amazon S3's own front door.
    async fn create_bucket(&self, bucket: &str) {
        let body = format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{SETTLE_REGION}</LocationConstraint>\
             </CreateBucketConfiguration>"
        );
        let answered = self
            .send("PUT", "s3", &format!("/{bucket}"), body.as_bytes())
            .await;
        assert_eq!(
            answered.status,
            200,
            "the destination bucket {bucket:?} must be created first, got {} {:?}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
    }

    /// `GET /<bucket>/<key>` — `GetObject` through Amazon S3's own front door. Reading an
    /// object never reaches this service's store, so it cannot settle a harvest itself.
    async fn get_object(&self, bucket: &str, key: &str) -> Answer {
        self.send("GET", "s3", &format!("/{bucket}/{key}"), &[])
            .await
    }

    /// The instant the clock owes a stored job's EXPORT, read from the job's own record.
    ///
    /// A job whose window has already begun leaves `QUEUED` one transition span after it was
    /// created, and leaves `IN_PROGRESS` one further span later when that window has already
    /// ended — so the span is the distance the record itself shows between the instant it was
    /// created and the instant it goes in progress, and the export falls due one span past
    /// the latter. Nothing here writes: a case waits for the clock to pass this instant and
    /// then lets the operation under test do the settling.
    fn export_due_at(&self, job: &str) -> f64 {
        let store = state::service_state(&*self.engine)
            .expect("the shared engine holds this service's store");
        let store = store.lock();
        let record = store
            .channel_group(SETTLE_REGION, SETTLE_GROUP)
            .and_then(|group| group.channels.get(SETTLE_CHANNEL))
            .and_then(|channel| channel.harvest_job(job))
            .unwrap_or_else(|| panic!("the submitted job {job:?} must be stored"));
        let created_at = record.created_at.as_secs_f64();
        let in_progress_at = record.in_progress_at.as_secs_f64();
        in_progress_at + (in_progress_at - created_at)
    }

    /// Wait until the clock has passed the instant it owes `job`'s export, WITHOUT calling
    /// any operation that would settle it.
    async fn await_export_owed(&self, case: &str, job: &str) {
        let due_at = self.export_due_at(job);
        let deadline = std::time::Instant::now() + SETTLE_POLL_DEADLINE;
        while std::time::Instant::now() < deadline {
            if state::now().as_secs_f64() >= due_at {
                return;
            }
            tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
        }
        panic!("case {case:?}: the clock never reached the instant job {job:?} owed its export");
    }
}

/// Whether the window a job was scheduled for has already CLOSED when it is submitted — so
/// the clock owes its export — or is still OPEN, so no export is owed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    Closed,
    Open,
}

/// One harvest job of a settlement row: what it harvests, where it writes, whether its
/// window has closed, and the objects its export owes that destination.
struct SettleJob {
    name: &'static str,
    harvested_hls: &'static [&'static str],
    harvested_low_latency_hls: &'static [&'static str],
    harvested_dash: &'static [&'static str],
    bucket: &'static str,
    path: &'static str,
    window: Window,
    /// Every object this job's export owes, as `(key, media type)`.
    objects: &'static [(&'static str, &'static str)],
}

/// One endpoint under test: the manifests it publishes and the jobs stored on it when the
/// delete arrives.
struct SettleRow {
    /// What a failing assertion calls this row.
    case: &'static str,
    endpoint: &'static str,
    /// The container type the endpoint packages with, which decides the families it may
    /// publish.
    container_type: &'static str,
    hls: &'static [&'static str],
    low_latency_hls: &'static [&'static str],
    dash: &'static [&'static str],
    jobs: &'static [SettleJob],
}

/// The deletes this section drives, one row per point of the class RULE 4 generalises over.
const SETTLE_ROWS: &[SettleRow] = &[
    SettleRow {
        case: "one closed HLS window, a nested path",
        endpoint: "settle-hls",
        container_type: "TS",
        hls: &["index"],
        low_latency_hls: &[],
        dash: &[],
        jobs: &[SettleJob {
            name: "settle-hls-job",
            harvested_hls: &["index"],
            harvested_low_latency_hls: &[],
            harvested_dash: &[],
            bucket: SETTLE_BUCKET,
            path: "harvests/2026/01/",
            window: Window::Closed,
            objects: &[("harvests/2026/01/index.m3u8", HLS_MEDIA_TYPE)],
        }],
    },
    SettleRow {
        case: "two closed jobs on one endpoint, writing to different buckets",
        endpoint: "settle_two_jobs",
        container_type: "TS",
        hls: &["primary", "secondary"],
        low_latency_hls: &[],
        dash: &[],
        jobs: &[
            SettleJob {
                name: "settle-two-first",
                harvested_hls: &["primary"],
                harvested_low_latency_hls: &[],
                harvested_dash: &[],
                bucket: SETTLE_BUCKET,
                path: "first",
                window: Window::Closed,
                objects: &[("first/primary.m3u8", HLS_MEDIA_TYPE)],
            },
            SettleJob {
                name: "settle-two-second",
                harvested_hls: &["secondary"],
                harvested_low_latency_hls: &[],
                harvested_dash: &[],
                bucket: SETTLE_DOTTED_BUCKET,
                path: "second/",
                window: Window::Closed,
                objects: &[("second/secondary.m3u8", HLS_MEDIA_TYPE)],
            },
        ],
    },
    SettleRow {
        case: "every harvestable family at once, a bare path",
        endpoint: "Settle3Families",
        container_type: "CMAF",
        hls: &["hls-one"],
        low_latency_hls: &["ll-one"],
        dash: &["dash-one", "dash-two"],
        jobs: &[SettleJob {
            name: "Settle3FamiliesJob",
            harvested_hls: &["hls-one"],
            harvested_low_latency_hls: &["ll-one"],
            harvested_dash: &["dash-one", "dash-two"],
            bucket: SETTLE_DOTTED_BUCKET,
            path: "all",
            window: Window::Closed,
            objects: &[
                ("all/hls-one.m3u8", HLS_MEDIA_TYPE),
                ("all/ll-one.m3u8", HLS_MEDIA_TYPE),
                ("all/dash-one.mpd", DASH_MEDIA_TYPE),
                ("all/dash-two.mpd", DASH_MEDIA_TYPE),
            ],
        }],
    },
    SettleRow {
        case: "a window still open owes nothing, and a closed one beside it still does",
        endpoint: "settle-open-window",
        container_type: "TS",
        hls: &["index", "other"],
        low_latency_hls: &[],
        dash: &[],
        jobs: &[
            SettleJob {
                name: "settle-open-job",
                harvested_hls: &["index"],
                harvested_low_latency_hls: &[],
                harvested_dash: &[],
                bucket: SETTLE_BUCKET,
                path: "pending/",
                window: Window::Open,
                objects: &[("pending/index.m3u8", HLS_MEDIA_TYPE)],
            },
            SettleJob {
                name: "settle-open-closed-job",
                harvested_hls: &["other"],
                harvested_low_latency_hls: &[],
                harvested_dash: &[],
                bucket: SETTLE_BUCKET,
                path: "/absolute/looking/",
                window: Window::Closed,
                objects: &[("absolute/looking/other.m3u8", HLS_MEDIA_TYPE)],
            },
        ],
    },
];

/// The manifest list a create or a harvest body carries for one family.
fn manifest_list(names: &[&str]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|name| json!({"ManifestName": name}))
            .collect(),
    )
}

/// The endpoint collection of this section's channel.
fn settle_endpoints_path() -> String {
    format!("/channelGroup/{SETTLE_GROUP}/channel/{SETTLE_CHANNEL}/originEndpoint")
}

/// One endpoint's own path — what `DeleteOriginEndpoint` binds.
fn settle_endpoint_path(endpoint: &str) -> String {
    endpoint_path(SETTLE_GROUP, SETTLE_CHANNEL, endpoint)
}

/// The job collection of one endpoint.
fn settle_jobs_path(endpoint: &str) -> String {
    format!("{}/harvestJob", settle_endpoint_path(endpoint))
}

/// Create the channel group and channel every endpoint of this section hangs off.
async fn settle_provision(emulator: &SettleEmulator) {
    let (status, body) = emulator
        .call(
            "POST",
            "/channelGroup",
            Some(json!({"ChannelGroupName": SETTLE_GROUP})),
        )
        .await;
    assert_eq!(status, 200, "setup: CreateChannelGroup got {status} {body}");
    let (status, body) = emulator
        .call(
            "POST",
            &format!("/channelGroup/{SETTLE_GROUP}/channel"),
            Some(json!({"ChannelName": SETTLE_CHANNEL})),
        )
        .await;
    assert_eq!(status, 200, "setup: CreateChannel got {status} {body}");
}

/// `CreateOriginEndpoint` publishing the manifests `row` names.
async fn settle_create_endpoint(emulator: &SettleEmulator, row: &SettleRow) {
    let mut body = json!({
        "OriginEndpointName": row.endpoint,
        "ContainerType": row.container_type,
    });
    for (member, names) in [
        ("HlsManifests", row.hls),
        ("LowLatencyHlsManifests", row.low_latency_hls),
        ("DashManifests", row.dash),
    ] {
        if !names.is_empty() {
            body[member] = manifest_list(names);
        }
    }
    let (status, answered) = emulator
        .call("POST", &settle_endpoints_path(), Some(body))
        .await;
    assert_eq!(
        status, 200,
        "case {:?}: CreateOriginEndpoint expected 200, got {status} {answered}",
        row.case
    );
}

/// Submit one job of `row`, over a window that has already closed or is still open.
async fn settle_submit(emulator: &SettleEmulator, row: &SettleRow, job: &SettleJob) {
    let now = epoch_seconds_from_now(0.0);
    // A closed window ended before the submission, so the export is owed as soon as the job
    // has passed through the statuses it is leaving; an open one ends far enough ahead that
    // no case reaches it.
    let end_time = match job.window {
        Window::Closed => now - 300.0,
        Window::Open => now + 36_000.0,
    };
    let mut harvested = json!({});
    for (member, names) in [
        ("HlsManifests", job.harvested_hls),
        ("LowLatencyHlsManifests", job.harvested_low_latency_hls),
        ("DashManifests", job.harvested_dash),
    ] {
        if !names.is_empty() {
            harvested[member] = manifest_list(names);
        }
    }
    let (status, created) = emulator
        .call(
            "POST",
            &settle_jobs_path(row.endpoint),
            Some(json!({
                "HarvestJobName": job.name,
                "HarvestedManifests": harvested,
                "ScheduleConfiguration": {"StartTime": now - 600.0, "EndTime": end_time},
                "Destination": {"S3Destination": {
                    "BucketName": job.bucket,
                    "DestinationPath": job.path,
                }},
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {:?}: CreateHarvestJob {:?} expected 200, got {status} {created}",
        row.case, job.name
    );
    assert_eq!(
        created["Status"].as_str().unwrap_or_default(),
        QUEUED,
        "case {:?}: a submitted job is accepted {QUEUED}, got {created}",
        row.case
    );
}

/// RULE 4 — the delete carries out every export the clock had already made due for the jobs
/// it destroys, and nothing the clock had not.
#[tokio::test]
async fn the_endpoint_delete_carries_out_the_exports_its_jobs_already_owed() {
    let emulator = SettleEmulator::new();
    settle_provision(&emulator).await;
    for bucket in [SETTLE_BUCKET, SETTLE_DOTTED_BUCKET] {
        emulator.create_bucket(bucket).await;
    }

    // Every job is submitted first, so the clock runs each row's window down at once.
    for row in SETTLE_ROWS {
        settle_create_endpoint(&emulator, row).await;
        for job in row.jobs {
            settle_submit(&emulator, row, job).await;
        }
    }

    for row in SETTLE_ROWS {
        let case = row.case;
        // Wait for the clock to make each closed window's export due — with NO call that
        // reports a harvest job, so nothing but the delete can have settled them.
        for job in row.jobs.iter().filter(|job| job.window == Window::Closed) {
            emulator.await_export_owed(case, job.name).await;
        }

        // Nothing is in the destinations yet: the export is work the clock owes, and reading
        // an object does not carry it out.
        for job in row.jobs {
            for (key, _) in job.objects {
                let answered = emulator.get_object(job.bucket, key).await;
                assert_eq!(
                    answered.status, 404,
                    "case {case:?}: {key} must not be in {} before the delete, got {}",
                    job.bucket, answered.status
                );
            }
        }

        let (status, body) = emulator
            .call("DELETE", &settle_endpoint_path(row.endpoint), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteOriginEndpoint expected 200, got {status} {body}"
        );

        for job in row.jobs {
            for (key, media_type) in job.objects {
                let answered = emulator.get_object(job.bucket, key).await;
                let document = String::from_utf8_lossy(&answered.body).to_string();
                match job.window {
                    // The window had closed, so the export was owed before the delete
                    // arrived: the manifest is in the destination the submission named,
                    // readable through Amazon S3's own front door, under the media type its
                    // family's manifest is served as.
                    Window::Closed => {
                        assert_eq!(
                            answered.status, 200,
                            "case {case:?}: the manifest job {:?} owed must be readable at \
                             {}/{key}, got {} {document:?}",
                            job.name, job.bucket, answered.status
                        );
                        assert_eq!(
                            answered.media_type, *media_type,
                            "case {case:?}: expected {key} served as {media_type:?}, got {:?}",
                            answered.media_type
                        );
                        // The document is the top-level manifest of its family: a playlist
                        // for the HLS families, a presentation for DASH.
                        let marker = if *media_type == DASH_MEDIA_TYPE {
                            "mediaPresentationDuration"
                        } else {
                            "#EXTM3U"
                        };
                        assert!(
                            document.contains(marker),
                            "case {case:?}: {key} must carry {marker:?}, got {document:?}"
                        );
                    }
                    // The window was still open, so no export was owed: the delete carries
                    // out what the clock had made due and nothing else.
                    Window::Open => assert_eq!(
                        answered.status, 404,
                        "case {case:?}: job {:?} was still harvesting, so {key} must not be in \
                         {}, got {} {document:?}",
                        job.name, job.bucket, answered.status
                    ),
                }
            }
        }

        // The delete still took the endpoint and its jobs with it, and is still idempotent.
        let (status, body) = emulator
            .call("GET", &settle_endpoint_path(row.endpoint), None)
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: GetOriginEndpoint after the delete expected 404, got {status} {body}"
        );
        assert_eq!(
            body["ResourceTypeNotFound"].as_str(),
            Some(ORIGIN_ENDPOINT_MISSING),
            "case {case:?}: the 404 must name the missing level, got {body}"
        );
        for job in row.jobs {
            let (status, body) = emulator
                .call(
                    "GET",
                    &format!("{}/{}", settle_jobs_path(row.endpoint), job.name),
                    None,
                )
                .await;
            assert_eq!(
                status, 404,
                "case {case:?}: GetHarvestJob {:?} after the delete expected 404, got {status} \
                 {body}",
                job.name
            );
        }
        let (status, body) = emulator
            .call("DELETE", &settle_endpoint_path(row.endpoint), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: repeating the delete expected 200, got {status} {body}"
        );
    }
}

/// RULE 4, its SCOPE — a delete settles the jobs of the endpoint it addressed; a sibling
/// endpoint's owed export is left owed, and the next call that reaches that job carries it
/// out.
#[tokio::test]
async fn the_delete_settles_the_addressed_endpoints_jobs_and_leaves_a_siblings_export_owed() {
    let emulator = SettleEmulator::new();
    settle_provision(&emulator).await;
    emulator.create_bucket(SETTLE_BUCKET).await;

    // Two endpoints of one channel, each with a job whose window has already closed, so both
    // exports fall due at about the same instant.
    let deleted = SettleRow {
        case: "the endpoint the delete addresses",
        endpoint: "scope-deleted",
        container_type: "TS",
        hls: &["index"],
        low_latency_hls: &[],
        dash: &[],
        jobs: &[SettleJob {
            name: "scope-deleted-job",
            harvested_hls: &["index"],
            harvested_low_latency_hls: &[],
            harvested_dash: &[],
            bucket: SETTLE_BUCKET,
            path: "scope/deleted/",
            window: Window::Closed,
            objects: &[("scope/deleted/index.m3u8", HLS_MEDIA_TYPE)],
        }],
    };
    let sibling = SettleRow {
        case: "the sibling endpoint under the same channel",
        endpoint: "scope-sibling",
        container_type: "TS",
        hls: &["index"],
        low_latency_hls: &[],
        dash: &[],
        jobs: &[SettleJob {
            name: "scope-sibling-job",
            harvested_hls: &["index"],
            harvested_low_latency_hls: &[],
            harvested_dash: &[],
            bucket: SETTLE_BUCKET,
            path: "scope/sibling/",
            window: Window::Closed,
            objects: &[("scope/sibling/index.m3u8", HLS_MEDIA_TYPE)],
        }],
    };
    for row in [&deleted, &sibling] {
        settle_create_endpoint(&emulator, row).await;
        for job in row.jobs {
            settle_submit(&emulator, row, job).await;
        }
    }
    for row in [&deleted, &sibling] {
        for job in row.jobs {
            emulator.await_export_owed(row.case, job.name).await;
        }
    }

    let (status, body) = emulator
        .call("DELETE", &settle_endpoint_path(deleted.endpoint), None)
        .await;
    assert_eq!(
        status, 200,
        "case {:?}: DeleteOriginEndpoint expected 200, got {status} {body}",
        deleted.case
    );

    // The addressed endpoint's export was carried out...
    let (key, _) = deleted.jobs[0].objects[0];
    let answered = emulator.get_object(SETTLE_BUCKET, key).await;
    assert_eq!(
        answered.status, 200,
        "case {:?}: {key} must be in {SETTLE_BUCKET} after the delete, got {}",
        deleted.case, answered.status
    );
    // ...and the sibling's is STILL OWED rather than carried out by a delete that did not
    // address it: the work one call does is bounded by what that call addressed.
    let (sibling_key, _) = sibling.jobs[0].objects[0];
    let answered = emulator.get_object(SETTLE_BUCKET, sibling_key).await;
    assert_eq!(
        answered.status, 404,
        "case {:?}: {sibling_key} must not be written by a delete of another endpoint, got {}",
        sibling.case, answered.status
    );

    // Still owed means the next call that reaches that job carries it out, and the job
    // reports the status its export decided.
    let (status, reported) = emulator
        .call(
            "GET",
            &format!(
                "{}/{}",
                settle_jobs_path(sibling.endpoint),
                sibling.jobs[0].name
            ),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "case {:?}: GetHarvestJob expected 200, got {status} {reported}",
        sibling.case
    );
    assert_eq!(
        reported["Status"].as_str().unwrap_or_default(),
        COMPLETED,
        "case {:?}: a harvest whose manifests the destination took reports {COMPLETED}, got \
         {reported}",
        sibling.case
    );
    let answered = emulator.get_object(SETTLE_BUCKET, sibling_key).await;
    assert_eq!(
        answered.status, 200,
        "case {:?}: {sibling_key} must be in {SETTLE_BUCKET} once the job was reported, got {}",
        sibling.case, answered.status
    );
}
