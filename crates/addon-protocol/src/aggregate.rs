//! Queries every installed addon in parallel and merges the answers.
//!
//! One slow or broken addon never blocks the others: its failure is reported next to the partial
//! result so that the UI can display an incomplete state.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use futures::future::{join_all, select, Either};
use immersion_platform::Clock;
use serde::Serialize;
use url::Url;

use crate::client::{AddonClient, ClientError};
use crate::health::HealthTracker;
use crate::manifest::{Manifest, ResourceName};
use crate::types::{MetaPreview, Stream, Subtitle};

/// An addon known to the application.
#[derive(Debug, Clone)]
pub struct InstalledAddon {
    pub base_url: Url,
    pub manifest: Manifest,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Timeout,
    Http,
    Network,
    Malformed,
    BackingOff,
}

/// Why an addon contributed nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddonFailure {
    pub addon_id: String,
    pub kind: FailureKind,
    pub message: String,
}

/// Merged answer: `partial` is true as soon as one queried addon failed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Aggregate<T> {
    pub items: Vec<T>,
    pub failures: Vec<AddonFailure>,
    pub queried: usize,
    /// Entries dropped because they were malformed (not an addon failure).
    pub skipped_entries: usize,
}

impl<T> Aggregate<T> {
    pub fn partial(&self) -> bool {
        !self.failures.is_empty()
    }
}

fn kind_of(e: &ClientError) -> FailureKind {
    match e {
        ClientError::Timeout(_) => FailureKind::Timeout,
        ClientError::Status(_) => FailureKind::Http,
        ClientError::Malformed(_) | ClientError::TooLarge(_) | ClientError::Manifest(_) => FailureKind::Malformed,
        _ => FailureKind::Network,
    }
}

struct Outcome<T> {
    addon_id: String,
    result: Result<(Vec<T>, usize), AddonFailure>,
}

/// Runs `fut` against a deadline measured by the platform clock (no tokio, works on wasm).
async fn with_deadline<F: Future>(clock: &dyn Clock, deadline: Duration, fut: F) -> Option<F::Output> {
    let work = Box::pin(fut);
    let timer = clock.sleep(deadline.as_millis() as u64);
    match select(work, timer).await {
        Either::Left((v, _)) => Some(v),
        Either::Right(_) => None,
    }
}

/// Generic engine: selects the addons that handle the request, skips those in backoff, runs the
/// calls concurrently under a hard deadline and records health.
async fn run<T, F, Fut>(
    addons: &[InstalledAddon],
    tracker: &HealthTracker,
    resource: ResourceName,
    kind: &str,
    id: &str,
    deadline: Duration,
    call: F,
) -> (Vec<Outcome<T>>, usize)
where
    F: Fn(InstalledAddon) -> Fut,
    Fut: Future<Output = Result<(Vec<T>, usize), ClientError>>,
{
    let mut futs = Vec::new();
    let mut skipped_backoff = Vec::new();
    for a in addons.iter().filter(|a| a.enabled && a.manifest.handles(resource, kind, id)) {
        if tracker.is_backing_off(&a.manifest.id) {
            skipped_backoff.push(Outcome::<T> {
                addon_id: a.manifest.id.clone(),
                result: Err(AddonFailure {
                    addon_id: a.manifest.id.clone(),
                    kind: FailureKind::BackingOff,
                    message: "temporarily skipped after repeated failures".into(),
                }),
            });
            continue;
        }
        let addon = a.clone();
        let fut = call(addon.clone());
        let clock = tracker.clock().clone();
        futs.push(async move {
            let id = addon.manifest.id.clone();
            let out = match with_deadline(&*clock, deadline, fut).await {
                Some(Ok(v)) => Ok(v),
                Some(Err(e)) => Err(AddonFailure { addon_id: id.clone(), kind: kind_of(&e), message: e.to_string() }),
                None => Err(AddonFailure {
                    addon_id: id.clone(),
                    kind: FailureKind::Timeout,
                    message: format!("no answer within {deadline:?}"),
                }),
            };
            Outcome { addon_id: id, result: out }
        });
    }
    let queried = futs.len();
    let mut outcomes = join_all(futs).await;
    for o in &outcomes {
        match &o.result {
            Ok(_) => tracker.record_success(&o.addon_id),
            Err(f) => tracker.record_failure(&o.addon_id, &f.message),
        }
    }
    outcomes.extend(skipped_backoff);
    (outcomes, queried)
}

fn merge<T, K: Fn(&T) -> Option<String>>(outcomes: Vec<Outcome<T>>, queried: usize, key: K, tag: impl Fn(&mut T, &str)) -> Aggregate<T> {
    let mut items = Vec::new();
    let mut failures = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped_entries = 0;
    for o in outcomes {
        match o.result {
            Ok((list, skipped)) => {
                skipped_entries += skipped;
                for mut it in list {
                    if let Some(k) = key(&it) {
                        if !seen.insert(k) {
                            continue;
                        }
                    }
                    tag(&mut it, &o.addon_id);
                    items.push(it);
                }
            }
            Err(f) => failures.push(f),
        }
    }
    Aggregate { items, failures, queried, skipped_entries }
}

