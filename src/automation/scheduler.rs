use crate::automation::database::Database;
use crate::automation::engine::{AutomationEngine, ExecutionResult};
use crate::automation::types::*;
use leptos::logging::log;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as SyncMutex, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, Mutex, Notify};
use tokio_cron_scheduler::{Job, JobScheduler, JobSchedulerError};
use uuid::Uuid;

const RECONCILE_RETRY: Duration = Duration::from_secs(30);
pub(super) const RULE_BUSY: &str = "This rule is busy. Wait for its current run or change to finish, then try again.";

type ReconcileRequest = oneshot::Sender<bool>;
pub(super) type ReconcileReceipt = oneshot::Receiver<bool>;

#[derive(PartialEq, Eq)]
enum SchedulerHealth {
    Starting,
    Running,
    Degraded,
    Stopped,
}

struct Schedule {
    scheduler: JobScheduler,
    jobs: HashMap<i64, (Uuid, TriggerConfig)>,
    health: SchedulerHealth,
}

#[derive(Default)]
struct RuleOperations {
    closing: bool,
    keys: HashSet<(i64, String)>,
}

#[derive(Default)]
struct ActiveRules {
    operations: SyncMutex<RuleOperations>,
    drained: Notify,
}

impl ActiveRules {
    fn close(&self) {
        self.operations.lock().unwrap_or_else(std::sync::PoisonError::into_inner).closing = true;
    }

    async fn wait_for_empty(&self) {
        loop {
            if self.operations.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keys.is_empty() {
                return;
            }
            self.drained.notified().await;
        }
    }
}

pub(super) struct RuleOperation {
    active: Arc<ActiveRules>,
    key: (i64, String),
}

impl RuleOperation {
    fn start(active: &Arc<ActiveRules>, id: i64, api_key_hash: &str) -> Option<Self> {
        let key = (id, api_key_hash.to_owned());
        let mut operations = active.operations.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let started = !operations.closing && operations.keys.insert(key.clone());
        started.then(|| Self { active: active.clone(), key })
    }
}

impl Drop for RuleOperation {
    fn drop(&mut self) {
        let mut operations = self.active.operations.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        operations.keys.remove(&self.key);
        if operations.closing && operations.keys.is_empty() {
            self.active.drained.notify_one();
        }
    }
}

pub struct AutomationScheduler {
    schedule: Mutex<Schedule>,
    database: Arc<Database>,
    active: Arc<ActiveRules>,
    execution_timeout: Duration,
    reconcile_tx: mpsc::Sender<ReconcileRequest>,
    reconcile_rx: Mutex<Option<mpsc::Receiver<ReconcileRequest>>>,
    stop_reconciliation: Arc<Notify>,
}

impl AutomationScheduler {
    pub async fn new(database: Arc<Database>, execution_timeout_secs: u64) -> Result<Self, String> {
        let scheduler = JobScheduler::new().await.map_err(|e| format!("Failed to create scheduler: {e}"))?;
        let (reconcile_tx, reconcile_rx) = mpsc::channel(16);
        Ok(Self {
            schedule: Mutex::new(Schedule { scheduler, jobs: HashMap::new(), health: SchedulerHealth::Starting }),
            database,
            active: Arc::new(ActiveRules::default()),
            execution_timeout: Duration::from_secs(execution_timeout_secs),
            reconcile_tx,
            reconcile_rx: Mutex::new(Some(reconcile_rx)),
            stop_reconciliation: Arc::new(Notify::new()),
        })
    }

    pub async fn start(self: &Arc<Self>) -> Result<(), String> {
        let receiver = self.reconcile_rx.lock().await.take().ok_or("Scheduler was already started")?;
        self.schedule.lock().await.scheduler.start().await
            .map_err(|error| format!("Failed to start scheduler: {error}"))?;
        tokio::spawn(reconcile_loop(Arc::downgrade(self), receiver, self.stop_reconciliation.clone()));
        self.request_reconciliation().ok_or("Could not queue initial automation schedule")?
            .await.map_err(|_| "Initial schedule refresh stopped unexpectedly")?;
        Ok(())
    }

    pub(super) fn try_lock_rule(&self, id: i64, api_key_hash: &str) -> Option<RuleOperation> {
        RuleOperation::start(&self.active, id, api_key_hash)
    }

    pub(super) fn request_reconciliation(&self) -> Option<ReconcileReceipt> {
        let (reply, receipt) = oneshot::channel();
        // A full queue already has a later refresh that will observe this committed write.
        self.reconcile_tx.try_send(reply).ok().map(|()| receipt)
    }

    pub(super) async fn reconciliation_warning(receipt: Option<ReconcileReceipt>) -> Option<String> {
        if let Some(receipt) = receipt {
            if matches!(receipt.await, Ok(true)) {
                return None;
            }
        }
        Some("The change was saved. The automation schedule may take a moment to catch up.".to_owned())
    }

