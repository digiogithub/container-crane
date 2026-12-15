//! Project health watcher (ADR 0019): every minute, looks at the workloads each project
//! covers and notifies when one stays below its desired replicas, when it recovers and
//! when a job of a covered cron job (or of a whole-namespace project) fails. The
//! notifications carry the project and namespace, so they reach the project's channels
//! as well as the global ones.
//!
//! State is kept in memory: after a restart a workload that is still degraded is
//! reported again once it has been seen degraded for [`DEGRADED_TICKS`] ticks, and jobs
//! that had already failed are not reported.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crane_store::{NotificationLevel, Project};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::batch::v1::Job;
use kube::api::{Api, ListParams};

use crate::notify::{self, kinds};
use crate::state::AppState;

/// How often the projects are checked.
const TICK: Duration = Duration::from_secs(60);
/// Consecutive ticks below the desired replicas before a workload counts as degraded
/// (rolling updates dip for a moment; this keeps them quiet).
pub const DEGRADED_TICKS: u32 = 3;

/// One workload as seen on one tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub namespace: String,
    /// `deployment`, `statefulset` or `daemonset`.
    pub kind: &'static str,
    pub name: String,
    pub ready: i32,
    pub desired: i32,
}

/// A failed job seen on one tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJob {
    pub namespace: String,
    pub uid: String,
    pub name: String,
    /// The cron job that created it, if any.
    pub cronjob: Option<String>,
    pub reason: String,
}

/// What the watcher reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Degraded(Observed),
    Recovered(Observed),
    JobFailed(FailedJob),
}

#[derive(Debug, Default)]
struct WorkloadState {
    /// Consecutive ticks below the desired replicas.
    low: u32,
    reported: bool,
}

/// Health memory of one project.
#[derive(Debug, Default)]
pub struct ProjectHealth {
    workloads: HashMap<(String, &'static str, String), WorkloadState>,
    seen_failed: HashSet<String>,
    primed: bool,
}

impl ProjectHealth {
    /// Folds one tick in and returns what to notify. The first tick only records the
    /// jobs that have already failed.
    pub fn observe(&mut self, workloads: &[Observed], failed: &[FailedJob]) -> Vec<Event> {
        let mut out = Vec::new();
        let mut present = HashSet::new();
        for w in workloads {
            let key = (w.namespace.clone(), w.kind, w.name.clone());
            present.insert(key.clone());
            let st = self.workloads.entry(key).or_default();
            if w.desired > 0 && w.ready < w.desired {
                st.low += 1;
                if st.low >= DEGRADED_TICKS && !st.reported {
                    st.reported = true;
                    out.push(Event::Degraded(w.clone()));
                }
            } else {
                if st.reported {
                    out.push(Event::Recovered(w.clone()));
                }
                *st = WorkloadState::default();
            }
        }
        // Deleted or no longer covered: forget them quietly.
        self.workloads.retain(|k, _| present.contains(k));
        for j in failed {
            if self.seen_failed.insert(j.uid.clone()) && self.primed {
                out.push(Event::JobFailed(j.clone()));
            }
        }
        let current: HashSet<&str> = failed.iter().map(|j| j.uid.as_str()).collect();
        self.seen_failed.retain(|u| current.contains(u.as_str()));
        self.primed = true;
        out
    }
}

/// Starts the watcher; it stops when `shutdown` fires.
pub fn spawn(state: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    tokio::spawn(async move {
        let mut health: HashMap<i64, ProjectHealth> = HashMap::new();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => check_all(&state, &mut health).await,
                _ = shutdown.changed() => break,
            }
        }
    });
}

async fn check_all(state: &AppState, health: &mut HashMap<i64, ProjectHealth>) {
    let projects = match state.store().projects().await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "listing projects for the health watcher failed");
            return;
        }
    };
    health.retain(|id, _| projects.iter().any(|p| p.id == *id));
    for p in projects {
        match look(state, &p).await {
            Ok((workloads, failed)) => {
                for e in health.entry(p.id).or_default().observe(&workloads, &failed) {
                    notify::notify(state, notification(&p, e)).await;
                }
            }
            // Unreachable environments are reported by the snapshot job already.
            Err(e) => tracing::debug!(project = p.id, error = %e, "project health check failed"),
        }
    }
}

