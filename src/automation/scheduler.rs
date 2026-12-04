use crate::automation::database::Database;
use crate::automation::engine::AutomationEngine;
use crate::automation::types::*;
use leptos::logging::log;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_cron_scheduler::{Job, JobScheduler};
use uuid::Uuid;

pub const MIN_CRON_GAP_MINUTES: i64 = 30;
const CRON_GAP_SAMPLE_SIZE: usize = 64;

const DAY_OF_WEEK_FIELD: usize = 5;

fn shift_legacy_weekday_number(token: &str) -> Result<String, String> {
    if token.is_empty() || !token.chars().all(|c| c.is_ascii_digit()) {
        return Ok(token.to_string());
    }
    match token.parse::<u8>() {
        Ok(day @ 1..=7) => Ok((day - 1).to_string()),
        _ => Err(format!("Invalid day of week {}: use 1 (Sunday) to 7 (Saturday)", token)),
    }
}

fn shift_legacy_weekday_field(field: &str) -> Result<String, String> {
    field
        .split(',')
        .map(|item| {
            let (range, step) = match item.split_once('/') {
                Some((range, step)) => (range, Some(step)),
                None => (item, None),
            };
            let shifted_range = range
                .split('-')
                .map(shift_legacy_weekday_number)
                .collect::<Result<Vec<_>, _>>()?
                .join("-");
            Ok(match step {
                Some(step) => format!("{}/{}", shifted_range, step),
                None => shifted_range,
            })
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|items| items.join(","))
}

pub fn to_scheduler_cron(expression: &str) -> Result<String, String> {
    let mut fields: Vec<String> = expression.split_whitespace().map(str::to_string).collect();
    if fields.is_empty() {
        return Err("Cron expression cannot be empty".to_string());
    }
    if let Some(day_of_week) = fields.get_mut(DAY_OF_WEEK_FIELD) {
        *day_of_week = shift_legacy_weekday_field(day_of_week)?;
    }
    Ok(fields.join(" "))
}

pub fn check_cron_min_gap(expression: &str) -> Result<(), String> {
    let schedule = croner::parser::CronParser::builder()
        .seconds(croner::parser::Seconds::Required)
        .dom_and_dow(true)
        .build()
        .parse(&to_scheduler_cron(expression)?)
        .map_err(|e| format!("Invalid cron expression: {}", e))?;
    let runs: Vec<_> = schedule
        .iter_after(chrono::Utc::now())
        .take(CRON_GAP_SAMPLE_SIZE)
        .collect();
    if runs.is_empty() {
        return Err("Cron expression never runs".to_string());
    }
    let too_frequent = runs
        .windows(2)
        .any(|pair| (pair[1] - pair[0]).num_minutes() < MIN_CRON_GAP_MINUTES);
    if too_frequent {
        return Err(format!(
            "Cron schedule must leave at least {} minutes between runs",
            MIN_CRON_GAP_MINUTES
        ));
    }
    Ok(())
}

fn claim_throttled_start(
    last_start: &std::sync::Mutex<Option<std::time::Instant>>,
    now: std::time::Instant,
) -> bool {
    let min_gap = std::time::Duration::from_secs(MIN_CRON_GAP_MINUTES as u64 * 60);
    let mut last_start = match last_start.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if matches!(*last_start, Some(previous) if now.duration_since(previous) < min_gap) {
        return false;
    }
    *last_start = Some(now);
    true
}

pub struct AutomationScheduler {
    scheduler: Arc<Mutex<JobScheduler>>,
    database: Arc<Database>,
    engine: AutomationEngine,
    running_jobs: Arc<Mutex<std::collections::HashMap<i64, Uuid>>>,
    execution_timeout_secs: u64,
}

impl AutomationScheduler {
    pub async fn new(database: Arc<Database>, execution_timeout_secs: u64) -> Result<Self, String> {
        let scheduler = JobScheduler::new()
            .await
            .map_err(|e| format!("Failed to create scheduler: {}", e))?;

        Ok(Self {
            scheduler: Arc::new(Mutex::new(scheduler)),
            database,
            engine: AutomationEngine::new(),
            running_jobs: Arc::new(Mutex::new(std::collections::HashMap::new())),
            execution_timeout_secs,
        })
    }

    pub async fn start(&self) -> Result<(), String> {
        log!("Starting automation scheduler...");
        self.load_and_schedule_rules().await?;

        let scheduler = self.scheduler.lock().await;
        scheduler
            .start()
            .await
            .map_err(|e| format!("Failed to start scheduler: {}", e))?;

        log!("Automation scheduler started");
        Ok(())
    }

    pub async fn reload_rules(&self) -> Result<(), String> {
        log!("Reloading automation rules...");

        let mut jobs = self.running_jobs.lock().await;
        let scheduler = self.scheduler.lock().await;

        for (rule_id, job_uuid) in jobs.drain() {
            scheduler
                .remove(&job_uuid)
                .await
                .map_err(|e| format!("Failed to remove job {}: {}", rule_id, e))?;
        }

        drop(scheduler);
        drop(jobs);

        self.load_and_schedule_rules().await?;
        log!("Automation rules reloaded");
        Ok(())
    }

    async fn load_and_schedule_rules(&self) -> Result<(), String> {
        let rules = self.database.get_all_enabled_rules().await?;
        log!("Loading {} automation rules", rules.len());

        let scheduler = self.scheduler.lock().await;
        let mut jobs = self.running_jobs.lock().await;

        for rule in rules {
            if let Some(rule_id) = rule.id {
                let cron_expr = match self.trigger_to_cron(&rule.trigger_config) {
                    Ok(expr) => expr,
                    Err(e) => {
                        log!("Rule {}: skipped, cannot build schedule: {}", rule_id, e);
                        continue;
                    }
                };
                let throttled = match &rule.trigger_config {
                    TriggerConfig::Cron { expression } => check_cron_min_gap(expression).is_err(),
                    TriggerConfig::Interval { .. } => false,
                };
                let last_throttled_start: Arc<std::sync::Mutex<Option<std::time::Instant>>> =
                    Arc::new(std::sync::Mutex::new(None));
                if throttled {
                    log!("Rule {}: cron runs more often than every {} minutes, limiting it", rule_id, MIN_CRON_GAP_MINUTES);
                }

                let database = self.database.clone();
                let engine = self.engine.clone();
                let rule_name = rule.name.clone();
                let rule_clone = rule.clone();
                let timeout_secs = self.execution_timeout_secs;

                let job = Job::new_async(cron_expr.as_str(), move |_uuid, _l| {
                    let database = database.clone();
                    let engine = engine.clone();
                    let rule = rule_clone.clone();
                    let may_start = !throttled
                        || claim_throttled_start(&last_throttled_start, std::time::Instant::now());

                    Box::pin(async move {
                        if !may_start {
                            return;
                        }
                        if let Err(e) = Self::execute_rule_task(database, engine, rule.clone(), timeout_secs).await {
                            let error_str = e.to_string();
                            let is_transient = error_str.contains("530") 
                                || error_str.contains("504") 
                                || error_str.contains("502") 
                                || error_str.contains("503")
                                || error_str.contains("Network error");
                            
                            if is_transient {
                                log!("Rule '{}' execution failed due to transient API error (will retry on next schedule)", rule.name);
                            } else {
                                log!("Rule execution error for '{}': {}", rule.name, error_str);
                            }
                        }
                    })
                })
;
                let job = match job {
                    Ok(job) => job,
                    Err(e) => {
                        log!("Rule {}: skipped, cannot create job: {}", rule_id, e);
                        continue;
                    }
                };

                let job_uuid = match scheduler.add(job).await {
                    Ok(uuid) => uuid,
                    Err(e) => {
                        log!("Rule {}: skipped, cannot add job: {}", rule_id, e);
                        continue;
                    }
                };

                jobs.insert(rule_id, job_uuid);
                log!("Scheduled rule: {} ({})", rule_name, cron_expr);
            }
        }

        Ok(())
    }

    async fn execute_rule_task(
        database: Arc<Database>,
        engine: AutomationEngine,
        rule: AutomationRule,
        timeout_secs: u64,
    ) -> Result<(), String> {
        let api_key = database.get_api_key(&rule.api_key_hash).await?;

        log!("Executing rule: {}", rule.name);

        let result = tokio::time::timeout(
            tokio::time::Duration::from_secs(timeout_secs),
            engine.execute_rule(&rule, &api_key),
        )
        .await
        .map_err(|_| format!("Rule execution timed out after {} seconds", timeout_secs))?
        .map_err(|e| format!("Rule execution failed: {}", e))?;

        let log_entry = ExecutionLog {
            id: None,
            rule_id: rule.id.unwrap_or(0),
            rule_name: rule.name.clone(),
            api_key_hash: rule.api_key_hash.clone(),
            execution_type: "execution".to_string(),
            items_processed: result.items_processed,
            total_items: Some(result.total_items),
            success: result.success,
            error_message: result.error_message.clone(),
            processed_items: result.processed_items.clone(),
            executed_at: None,
            partial: Some(result.partial),
        };

        database.log_execution(&log_entry).await?;

        if result.success && !result.partial {
            log!("Rule {} executed successfully: {}/{} items processed", rule.name, result.items_processed, result.total_items);
        } else if result.partial {
            log!("Rule {} partially completed: {}/{} items processed", rule.name, result.items_processed, result.total_items);
        } else {
            log!("Rule {} execution had errors: {}", rule.name, result.error_message.as_ref().unwrap_or(&"Unknown error".to_string()));
        }

        Ok(())
    }

    fn trigger_to_cron(&self, trigger: &TriggerConfig) -> Result<String, String> {
        match trigger {
            TriggerConfig::Cron { expression } => to_scheduler_cron(expression),
            TriggerConfig::Interval { minutes } => {
                let minutes = if *minutes < 30 { 30 } else { *minutes };

                if minutes < 60 {
                    Ok(format!("0 */{} * * * *", minutes))
                } else {
                    let hours = minutes / 60;
                    let remaining_minutes = minutes % 60;

                    if remaining_minutes == 0 {
                        if hours == 1 {
                            Ok("0 0 * * * *".to_string())
                        } else {
                            Ok(format!("0 0 */{} * * *", hours))
                        }
                    } else {
                        Ok(format!("0 {} */{} * * *", remaining_minutes, hours))
                    }
                }
            }
        }
    }

    pub async fn get_next_run_time(&self, rule_id: i64) -> Result<Option<chrono::DateTime<chrono::Utc>>, String> {
        let jobs = self.running_jobs.lock().await;
        let job_uuid = jobs.get(&rule_id).copied();
        drop(jobs);
        
        if let Some(job_uuid) = job_uuid {
            let mut scheduler = self.scheduler.lock().await;
            match scheduler.next_tick_for_job(job_uuid).await {
                Ok(Some(next_tick)) => Ok(Some(next_tick)),
                Ok(None) => Ok(None),
                Err(e) => Err(format!("Failed to get next run time: {}", e)),
            }
        } else {
            Ok(None)
        }
    }

    pub async fn shutdown(&self) -> Result<(), String> {
        log!("Shutting down automation scheduler...");

        let mut jobs = self.running_jobs.lock().await;
        let mut scheduler = self.scheduler.lock().await;

        for (rule_id, job_uuid) in jobs.drain() {
            scheduler
                .remove(&job_uuid)
                .await
                .map_err(|e| format!("Failed to remove job {}: {}", rule_id, e))?;
        }

        scheduler
            .shutdown()
            .await
            .map_err(|e| format!("Failed to shutdown scheduler: {}", e))?;

        log!("Automation scheduler shut down");
        Ok(())
    }
}

impl Clone for AutomationEngine {
    fn clone(&self) -> Self {
        AutomationEngine::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{check_cron_min_gap, claim_throttled_start, to_scheduler_cron};
    use std::time::{Duration, Instant};

    #[test]
    fn stored_weekday_numbers_keep_their_old_meaning() {
        assert_eq!(to_scheduler_cron("0 0 3 * * 1").unwrap(), "0 0 3 * * 0");
        assert_eq!(to_scheduler_cron("0 0 3 * * 2-6").unwrap(), "0 0 3 * * 1-5");
        assert_eq!(to_scheduler_cron("0 0 3 * * 1,7").unwrap(), "0 0 3 * * 0,6");
        assert_eq!(to_scheduler_cron("0 0 3 * * 1/2").unwrap(), "0 0 3 * * 0/2");
        assert_eq!(to_scheduler_cron("0 0 3 * * MON-FRI").unwrap(), "0 0 3 * * MON-FRI");
        assert_eq!(to_scheduler_cron("0 0 3 * * *").unwrap(), "0 0 3 * * *");
        assert_eq!(to_scheduler_cron(" 0 0 3 * *  * ").unwrap(), "0 0 3 * * *");
    }

    #[test]
    fn weekday_zero_stays_invalid_as_before() {
        assert!(to_scheduler_cron("0 0 3 * * 0").is_err());
        assert!(to_scheduler_cron("0 0 3 * * 8").is_err());
        assert!(to_scheduler_cron("   ").is_err());
    }

    #[test]
    fn throttled_rule_starts_once_per_gap_even_when_runs_fail() {
        let last_start = std::sync::Mutex::new(None);
        let start = Instant::now();
        assert!(claim_throttled_start(&last_start, start));
        assert!(!claim_throttled_start(&last_start, start + Duration::from_secs(1)));
        assert!(!claim_throttled_start(&last_start, start + Duration::from_secs(29 * 60)));
        assert!(claim_throttled_start(&last_start, start + Duration::from_secs(30 * 60)));
    }

    #[test]
    fn rejects_cron_that_fires_too_often() {
        assert!(check_cron_min_gap("* * * * * *").is_err());
        assert!(check_cron_min_gap("0 * * * * *").is_err());
        assert!(check_cron_min_gap("0 0,1 0 * * *").is_err());
        assert!(check_cron_min_gap("0 */10 * * * *").is_err());
    }

    #[test]
    fn accepts_cron_with_enough_spacing() {
        assert!(check_cron_min_gap("0 0 * * * *").is_ok());
        assert!(check_cron_min_gap("0 */30 * * * *").is_ok());
        assert!(check_cron_min_gap("0 0 3 * * *").is_ok());
    }

    #[test]
    fn rejects_garbage() {
        assert!(check_cron_min_gap("not a cron").is_err());
    }
}