    pub(super) async fn health(&self) -> &'static str {
        match self.schedule.lock().await.health {
            SchedulerHealth::Starting => "starting",
            SchedulerHealth::Running if !self.reconcile_tx.is_closed() => "running",
            SchedulerHealth::Running | SchedulerHealth::Degraded => "degraded",
            SchedulerHealth::Stopped => "stopped",
        }
    }

    async fn reload_rules(&self) -> Result<(), String> {
        let mut schedule = self.schedule.lock().await;
        if schedule.health == SchedulerHealth::Stopped {
            return Err("Scheduler is stopped".to_owned());
        }
        let result = self.reconcile_jobs(&mut schedule).await;
        schedule.health = if result.is_ok() { SchedulerHealth::Running } else { SchedulerHealth::Degraded };
        result
    }

    async fn reconcile_jobs(&self, schedule: &mut Schedule) -> Result<(), String> {
        let enabled: HashMap<_, _> = self.database.get_all_enabled_rules().await?
            .into_iter().filter_map(|rule| rule.id.map(|id| (id, rule))).collect();
        let outdated: Vec<_> = schedule.jobs.iter().filter_map(|(&id, (uuid, trigger))| {
            (!enabled.get(&id).is_some_and(|rule| &rule.trigger_config == trigger)).then_some((id, *uuid))
        }).collect();
        let mut errors = Vec::new();
        for (id, uuid) in outdated {
            match schedule.scheduler.remove(&uuid).await {
                Ok(()) => { schedule.jobs.remove(&id); }
                Err(error) => errors.push(format!("Failed to remove job for rule {id}: {error}")),
            }
        }

        for (id, rule) in enabled {
            if schedule.jobs.contains_key(&id) {
                continue;
            }

            let database = self.database.clone();
            let active = self.active.clone();
            let hash = rule.api_key_hash;
            let scheduled_trigger = rule.trigger_config.clone();
            let timeout = self.execution_timeout;
            let run = move |_, _| {
                let database = database.clone();
                let active = active.clone();
                let hash = hash.clone();
                let trigger = scheduled_trigger.clone();
                let future: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                    Box::pin(async move {
                        let Some(_running) = RuleOperation::start(&active, id, &hash) else {
                            log!("Skipping rule {id} because it is running or changing");
                            return;
                        };
                        let result = async {
                            let Some(rule) = database.get_rule_by_id(id, &hash).await? else {
                                return Ok(());
                            };
                            if rule.enabled && rule.trigger_config == trigger {
                                let key = database.get_api_key(&hash).await;
                                execute_and_log(&database, &rule, key.as_deref().map_err(String::as_str), timeout, "execution").await?;
                            }
                            Ok::<(), String>(())
                        }.await;
                        if let Err(error) = result {
                            log!("Failed to run automation rule {id}: {error}");
                        }
                    });
                future
            };
            let job = match &rule.trigger_config {
                TriggerConfig::Cron { expression } => future_cron_job(Job::new_async(expression.trim(), run)),
                TriggerConfig::Interval { minutes } => Job::new_repeated_async(interval_duration(*minutes), run)
                    .map_err(|error| error.to_string()),
            };
            match job {
                Ok(job) => match schedule.scheduler.add(job).await {
                    Ok(uuid) => { schedule.jobs.insert(id, (uuid, rule.trigger_config)); }
                    Err(error) => errors.push(format!("Failed to schedule rule {id}: {error}")),
                },
                Err(error) => errors.push(format!("Invalid schedule for rule {id}: {error}")),
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    pub async fn run_now(&self, rule: &AutomationRule, api_key: &str) -> Result<Option<ExecutionResult>, String> {
        let id = rule.id.ok_or("Rule is missing its ID")?;
        let Some(operation) = self.try_lock_rule(id, &rule.api_key_hash) else {
            return Ok(None);
        };
        let database = self.database.clone();
        let hash = rule.api_key_hash.clone();
        let api_key = api_key.to_owned();
        let timeout = self.execution_timeout;
        // Keep the guard and write the run log even if the requesting browser disconnects.
        match tokio::spawn(async move {
            let _operation = operation;
            let rule = database.get_rule_by_id(id, &hash).await?
                .ok_or("Rule was deleted before it could run")?;
            execute_and_log(&database, &rule, Ok(&api_key), timeout, "manual").await
        }).await {
            Ok(result) => result.map(Some),
            Err(error) => Err(format!("Rule execution task failed: {error}")),
        }
    }

    pub async fn get_next_run_time(&self, rule_id: i64) -> Result<Option<chrono::DateTime<chrono::Utc>>, String> {
        let mut schedule = self.schedule.lock().await;
        let Some((uuid, _)) = schedule.jobs.get(&rule_id) else {
            return Ok(None);
        };
        let uuid = *uuid;
        schedule.scheduler.next_tick_for_job(uuid).await
            .map_err(|e| format!("Failed to get next run time: {e}"))
    }

    pub async fn shutdown(&self) -> Result<(), String> {
        self.active.close();
        self.stop_reconciliation.notify_one();
        let stopped = {
            let mut schedule = self.schedule.lock().await;
            let result = schedule.scheduler.shutdown().await.map_err(|e| format!("Failed to stop scheduler: {e}"));
            schedule.jobs.clear();
            schedule.health = SchedulerHealth::Stopped;
            result
        };
        let grace = self.execution_timeout.saturating_add(Duration::from_secs(5)).min(Duration::from_secs(600));
        if tokio::time::timeout(grace, self.active.wait_for_empty()).await.is_err() {
            log!("Automation shutdown timed out while waiting for active operations");
        }
        stopped
    }
}

async fn reconcile_loop(
    scheduler: Weak<AutomationScheduler>,
    mut receiver: mpsc::Receiver<ReconcileRequest>,
    stop: Arc<Notify>,
) {
    let mut retry = false;
    loop {
        let request = tokio::select! {
            biased;
            _ = stop.notified() => break,
            request = receiver.recv() => match request {
                Some(request) => Some(request),
                None => break,
            },
            _ = tokio::time::sleep(RECONCILE_RETRY), if retry => None,
        };
        let mut replies: Vec<_> = request.into_iter().collect();
        // Limit coalescing to one queue's worth so continuously submitted writes cannot starve scheduling.
        for _ in 0..receiver.max_capacity() {
            let Ok(reply) = receiver.try_recv() else { break };
            replies.push(reply);
        }
        let Some(scheduler) = scheduler.upgrade() else { break };
        let result = scheduler.reload_rules().await;
        retry = result.is_err();
        if let Err(error) = result {
            log!("Automation schedule could not be reconciled. Retrying: {error}");
        }
        for reply in replies {
            // Cancellation of an HTTP waiter does not cancel reconciliation.
            let _ = reply.send(!retry);
        }
    }
}

pub(super) fn future_cron_job(job: Result<Job, JobSchedulerError>) -> Result<Job, String> {
    let mut job = job.map_err(|error| format!("Invalid cron expression: {error}"))?;
    if job.job_data().map_err(|error| error.to_string())?.next_tick == 0 {
        return Err("Cron expression has no future run times.".to_owned());
    }
    Ok(job)
}

fn interval_duration(minutes: u32) -> Duration {
    Duration::from_secs(u64::from(minutes.max(30)) * 60)
}

async fn execute_and_log(
    database: &Database,
    rule: &AutomationRule,
    api_key: Result<&str, &str>,
    timeout: Duration,
    execution_type: &str,
) -> Result<ExecutionResult, String> {
    let result = match api_key {
        Ok(key) => AutomationEngine::new().execute_rule(rule, key, timeout).await,
        Err(error) => Err(error.to_owned()),
    };
    let result = result.unwrap_or_else(|error| ExecutionResult {
        items_processed: 0,
        total_items: 0,
        success: false,
        error_message: Some(error),
        processed_items: None,
        partial: false,
    });
    database.log_execution(&ExecutionLog {
        id: None,
        rule_id: rule.id.ok_or("Rule is missing its ID")?,
        rule_name: rule.name.clone(),
        api_key_hash: rule.api_key_hash.clone(),
        execution_type: execution_type.to_owned(),
        items_processed: result.items_processed,
        total_items: Some(result.total_items),
        success: result.success,
        error_message: result.error_message.clone(),
        processed_items: result.processed_items.clone(),
        executed_at: None,
        partial: Some(result.partial),
    }).await?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_uses_exact_elapsed_minutes() {
        for minutes in [30, 45, 90, 1440, 525600] {
            let duration = interval_duration(minutes);
            assert_eq!(duration.as_secs(), u64::from(minutes) * 60);
            assert!(Job::new_repeated_async(duration, |_, _| Box::pin(async {})).is_ok());
        }
    }

    #[test]
    fn competing_execution_can_only_acquire_once() {
        let active = Arc::new(ActiveRules::default());
        let first = RuleOperation::start(&active, 1, "owner").unwrap();
        assert!(RuleOperation::start(&active, 1, "owner").is_none());
        assert!(RuleOperation::start(&active, 2, "owner").is_some());
        assert!(RuleOperation::start(&active, 1, "other").is_some());
        assert!(RuleOperation::start(&active, 1, "owner").is_none());
        drop(first);
        assert!(RuleOperation::start(&active, 1, "owner").is_some());
    }

    #[tokio::test]
    async fn closing_waits_for_existing_rule_operations() {
        let active = Arc::new(ActiveRules::default());
        let operation = RuleOperation::start(&active, 1, "owner").unwrap();
        active.close();
        assert!(RuleOperation::start(&active, 2, "owner").is_none());

        let drained = active.wait_for_empty();
        tokio::pin!(drained);
        assert!(futures::poll!(drained.as_mut()).is_pending());
        drop(operation);
        tokio::time::timeout(Duration::from_secs(1), drained).await.unwrap();
    }
}