/// Lists what `p` covers in its namespaces.
async fn look(state: &AppState, p: &Project) -> anyhow::Result<(Vec<Observed>, Vec<FailedJob>)> {
    let env = state.store().environment(p.environment_id).await?;
    let client = state.kube_client(&env).await?;
    let lp = ListParams::default();
    let (mut workloads, mut failed) = (Vec::new(), Vec::new());
    for ns in &p.namespaces {
        let name = |m: &kube::api::ObjectMeta| m.name.clone().unwrap_or_default();
        for d in Api::<Deployment>::namespaced(client.clone(), ns).list(&lp).await? {
            let desired = d.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
            let ready = d.status.as_ref().and_then(|s| s.available_replicas).unwrap_or(0);
            workloads.push(Observed {
                namespace: ns.clone(),
                kind: "deployment",
                name: name(&d.metadata),
                ready,
                desired,
            });
        }
        for s in Api::<StatefulSet>::namespaced(client.clone(), ns).list(&lp).await? {
            let desired = s.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
            let ready = s.status.as_ref().and_then(|s| s.ready_replicas).unwrap_or(0);
            workloads.push(Observed {
                namespace: ns.clone(),
                kind: "statefulset",
                name: name(&s.metadata),
                ready,
                desired,
            });
        }
        for d in Api::<DaemonSet>::namespaced(client.clone(), ns).list(&lp).await? {
            let st = d.status.as_ref();
            let desired = st.map_or(0, |s| s.desired_number_scheduled);
            let ready = st.and_then(|s| s.number_available).unwrap_or(0);
            workloads.push(Observed {
                namespace: ns.clone(),
                kind: "daemonset",
                name: name(&d.metadata),
                ready,
                desired,
            });
        }
        for j in Api::<Job>::namespaced(client.clone(), ns).list(&lp).await? {
            let cond = j
                .status
                .as_ref()
                .and_then(|s| s.conditions.as_ref())
                .and_then(|c| c.iter().find(|c| c.type_ == "Failed" && c.status == "True").cloned());
            let Some(cond) = cond else { continue };
            let cronjob = j
                .metadata
                .owner_references
                .as_ref()
                .and_then(|o| o.iter().find(|o| o.kind == "CronJob"))
                .map(|o| o.name.clone());
            let covered = match &cronjob {
                Some(c) => p.covers(ns, "cronjob", c),
                None => p.picked(ns).is_empty(),
            };
            if covered {
                failed.push(FailedJob {
                    namespace: ns.clone(),
                    uid: j.metadata.uid.clone().unwrap_or_default(),
                    name: name(&j.metadata),
                    cronjob,
                    reason: [cond.reason.unwrap_or_default(), cond.message.unwrap_or_default()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(": "),
                });
            }
        }
    }
    workloads.retain(|w| p.covers(&w.namespace, w.kind, &w.name));
    Ok((workloads, failed))
}

fn label(kind: &str) -> &'static str {
    match kind {
        "deployment" => "Deployment",
        "statefulset" => "StatefulSet",
        "daemonset" => "DaemonSet",
        _ => "Workload",
    }
}

/// The notification for `e` in project `p`.
pub fn notification(p: &Project, e: Event) -> crane_store::NewNotification {
    let (mut n, namespace) = match e {
        Event::Degraded(w) => {
            let mut n = notify::new(
                NotificationLevel::Warning,
                kinds::WORKLOAD_DEGRADED,
                format!(
                    "{}: {} {}/{} is degraded ({}/{} ready)",
                    p.name,
                    label(w.kind),
                    w.namespace,
                    w.name,
                    w.ready,
                    w.desired
                ),
            );
            n.message = format!("Below its desired replicas for {DEGRADED_TICKS} minutes or more.");
            (n, w.namespace)
        }
        Event::Recovered(w) => (
            notify::new(
                NotificationLevel::Info,
                kinds::WORKLOAD_RECOVERED,
                format!(
                    "{}: {} {}/{} recovered ({}/{} ready)",
                    p.name,
                    label(w.kind),
                    w.namespace,
                    w.name,
                    w.ready,
                    w.desired
                ),
            ),
            w.namespace,
        ),
        Event::JobFailed(j) => {
            let what = match &j.cronjob {
                Some(c) => format!("cron job {}/{c} (job {})", j.namespace, j.name),
                None => format!("job {}/{}", j.namespace, j.name),
            };
            let mut n = notify::new(NotificationLevel::Error, kinds::JOB_FAILED, format!("{}: {what} failed", p.name));
            n.message = j.reason;
            (n, j.namespace)
        }
    };
    n.environment_id = Some(p.environment_id);
    n.project_id = Some(p.id);
    n.namespace = Some(namespace);
    n.link = Some(format!("/projects/{}", p.id));
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(ready: i32, desired: i32) -> Observed {
        Observed { namespace: "shop".into(), kind: "deployment", name: "web".into(), ready, desired }
    }

    fn job(uid: &str) -> FailedJob {
        FailedJob {
            namespace: "shop".into(),
            uid: uid.into(),
            name: format!("backup-{uid}"),
            cronjob: Some("backup".into()),
            reason: "BackoffLimitExceeded".into(),
        }
    }

    #[test]
    fn a_workload_is_degraded_after_some_ticks_and_recovers_once() {
        let mut h = ProjectHealth::default();
        for _ in 1..DEGRADED_TICKS {
            assert!(h.observe(&[w(1, 3)], &[]).is_empty());
        }
        assert_eq!(h.observe(&[w(1, 3)], &[]), [Event::Degraded(w(1, 3))]);
        assert!(h.observe(&[w(0, 3)], &[]).is_empty(), "reported once");
        assert_eq!(h.observe(&[w(3, 3)], &[]), [Event::Recovered(w(3, 3))]);
        assert!(h.observe(&[w(3, 3)], &[]).is_empty());
    }

    #[test]
    fn a_short_dip_or_a_scaled_down_workload_is_quiet() {
        let mut h = ProjectHealth::default();
        assert!(h.observe(&[w(2, 3)], &[]).is_empty());
        assert!(h.observe(&[w(3, 3)], &[]).is_empty());
        for _ in 0..DEGRADED_TICKS + 1 {
            assert!(h.observe(&[w(0, 0)], &[]).is_empty());
        }
    }

    #[test]
    fn failed_jobs_are_reported_once_and_not_on_the_first_tick() {
        let mut h = ProjectHealth::default();
        assert!(h.observe(&[], &[job("a")]).is_empty(), "already failed at start");
        assert_eq!(h.observe(&[], &[job("a"), job("b")]), [Event::JobFailed(job("b"))]);
        assert!(h.observe(&[], &[job("a"), job("b")]).is_empty());
    }

    #[test]
    fn notifications_carry_the_project_and_namespace() {
        let p = Project { id: 7, name: "Meritus".into(), environment_id: 2, ..Default::default() };
        let n = notification(&p, Event::JobFailed(job("a")));
        assert_eq!((n.project_id, n.environment_id, n.namespace.as_deref()), (Some(7), Some(2), Some("shop")));
        assert_eq!(n.title, "Meritus: cron job shop/backup (job backup-a) failed");
        assert_eq!(n.level, NotificationLevel::Error);
    }
}