fn guard(client: &AddonClient) -> Duration {
    client.config().timeout + Duration::from_secs(1)
}

/// Streams for `kind`/`id` from every addon that provides the `stream` resource for it.
/// De-duplicated by `infoHash` + `fileIdx` (URL for direct sources).
pub async fn aggregate_streams(
    client: &AddonClient,
    addons: &[InstalledAddon],
    tracker: &HealthTracker,
    kind: &str,
    id: &str,
) -> Aggregate<Stream> {
    let (outcomes, queried) = run(addons, tracker, ResourceName::Stream, kind, id, guard(client), |a| {
        let (c, k, i) = (client.clone(), kind.to_string(), id.to_string());
        async move {
            let p = c.streams(&a.base_url, &k, &i).await?;
            Ok((p.items, p.skipped))
        }
    })
    .await;
    merge(outcomes, queried, |s| s.dedup_key(), |s, a| s.addon_id = Some(a.to_string()))
}

/// Subtitles for `kind`/`id`, de-duplicated by URL.
pub async fn aggregate_subtitles(
    client: &AddonClient,
    addons: &[InstalledAddon],
    tracker: &HealthTracker,
    kind: &str,
    id: &str,
) -> Aggregate<Subtitle> {
    let (outcomes, queried) = run(addons, tracker, ResourceName::Subtitles, kind, id, guard(client), |a| {
        let (c, k, i) = (client.clone(), kind.to_string(), id.to_string());
        async move {
            let p = c.subtitles(&a.base_url, &k, &i).await?;
            Ok((p.items, p.skipped))
        }
    })
    .await;
    merge(outcomes, queried, |s| Some(s.url.clone()), |s, a| s.addon_id = Some(a.to_string()))
}

/// Splits `addons` by the first of `ids` each one handles for `resource`/`kind` (ids are in order of preference): an
/// addon is asked once, with the identifier its manifest understands. Addons that handle none of them are left out.
fn assign_ids(addons: &[InstalledAddon], resource: ResourceName, kind: &str, ids: &[String]) -> Vec<(String, Vec<InstalledAddon>)> {
    let mut groups: Vec<(String, Vec<InstalledAddon>)> = Vec::new();
    for a in addons.iter().filter(|a| a.enabled) {
        if let Some(id) = ids.iter().find(|id| a.manifest.handles(resource, kind, id)) {
            match groups.iter_mut().find(|(g, _)| g == id) {
                Some((_, v)) => v.push(a.clone()),
                None => groups.push((id.clone(), vec![a.clone()])),
            }
        }
    }
    groups
}

fn combine<T>(parts: Vec<Aggregate<T>>, key: impl Fn(&T) -> Option<String>) -> Aggregate<T> {
    let mut out = Aggregate { items: Vec::new(), failures: Vec::new(), queried: 0, skipped_entries: 0 };
    let mut seen = HashSet::new();
    for p in parts {
        out.queried += p.queried;
        out.skipped_entries += p.skipped_entries;
        out.failures.extend(p.failures);
        for it in p.items {
            if key(&it).is_none_or(|k| seen.insert(k)) {
                out.items.push(it);
            }
        }
    }
    out
}

/// [`aggregate_streams`] for a title that has several identifiers (`kitsu:7442:3`, `anilist:16498:3`, …): each addon is
/// queried with the first identifier it handles. De-duplicated across identifiers like within one.
pub async fn aggregate_streams_multi(client: &AddonClient, addons: &[InstalledAddon], tracker: &HealthTracker, kind: &str, ids: &[String]) -> Aggregate<Stream> {
    let groups = assign_ids(addons, ResourceName::Stream, kind, ids);
    let parts = join_all(groups.iter().map(|(id, g)| aggregate_streams(client, g, tracker, kind, id))).await;
    combine(parts, |s| s.dedup_key())
}

/// [`aggregate_subtitles`] with several identifiers, see [`aggregate_streams_multi`].
pub async fn aggregate_subtitles_multi(client: &AddonClient, addons: &[InstalledAddon], tracker: &HealthTracker, kind: &str, ids: &[String]) -> Aggregate<Subtitle> {
    let groups = assign_ids(addons, ResourceName::Subtitles, kind, ids);
    let parts = join_all(groups.iter().map(|(id, g)| aggregate_subtitles(client, g, tracker, kind, id))).await;
    combine(parts, |s| Some(s.url.clone()))
}

/// One catalog of every addon that exposes it, merged and de-duplicated by id.
pub async fn aggregate_catalog(
    client: &AddonClient,
    addons: &[InstalledAddon],
    tracker: &HealthTracker,
    kind: &str,
    catalog_id: &str,
) -> Aggregate<MetaPreview> {
    let (outcomes, queried) = run(addons, tracker, ResourceName::Catalog, kind, catalog_id, guard(client), |a| {
        let (c, k, i) = (client.clone(), kind.to_string(), catalog_id.to_string());
        async move { Ok((c.catalog(&a.base_url, &k, &i).await?, 0)) }
    })
    .await;
    merge(outcomes, queried, |m| Some(format!("{}:{}", m.kind, m.id)), |_, _| {})
}
